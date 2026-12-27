use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::thread;
use std::time::{Duration, Instant};

use crate::config::{redact_secrets, AppState, ProcessHandle};
use crate::error::{AppError, AppResult};
use crate::LaunchSpec;

const GRACEFUL_TERM_TIMEOUT: Duration = Duration::from_millis(1500);
const TERM_POLL_INTERVAL: Duration = Duration::from_millis(50);
const WATCHER_POLL_INTERVAL: Duration = Duration::from_millis(500);
const MAX_STDERR_LINE_BYTES: usize = 512;

/// Global weak registry mapping root browser PIDs to live `ManagedProcess` handles.
/// Allows `window_tiler` (especially on Windows Job Objects) to query child process trees
/// without expanding the `ProcessHandle` trait in `src/config.rs`.
fn process_registry() -> &'static Mutex<HashMap<u32, Weak<ManagedProcess>>> {
    static REGISTRY: OnceLock<Mutex<HashMap<u32, Weak<ManagedProcess>>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn register_process(proc_handle: &Arc<ManagedProcess>) {
    if let Ok(mut map) = process_registry().lock() {
        map.retain(|_, weak| weak.strong_count() > 0);
        map.insert(proc_handle.pid, Arc::downgrade(proc_handle));
    }
}

fn unregister_process(pid: u32) {
    if let Ok(mut map) = process_registry().lock() {
        map.remove(&pid);
    }
}

/// Enumerate all known PIDs belonging to the browser process tree rooted at `root_pid`.
///
/// - On Windows: queries the live Win32 Job Object's `JobObjectBasicProcessIdList` when tracked.
/// - On Linux: inspects `/proc` for members sharing the child's process group (`pgid == root_pid`).
/// - Always includes `root_pid` itself.
pub fn process_tree_pids(root_pid: u32) -> Vec<u32> {
    if let Ok(map) = process_registry().lock() {
        if let Some(proc_handle) = map.get(&root_pid).and_then(Weak::upgrade) {
            return proc_handle.job_process_ids();
        }
    }

    #[cfg(target_os = "linux")]
    {
        collect_linux_pgid_pids(root_pid)
    }

    #[cfg(not(target_os = "linux"))]
    {
        vec![root_pid]
    }
}

struct ChildState {
    child: Child,
    exited: bool,
}

#[cfg(windows)]
mod win_job {
    use std::collections::HashSet;
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;

    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, BOOL, HANDLE, HWND, LPARAM, TRUE,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicProcessIdList,
        JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
        TerminateJobObject, JOBOBJECT_BASIC_PROCESS_ID_LIST, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindow, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, GW_OWNER,
        WM_CLOSE,
    };

    use crate::error::{AppError, AppResult};

    struct CloseTargets {
        pids: HashSet<u32>,
        posted: usize,
    }

    #[deny(unsafe_op_in_unsafe_fn)]
    unsafe extern "system" fn enum_close_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        if lparam == 0 || hwnd.is_null() {
            return TRUE;
        }
        // SAFETY: `IsWindowVisible` and `GetWindow` accept any valid `HWND` from `EnumWindows`.
        if unsafe { IsWindowVisible(hwnd) } == 0 {
            return TRUE;
        }
        if !unsafe { GetWindow(hwnd, GW_OWNER) }.is_null() {
            return TRUE;
        }

        let mut pid: u32 = 0;
        // SAFETY: `pid` is a valid mutable pointer for `GetWindowThreadProcessId`.
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
        }

        // SAFETY: `lparam` is the valid `&mut CloseTargets` pointer passed to `EnumWindows`.
        let targets = unsafe { &mut *(lparam as *mut CloseTargets) };
        if pid > 0 && targets.pids.contains(&pid) {
            // SAFETY: Posting `WM_CLOSE` is asynchronous and safe for any top-level window.
            if unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) } != 0 {
                targets.posted += 1;
            }
        }
        TRUE
    }

    /// Post `WM_CLOSE` to visible top-level unowned windows belonging to `pids` so browsers flush
    /// cookies, preferences, and SQLite WAL cleanly before falling back to `TerminateJobObject`.
    pub(super) fn post_wm_close_to_pids(pids: &[u32]) -> usize {
        let mut targets = CloseTargets {
            pids: pids.iter().copied().collect(),
            posted: 0,
        };
        if targets.pids.is_empty() {
            return 0;
        }
        // SAFETY: `targets` outlives the synchronous `EnumWindows` callback on this thread.
        unsafe {
            EnumWindows(
                Some(enum_close_proc),
                (&mut targets as *mut CloseTargets) as LPARAM,
            );
        }
        targets.posted
    }

    /// RAII wrapper around a Win32 Job Object configured with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
    /// Stored as `usize` so the wrapper is safely `Send + Sync` (Win32 kernel handles are process-global).
    pub(super) struct WinJobObject {
        raw: usize,
    }

    impl WinJobObject {
        pub(super) fn create_and_assign(child: &Child) -> AppResult<Self> {
            // SAFETY: Passing null security attributes and null name creates an anonymous Job Object
            // owned by this process. Return value is checked for null immediately.
            let handle: HANDLE = unsafe { CreateJobObjectW(core::ptr::null(), core::ptr::null()) };
            if handle.is_null() {
                let err = unsafe { GetLastError() };
                return Err(AppError::Internal(format!(
                    "CreateJobObjectW failed with Win32 error {err}"
                )));
            }

            let job = Self {
                raw: handle as usize,
            };

            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { core::mem::zeroed() };
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;

            let info_size =
                u32::try_from(core::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>())
                    .map_err(|_| {
                        AppError::Internal("job limit struct size overflow".to_string())
                    })?;

            // SAFETY: `job.as_handle()` is a valid Job Object handle and `info` is properly initialized
            // and sized for `JobObjectExtendedLimitInformation`.
            let set_ok = unsafe {
                SetInformationJobObject(
                    job.as_handle(),
                    JobObjectExtendedLimitInformation,
                    (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast::<c_void>(),
                    info_size,
                )
            };
            if set_ok == 0 {
                let err = unsafe { GetLastError() };
                return Err(AppError::Internal(format!(
                    "SetInformationJobObject(KILL_ON_JOB_CLOSE) failed with Win32 error {err}"
                )));
            }

            let proc_handle: HANDLE = child.as_raw_handle().cast::<c_void>();
            // SAFETY: Both `job.as_handle()` and `proc_handle` (owned by `child`) are valid handles.
            let assign_ok = unsafe { AssignProcessToJobObject(job.as_handle(), proc_handle) };
            if assign_ok == 0 {
                let err = unsafe { GetLastError() };
                return Err(AppError::Internal(format!(
                    "AssignProcessToJobObject failed with Win32 error {err}"
                )));
            }

            Ok(job)
        }

        pub(super) fn as_handle(&self) -> HANDLE {
            self.raw as HANDLE
        }

        pub(super) fn raw_handle_value(&self) -> usize {
            self.raw
        }

        pub(super) fn terminate_all(&self) -> AppResult<()> {
            // SAFETY: `self.as_handle()` is a valid Job Object handle owned by `self`.
            let ok = unsafe { TerminateJobObject(self.as_handle(), 1) };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                // ERROR_ACCESS_DENIED (5) can happen if the job already has no running processes.
                if err != 5 {
                    return Err(AppError::Internal(format!(
                        "TerminateJobObject failed with Win32 error {err}"
                    )));
                }
            }
            Ok(())
        }

        pub(super) fn query_process_ids(&self, root_pid: u32) -> Vec<u32> {
            // Allocate buffer large enough for header + up to 256 child PIDs.
            let max_pids: usize = 256;
            let header_size = core::mem::size_of::<JOBOBJECT_BASIC_PROCESS_ID_LIST>();
            let total_bytes = header_size + max_pids * core::mem::size_of::<usize>();
            let word_count = total_bytes.div_ceil(core::mem::size_of::<usize>());
            let mut buf: Vec<usize> = vec![0usize; word_count];

            let Ok(buf_bytes_u32) = u32::try_from(word_count * core::mem::size_of::<usize>())
            else {
                return vec![root_pid];
            };

            // SAFETY: `buf` is aligned to `usize` (meeting alignment requirements of
            // `JOBOBJECT_BASIC_PROCESS_ID_LIST`) and `buf_bytes_u32` matches its exact byte size.
            let ok = unsafe {
                QueryInformationJobObject(
                    self.as_handle(),
                    JobObjectBasicProcessIdList,
                    buf.as_mut_ptr().cast::<c_void>(),
                    buf_bytes_u32,
                    core::ptr::null_mut(),
                )
            };

            let mut pids = Vec::new();
            if ok != 0 {
                // SAFETY: `QueryInformationJobObject` succeeded and populated the header and
                // `NumberOfProcessIdsInList` trailing `usize` PID entries within `buf`.
                let list_ptr = buf.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>();
                let count = unsafe { (*list_ptr).NumberOfProcessIdsInList } as usize;
                let entries_ptr =
                    unsafe { core::ptr::addr_of!((*list_ptr).ProcessIdList) }.cast::<usize>();
                let capped = count.min(max_pids);
                for idx in 0..capped {
                    let raw_pid = unsafe { *entries_ptr.add(idx) };
                    if let Ok(pid_u32) = u32::try_from(raw_pid) {
                        if pid_u32 > 0 && !pids.contains(&pid_u32) {
                            pids.push(pid_u32);
                        }
                    }
                }
            }

            if !pids.contains(&root_pid) {
                pids.insert(0, root_pid);
            }
            pids
        }
    }

    impl Drop for WinJobObject {
        fn drop(&mut self) {
            if self.raw != 0 {
                // SAFETY: `self.raw` is a valid Job Object handle exclusively owned by `self`.
                unsafe {
                    CloseHandle(self.as_handle());
                }
            }
        }
    }
}

#[cfg(unix)]
mod unix_pg {
    use std::io;

    const SIGTERM: i32 = 15;
    const SIGKILL: i32 = 9;
    const ESRCH: i32 = 3;

    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }

    /// Send `SIGTERM` to the entire process group `-pgid`.
    pub(super) fn send_sigterm_group(pgid: u32) -> io::Result<()> {
        send_signal_group(pgid, SIGTERM)
    }

    /// Send `SIGKILL` to the entire process group `-pgid`.
    pub(super) fn send_sigkill_group(pgid: u32) -> io::Result<()> {
        send_signal_group(pgid, SIGKILL)
    }

    fn send_signal_group(pgid: u32, sig: i32) -> io::Result<()> {
        let Ok(pgid_i32) = i32::try_from(pgid) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("process group id out of i32 range: {pgid}"),
            ));
        };
        if pgid_i32 <= 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("refusing to signal unsafe process group: {pgid_i32}"),
            ));
        }

        // SAFETY: POSIX `kill(2)` called with negative `pgid` belonging to a child spawned
        // with `CommandExt::process_group(0)` that has not yet been reaped.
        let rc = unsafe { kill(-pgid_i32, sig) };
        if rc == 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(ESRCH) {
            return Ok(());
        }
        Err(err)
    }
}

#[cfg(target_os = "linux")]
fn collect_linux_pgid_pids(root_pid: u32) -> Vec<u32> {
    let mut pids = vec![root_pid];
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return pids;
    };

    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid_str) = name.to_str() else {
            continue;
        };
        let Ok(pid) = pid_str.parse::<u32>() else {
            continue;
        };
        if pid == root_pid {
            continue;
        }
        let stat_path = entry.path().join("stat");
        let Ok(stat_raw) = std::fs::read_to_string(stat_path) else {
            continue;
        };
        // In `/proc/<pid>/stat`, fields after the last `)` are: state(0) ppid(1) pgrp(2) ...
        let Some(rparen) = stat_raw.rfind(')') else {
            continue;
        };
        let rest = &stat_raw[rparen + 1..];
        let mut fields = rest.split_whitespace();
        let _state = fields.next();
        let ppid = fields.next().and_then(|s| s.parse::<u32>().ok());
        let pgrp = fields.next().and_then(|s| s.parse::<u32>().ok());
        if pgrp == Some(root_pid) || ppid == Some(root_pid) {
            pids.push(pid);
        }
    }

    pids
}

/// Cross-platform handle managing a spawned browser process tree.
///
/// - On Windows: backed by a Win32 Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
/// - On Unix: spawned in its own process group (`process_group(0)`) so termination signals
///   `-pgid` cleanly and reaps via `try_wait()` with zero zombie leaks.
pub struct ManagedProcess {
    pid: u32,
    app_class: Option<String>,
    inner: Mutex<ChildState>,
    #[cfg(windows)]
    job: Option<win_job::WinJobObject>,
}

impl ManagedProcess {
    /// Spawn a browser process directly from a `LaunchSpec` without any shell wrapper.
    pub fn spawn_from_spec(spec: &LaunchSpec, app_class: Option<&str>) -> AppResult<Arc<Self>> {
        if !spec.executable.is_file() {
            return Err(AppError::NotFound(format!(
                "browser executable not found: {}",
                spec.executable.display()
            )));
        }

        let mut cmd = Command::new(&spec.executable);
        cmd.args(&spec.args);

        if let Some(dir) = &spec.working_dir {
            if dir.is_dir() {
                cmd.current_dir(dir);
            }
        }

        // Prevent stale CAMOU_CONFIG_* or CAMOU_PREFS_* vars from bleeding in from the parent env
        // (case-insensitive check for Windows environment variable semantics).
        for (key, _) in std::env::vars() {
            let upper = key.to_ascii_uppercase();
            if upper.starts_with("CAMOU_CONFIG_") || upper.starts_with("CAMOU_PREFS_") {
                cmd.env_remove(&key);
            }
        }
        for (key, value) in &spec.env {
            cmd.env(key, value);
        }

        // Never allow browser stdout to touch our process stdout (protects --mcp JSON-RPC framing).
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());

        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }

        let mut child = cmd.spawn().map_err(|err| {
            AppError::Internal(format!(
                "failed to spawn browser `{}`: {err}",
                spec.executable.display()
            ))
        })?;

        let pid = child.id();

        // Drain stderr continuously in a lightweight background thread so the OS pipe never
        // fills/deadlocks and startup diagnostics (e.g. camoucat.cfg eForceQuit errors) land in logs.
        if let Some(stderr) = child.stderr.take() {
            let class_label = app_class.unwrap_or("browser").to_string();
            let _ = thread::Builder::new()
                .name(format!("browser-stderr-{pid}"))
                .spawn(move || {
                    let reader = BufReader::new(stderr);
                    for line in reader.lines().map_while(Result::ok) {
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        let clipped = truncate_utf8(trimmed, MAX_STDERR_LINE_BYTES);
                        let safe = redact_secrets(clipped, "");
                        tracing::warn!(
                            pid,
                            app_class = %class_label,
                            "browser stderr: {safe}"
                        );
                    }
                });
        }

        #[cfg(windows)]
        let job = match win_job::WinJobObject::create_and_assign(&child) {
            Ok(job) => Some(job),
            Err(err) => {
                tracing::warn!(
                    pid,
                    error = %err,
                    "failed to attach browser process to Win32 Job Object; falling back to direct child handle"
                );
                None
            }
        };

        let managed = Arc::new(Self {
            pid,
            app_class: app_class.map(ToString::to_string),
            inner: Mutex::new(ChildState {
                child,
                exited: false,
            }),
            #[cfg(windows)]
            job,
        });

        register_process(&managed);

        tracing::info!(
            pid,
            executable = %spec.executable.display(),
            app_class = app_class.unwrap_or(""),
            "spawned managed browser process"
        );

        Ok(managed)
    }

    /// Optional window class (`camou-prof-<id>`) associated with this browser process.
    pub fn app_class(&self) -> Option<&str> {
        self.app_class.as_deref()
    }

    /// Raw Win32 Job Object handle value (Windows only), if attached.
    #[cfg(windows)]
    pub fn job_handle(&self) -> Option<usize> {
        self.job
            .as_ref()
            .map(win_job::WinJobObject::raw_handle_value)
    }

    /// Enumerate all PIDs belonging to this process's Job Object (Windows) or process group (Linux).
    pub fn job_process_ids(&self) -> Vec<u32> {
        #[cfg(windows)]
        {
            if let Some(job) = &self.job {
                job.query_process_ids(self.pid)
            } else {
                vec![self.pid]
            }
        }

        #[cfg(target_os = "linux")]
        {
            collect_linux_pgid_pids(self.pid)
        }

        #[cfg(not(any(windows, target_os = "linux")))]
        {
            vec![self.pid]
        }
    }

    /// Convenience alias for `ProcessHandle::terminate`.
    pub fn kill(&self) -> AppResult<()> {
        self.terminate()
    }
}

impl ProcessHandle for ManagedProcess {
    fn pid(&self) -> u32 {
        self.pid
    }

    fn is_alive(&self) -> bool {
        let Ok(mut guard) = self.inner.lock() else {
            return false;
        };
        if guard.exited {
            return false;
        }
        match guard.child.try_wait() {
            Ok(Some(status)) => {
                guard.exited = true;
                unregister_process(self.pid);
                tracing::info!(
                    pid = self.pid,
                    status = %status,
                    "managed browser process exited"
                );
                false
            }
            Ok(None) => true,
            Err(err) => {
                tracing::warn!(
                    pid = self.pid,
                    error = %err,
                    "try_wait failed while checking browser process liveness"
                );
                guard.exited = true;
                unregister_process(self.pid);
                false
            }
        }
    }

    fn terminate(&self) -> AppResult<()> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| AppError::Internal("process mutex poisoned".to_string()))?;

        if guard.exited {
            return Ok(());
        }

        // First reap if it already exited on its own.
        if let Ok(Some(_)) = guard.child.try_wait() {
            guard.exited = true;
            unregister_process(self.pid);
            return Ok(());
        }

        #[cfg(windows)]
        {
            // Try graceful WM_CLOSE on top-level windows first so browsers flush cookies & prefs
            // cleanly (avoiding Chromium's "Restore pages?" crash bar), then escalate to Job kill.
            let tree_pids = self.job_process_ids();
            let posted = win_job::post_wm_close_to_pids(&tree_pids);
            if posted > 0 {
                let deadline = Instant::now() + GRACEFUL_TERM_TIMEOUT;
                loop {
                    match guard.child.try_wait() {
                        Ok(Some(status)) => {
                            if let Some(job) = &self.job {
                                let _ = job.terminate_all();
                            }
                            guard.exited = true;
                            unregister_process(self.pid);
                            tracing::info!(
                                pid = self.pid,
                                status = %status,
                                "Windows browser exited gracefully after WM_CLOSE"
                            );
                            return Ok(());
                        }
                        Ok(None) => {
                            if Instant::now() >= deadline {
                                break;
                            }
                            thread::sleep(TERM_POLL_INTERVAL);
                        }
                        Err(err) => {
                            tracing::warn!(
                                pid = self.pid,
                                error = %err,
                                "try_wait failed during graceful Windows shutdown"
                            );
                            break;
                        }
                    }
                }
            }

            if let Some(job) = &self.job {
                if let Err(err) = job.terminate_all() {
                    tracing::warn!(
                        pid = self.pid,
                        error = %err,
                        "TerminateJobObject returned error; falling back to child.kill()"
                    );
                }
            }
            let _ = guard.child.kill();
            let _ = guard.child.wait();
            guard.exited = true;
            unregister_process(self.pid);
            tracing::info!(pid = self.pid, "terminated Windows browser process tree");
            Ok(())
        }

        #[cfg(unix)]
        {
            // Graceful SIGTERM to the entire browser process group so SQLite/cookies flush cleanly.
            if let Err(err) = unix_pg::send_sigterm_group(self.pid) {
                tracing::debug!(
                    pid = self.pid,
                    error = %err,
                    "SIGTERM to process group returned error"
                );
            }

            let deadline = Instant::now() + GRACEFUL_TERM_TIMEOUT;
            loop {
                match guard.child.try_wait() {
                    Ok(Some(status)) => {
                        guard.exited = true;
                        unregister_process(self.pid);
                        tracing::info!(
                            pid = self.pid,
                            status = %status,
                            "browser process group exited gracefully after SIGTERM"
                        );
                        return Ok(());
                    }
                    Ok(None) => {
                        if Instant::now() >= deadline {
                            break;
                        }
                        thread::sleep(TERM_POLL_INTERVAL);
                    }
                    Err(err) => {
                        guard.exited = true;
                        unregister_process(self.pid);
                        return Err(AppError::Io(err));
                    }
                }
            }

            // Escalate to SIGKILL on the entire process group + direct child kill.
            tracing::warn!(
                pid = self.pid,
                "browser did not exit within grace period; sending SIGKILL to process group"
            );
            let _ = unix_pg::send_sigkill_group(self.pid);
            let _ = guard.child.kill();
            let _ = guard.child.wait();
            guard.exited = true;
            unregister_process(self.pid);
            Ok(())
        }
    }
}

impl Drop for ManagedProcess {
    fn drop(&mut self) {
        unregister_process(self.pid);
    }
}

/// Top-level helper to spawn a `ManagedProcess` from a `LaunchSpec`.
pub fn spawn_from_spec(
    spec: &LaunchSpec,
    app_class: Option<&str>,
) -> AppResult<Arc<ManagedProcess>> {
    ManagedProcess::spawn_from_spec(spec, app_class)
}

/// Spawn a background Tokio reaper that polls `process.is_alive()` (reaping zombies via `try_wait`)
/// and automatically removes the profile from `AppState::running_profiles` and stops its
/// `ProxyRelayHandle` when the user closes the browser manually or it crashes.
pub fn spawn_exit_watcher(
    state: Arc<AppState>,
    profile_id: String,
    process: Arc<ManagedProcess>,
    watched_relay_port: Option<u16>,
) -> tokio::task::JoinHandle<()> {
    let watched_pid = process.pid();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(WATCHER_POLL_INTERVAL).await;

            // Check liveness on blocking pool or directly (try_wait is non-blocking).
            if process.is_alive() {
                continue;
            }

            // Clean up our matching running_profiles entry if still present.
            // If `running_profiles` has `None` (e.g. an external exit was already pruned by
            // `running_profile_diags()` before this tick), we still check `proxy_relays` below
            // guarded strictly by `watched_relay_port` so a stale watcher never touches a
            // relaunched profile's new relay, while never leaking our dead process's relay.
            let should_cleanup_relay = {
                let mut running = state.running_profiles.write().await;
                match running.get(&profile_id) {
                    Some(entry) if entry.handle.pid() == watched_pid => {
                        running.remove(&profile_id);
                        true
                    }
                    None => true,
                    Some(_) => false,
                }
            };

            if should_cleanup_relay {
                let relay = {
                    let mut relays = state.proxy_relays.write().await;
                    let matches_port = relays
                        .get(&profile_id)
                        .is_some_and(|r| Some(r.listen_port()) == watched_relay_port);
                    if matches_port {
                        relays.remove(&profile_id)
                    } else {
                        None
                    }
                };
                if let Some(relay_handle) = relay {
                    relay_handle.shutdown();
                    tracing::info!(
                        profile_id = %profile_id,
                        pid = watched_pid,
                        relay_port = relay_handle.listen_port(),
                        "stopped local proxy relay after browser exit"
                    );
                }
            }

            tracing::info!(
                profile_id = %profile_id,
                pid = watched_pid,
                "exit watcher completed cleanup"
            );
            break;
        }
    })
}

/// Stop a running profile cleanly: remove from `running_profiles`, terminate process tree off the
/// async executor via `spawn_blocking`, and shut down its local proxy relay if present.
pub async fn stop_profile_process(state: &AppState, profile_id: &str) -> AppResult<bool> {
    let entry = {
        let mut running = state.running_profiles.write().await;
        running.remove(profile_id)
    };

    let relay = {
        let mut relays = state.proxy_relays.write().await;
        relays.remove(profile_id)
    };

    if let Some(relay_handle) = relay {
        relay_handle.shutdown();
    }

    let Some(running_entry) = entry else {
        return Ok(false);
    };

    let handle = running_entry.handle;
    tokio::task::spawn_blocking(move || handle.terminate())
        .await
        .map_err(|err| AppError::Internal(format!("terminate task join error: {err}")))??;

    Ok(true)
}

fn truncate_utf8(input: &str, max_bytes: usize) -> &str {
    if input.len() <= max_bytes {
        return input;
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    &input[..end]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    #[cfg(any(unix, windows))]
    use std::sync::atomic::{AtomicBool, Ordering};

    #[cfg(any(unix, windows))]
    use tempfile::TempDir;

    #[cfg(any(unix, windows))]
    use crate::config::{AppPaths, ProxyRelayHandle, RunningProfileEntry};
    #[cfg(any(unix, windows))]
    use crate::db::Database;
    #[cfg(any(unix, windows))]
    use crate::models::{now_rfc3339, EngineType, Proxy, ProxyProtocol, RelayDiag};

    #[cfg(any(unix, windows))]
    struct MockRelay {
        port: u16,
        stopped: Arc<AtomicBool>,
    }

    #[cfg(any(unix, windows))]
    impl ProxyRelayHandle for MockRelay {
        fn listen_port(&self) -> u16 {
            self.port
        }

        fn upstream_diag(&self) -> RelayDiag {
            RelayDiag {
                profile_id: "p1".to_string(),
                listen_port: self.port,
                upstream_protocol: ProxyProtocol::Http,
                upstream_host: "127.0.0.1".to_string(),
                upstream_port: 8080,
                has_auth: false,
                active_connections: 0,
            }
        }

        fn update_upstream(&self, _proxy: Option<Proxy>) -> AppResult<()> {
            Ok(())
        }

        fn shutdown(&self) {
            self.stopped.store(true, Ordering::SeqCst);
        }
    }

    #[cfg(windows)]
    fn windows_ping_spec(count: &str) -> LaunchSpec {
        let sys_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
        LaunchSpec {
            executable: PathBuf::from(sys_root).join("System32").join("ping.exe"),
            args: vec!["-n".to_string(), count.to_string(), "127.0.0.1".to_string()],
            env: HashMap::new(),
            working_dir: None,
        }
    }

    #[cfg(unix)]
    fn sleep_spec(seconds: &str) -> LaunchSpec {
        let exe = if PathBuf::from("/bin/sleep").is_file() {
            PathBuf::from("/bin/sleep")
        } else {
            PathBuf::from("/usr/bin/sleep")
        };
        LaunchSpec {
            executable: exe,
            args: vec![seconds.to_string()],
            env: HashMap::new(),
            working_dir: None,
        }
    }

    #[test]
    fn spawn_missing_executable_returns_not_found() {
        let spec = LaunchSpec {
            executable: PathBuf::from("/nonexistent/camoucat-binary-xyz"),
            args: Vec::new(),
            env: HashMap::new(),
            working_dir: None,
        };
        let err = spawn_from_spec(&spec, Some("camou-prof-test")).err();
        assert!(matches!(err, Some(AppError::NotFound(_))));
    }

    #[cfg(unix)]
    #[test]
    fn spawn_check_alive_and_terminate_reaps_cleanly() {
        let spec = sleep_spec("30");
        let proc = spawn_from_spec(&spec, Some("camou-prof-test")).expect("spawn sleep");
        assert!(proc.pid() > 0);
        assert!(proc.is_alive());
        assert_eq!(proc.app_class(), Some("camou-prof-test"));

        let pids = process_tree_pids(proc.pid());
        assert!(pids.contains(&proc.pid()));

        proc.terminate().expect("terminate");
        assert!(!proc.is_alive());
        // Calling terminate twice is a safe no-op.
        proc.terminate().expect("idempotent terminate");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn exit_watcher_cleans_running_profile_and_stops_relay() {
        let tmp = TempDir::new().expect("tempdir");
        let paths = AppPaths::from_root(tmp.path().to_path_buf());
        let db = Database::open_in_memory().expect("db");
        let state = Arc::new(AppState::from_parts(paths, db, "tok".to_string()));

        let spec = sleep_spec("0.1");
        let proc = spawn_from_spec(&spec, Some("camou-prof-watch")).expect("spawn");
        let relay_stopped = Arc::new(AtomicBool::new(false));
        let mock_relay: Arc<dyn ProxyRelayHandle> = Arc::new(MockRelay {
            port: 45123,
            stopped: Arc::clone(&relay_stopped),
        });

        {
            let mut running = state.running_profiles.write().await;
            running.insert(
                "prof-1".to_string(),
                RunningProfileEntry {
                    profile_id: "prof-1".to_string(),
                    profile_name: "Watch Test".to_string(),
                    engine: EngineType::Camoucat,
                    core_version: "159.0".to_string(),
                    window_class: "camou-prof-watch".to_string(),
                    debug_port: None,
                    ws_endpoint: None,
                    relay_port: Some(45123),
                    started_at: now_rfc3339(),
                    handle: Arc::clone(&proc) as Arc<dyn ProcessHandle>,
                },
            );
        }
        {
            let mut relays = state.proxy_relays.write().await;
            relays.insert("prof-1".to_string(), mock_relay);
        }

        let watcher =
            spawn_exit_watcher(Arc::clone(&state), "prof-1".to_string(), proc, Some(45123));
        tokio::time::timeout(Duration::from_secs(5), watcher)
            .await
            .expect("watcher completes")
            .expect("watcher join");

        assert!(state.running_profiles.read().await.is_empty());
        assert!(state.proxy_relays.read().await.is_empty());
        assert!(relay_stopped.load(Ordering::SeqCst));
    }

    #[test]
    fn truncate_utf8_respects_char_boundaries() {
        let text = "héllo 🌍 world";
        let clipped = truncate_utf8(text, 8);
        assert!(clipped.len() <= 8);
        assert!(text.starts_with(clipped));
    }

    #[cfg(windows)]
    #[test]
    fn windows_spawn_attaches_job_object_and_terminates_cleanly() {
        let spec = windows_ping_spec("30");
        let proc = spawn_from_spec(&spec, Some("camou-prof-win-test")).expect("spawn ping");
        assert!(proc.pid() > 0);
        assert!(proc.is_alive());
        assert_eq!(proc.app_class(), Some("camou-prof-win-test"));
        assert!(
            proc.job_handle().is_some(),
            "expected Win32 Job Object to be attached"
        );

        let pids = process_tree_pids(proc.pid());
        assert!(pids.contains(&proc.pid()));

        proc.terminate().expect("terminate");
        assert!(!proc.is_alive());
        // Calling terminate twice is a safe idempotent no-op.
        proc.terminate().expect("idempotent terminate");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_exit_watcher_cleans_running_profile_and_stops_relay() {
        let tmp = TempDir::new().expect("tempdir");
        let paths = AppPaths::from_root(tmp.path().to_path_buf());
        let db = Database::open_in_memory().expect("db");
        let state = Arc::new(AppState::from_parts(paths, db, "tok".to_string()));

        let spec = windows_ping_spec("1");
        let proc = spawn_from_spec(&spec, Some("camou-prof-win-watch")).expect("spawn");
        let relay_stopped = Arc::new(AtomicBool::new(false));
        let mock_relay: Arc<dyn ProxyRelayHandle> = Arc::new(MockRelay {
            port: 45124,
            stopped: Arc::clone(&relay_stopped),
        });

        {
            let mut running = state.running_profiles.write().await;
            running.insert(
                "prof-win-1".to_string(),
                RunningProfileEntry {
                    profile_id: "prof-win-1".to_string(),
                    profile_name: "Win Watch Test".to_string(),
                    engine: EngineType::Camoucat,
                    core_version: "159.0".to_string(),
                    window_class: "camou-prof-win-watch".to_string(),
                    debug_port: None,
                    ws_endpoint: None,
                    relay_port: Some(45124),
                    started_at: now_rfc3339(),
                    handle: Arc::clone(&proc) as Arc<dyn ProcessHandle>,
                },
            );
        }
        {
            let mut relays = state.proxy_relays.write().await;
            relays.insert("prof-win-1".to_string(), mock_relay);
        }

        let watcher = spawn_exit_watcher(
            Arc::clone(&state),
            "prof-win-1".to_string(),
            proc,
            Some(45124),
        );
        tokio::time::timeout(Duration::from_secs(6), watcher)
            .await
            .expect("watcher completes")
            .expect("watcher join");

        assert!(state.running_profiles.read().await.is_empty());
        assert!(state.proxy_relays.read().await.is_empty());
        assert!(relay_stopped.load(Ordering::SeqCst));
    }

    #[cfg(any(unix, windows))]
    #[tokio::test]
    async fn stale_exit_watcher_does_not_shutdown_relaunched_profile_relay() {
        let tmp = TempDir::new().expect("tempdir");
        let paths = AppPaths::from_root(tmp.path().to_path_buf());
        let db = Database::open_in_memory().expect("db");
        let state = Arc::new(AppState::from_parts(paths, db, "tok".to_string()));

        #[cfg(windows)]
        let spec = windows_ping_spec("1");
        #[cfg(unix)]
        let spec = sleep_spec("0.1");

        let old_proc = spawn_from_spec(&spec, Some("camou-prof-race")).expect("spawn old");
        let new_relay_stopped = Arc::new(AtomicBool::new(false));
        let new_relay: Arc<dyn ProxyRelayHandle> = Arc::new(MockRelay {
            port: 49999,
            stopped: Arc::clone(&new_relay_stopped),
        });

        // Simulate stop_profile_process already having removed the old running_profiles entry
        // while a relaunch inserted a brand-new relay on port 49999 (before inserting running entry).
        {
            let mut relays = state.proxy_relays.write().await;
            relays.insert("prof-race".to_string(), new_relay);
        }

        let watcher = spawn_exit_watcher(
            Arc::clone(&state),
            "prof-race".to_string(),
            old_proc,
            Some(45000),
        );
        tokio::time::timeout(Duration::from_secs(6), watcher)
            .await
            .expect("watcher completes")
            .expect("watcher join");

        assert!(
            !new_relay_stopped.load(Ordering::SeqCst),
            "stale exit watcher MUST NOT shut down a relaunched profile's relay"
        );
        assert!(state.proxy_relays.read().await.contains_key("prof-race"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn exit_watcher_cleans_relay_when_diagnostics_pruned_dead_entry_first() {
        let tmp = TempDir::new().expect("tempdir");
        let paths = AppPaths::from_root(tmp.path().to_path_buf());
        let db = Database::open_in_memory().expect("db");
        let state = Arc::new(AppState::from_parts(paths, db, "tok".to_string()));

        let spec = sleep_spec("30");
        let proc = spawn_from_spec(&spec, Some("camou-prof-prune")).expect("spawn");
        let relay_stopped = Arc::new(AtomicBool::new(false));
        let mock_relay: Arc<dyn ProxyRelayHandle> = Arc::new(MockRelay {
            port: 43585,
            stopped: Arc::clone(&relay_stopped),
        });

        {
            let mut running = state.running_profiles.write().await;
            running.insert(
                "prof-prune".to_string(),
                RunningProfileEntry {
                    profile_id: "prof-prune".to_string(),
                    profile_name: "Prune Test".to_string(),
                    engine: EngineType::Camoucat,
                    core_version: "159.0".to_string(),
                    window_class: "camou-prof-prune".to_string(),
                    debug_port: None,
                    ws_endpoint: None,
                    relay_port: Some(43585),
                    started_at: now_rfc3339(),
                    handle: Arc::clone(&proc) as Arc<dyn ProcessHandle>,
                },
            );
        }
        {
            let mut relays = state.proxy_relays.write().await;
            relays.insert("prof-prune".to_string(), mock_relay);
        }

        let watcher = spawn_exit_watcher(
            Arc::clone(&state),
            "prof-prune".to_string(),
            Arc::clone(&proc),
            Some(43585),
        );

        // Simulate external kill + immediate `GET /api/diagnostics` pruning `running_profiles`
        // BEFORE the 500ms exit watcher tick fires.
        proc.terminate().expect("external terminate");
        let diags = state.running_profile_diags().await;
        assert!(diags.is_empty());
        assert!(state.running_profiles.read().await.is_empty());

        tokio::time::timeout(Duration::from_secs(5), watcher)
            .await
            .expect("watcher completes")
            .expect("watcher join");

        assert!(
            relay_stopped.load(Ordering::SeqCst),
            "watcher must still shut down the dead profile's matching relay after diagnostics pruned running_profiles"
        );
        assert!(state.proxy_relays.read().await.is_empty());
    }
}
