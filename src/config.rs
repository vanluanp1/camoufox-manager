use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use directories::BaseDirs;
use rand::rngs::OsRng;
use rand::RngCore;
use regex::Regex;
use tokio::sync::{mpsc, RwLock};

use crate::db::Database;
use crate::error::{AppError, AppResult};
use crate::models::{
    CoreTaskStatus, EngineType, LogEntry, Proxy, RelayDiag, RunningProfileDiag, SyncStatus,
};

/// Default capacity of the in-memory diagnostics log ring buffer.
pub const LOG_RING_CAPACITY: usize = 200;

/// Portable directory layout rooted at `root_dir/data`.
#[derive(Debug, Clone)]
pub struct AppPaths {
    pub root_dir: PathBuf,
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    pub profiles_dir: PathBuf,
    pub cores_dir: PathBuf,
    pub backups_dir: PathBuf,
    pub logs_dir: PathBuf,
    pub auth_token_path: PathBuf,
    pub geoip_path: Option<PathBuf>,
    pub system_camoucat_cache: Option<PathBuf>,
}

impl AppPaths {
    /// Auto-detect portable root directory.
    ///
    /// Precedence:
    /// 1. `CAMOUFOX_DATA_DIR` environment variable (sets `data_dir` directly; `root_dir` is its parent).
    /// 2. Executable location (`std::env::current_exe()`):
    ///    - `<repo>/target/{release,debug}/<bin>` or `<repo>/target/<triple>/{release,debug}/<bin>`
    ///      anchors `root_dir` to `<repo>`.
    ///    - Standalone portable binary anchors `root_dir` to the executable's directory (so
    ///      launching from a KDE `.desktop` menu entry, `$HOME`, or Windows shortcut never creates
    ///      a stray `~/data/` directory).
    /// 3. Current working directory (fallback if `current_exe()` fails or is inside `/usr/bin` / `/bin`).
    pub fn detect() -> AppResult<Self> {
        if let Ok(custom_data) = std::env::var("CAMOUFOX_DATA_DIR") {
            let trimmed = custom_data.trim();
            if !trimmed.is_empty() {
                let data_dir = PathBuf::from(trimmed);
                let root_dir = data_dir
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| data_dir.clone());
                return Ok(Self::from_data_dir(root_dir, data_dir));
            }
        }

        if let Ok(exe_path) = std::env::current_exe() {
            let resolved_exe =
                normalize_windows_verbatim_path(fs::canonicalize(&exe_path).unwrap_or(exe_path));
            if let Some(root_dir) = resolve_root_from_exe(&resolved_exe) {
                return Ok(Self::from_root(root_dir));
            }
        }

        let root_dir = std::env::current_dir()?;
        Ok(Self::from_root(root_dir))
    }

    /// Construct deterministic paths rooted at `root_dir` (`data/` inside `root_dir`).
    pub fn from_root(root_dir: PathBuf) -> Self {
        let data_dir = root_dir.join("data");
        Self::from_data_dir(root_dir, data_dir)
    }

    /// Construct paths with an explicit `root_dir` and `data_dir`.
    pub fn from_data_dir(root_dir: PathBuf, data_dir: PathBuf) -> Self {
        let root_dir = normalize_windows_verbatim_path(root_dir);
        let data_dir = normalize_windows_verbatim_path(data_dir);
        let db_path = data_dir.join("manager.db");
        let profiles_dir = data_dir.join("profiles");
        let cores_dir = data_dir.join("cores");
        let backups_dir = data_dir.join("backups");
        let logs_dir = data_dir.join("logs");
        let auth_token_path = data_dir.join("auth.token");
        let geoip_path = detect_geoip_path(&data_dir);
        let system_camoucat_cache = detect_system_camoucat_cache();

        Self {
            root_dir,
            data_dir,
            db_path,
            profiles_dir,
            cores_dir,
            backups_dir,
            logs_dir,
            auth_token_path,
            geoip_path,
            system_camoucat_cache,
        }
    }

    /// Create all required runtime directories if they do not exist yet.
    pub fn ensure_dirs(&self) -> AppResult<()> {
        for dir in [
            &self.data_dir,
            &self.profiles_dir,
            &self.cores_dir,
            &self.backups_dir,
            &self.logs_dir,
        ] {
            fs::create_dir_all(dir)?;
        }
        Ok(())
    }

    /// Safely resolve a portable relative path stored in SQLite against `data_dir`.
    /// Rejects absolute paths and `..` parent traversal segments.
    pub fn resolve_rel(&self, rel: &str) -> AppResult<PathBuf> {
        let rel_path = Path::new(rel);
        if rel.trim().is_empty() || rel_path.is_absolute() {
            return Err(AppError::BadRequest(format!(
                "path must be non-empty and relative: {rel}"
            )));
        }

        let mut normalized = PathBuf::new();
        for component in rel_path.components() {
            match component {
                Component::Normal(part) => normalized.push(part),
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(AppError::BadRequest(format!(
                        "path traversal is forbidden: {rel}"
                    )));
                }
            }
        }

        if normalized.as_os_str().is_empty() {
            return Err(AppError::BadRequest(format!(
                "invalid relative path: {rel}"
            )));
        }

        Ok(self.data_dir.join(normalized))
    }

    /// Load an existing Bearer auth token from `data/auth.token`, or generate a fresh
    /// 256-bit cryptographically random hex token and persist it with `0600` perms on Unix.
    pub fn load_or_create_auth_token(&self) -> AppResult<String> {
        self.ensure_dirs()?;

        if self.auth_token_path.exists() {
            let existing = fs::read_to_string(&self.auth_token_path)?;
            let trimmed = existing.trim();
            if !trimmed.is_empty() {
                return Ok(trimmed.to_string());
            }
        }

        let mut bytes = [0u8; 32];
        OsRng.fill_bytes(&mut bytes);
        let token = hex::encode(bytes);

        write_secret_file(&self.auth_token_path, &token)?;
        Ok(token)
    }
}

/// Infer the portable application root directory from the executable path.
///
/// - `<repo>/target/{release,debug}/<bin>` -> `<repo>`
/// - `<repo>/target/<triple>/{release,debug}/<bin>` -> `<repo>`
/// - `/usr/bin/<bin>`, `/bin/<bin>`, `/usr/local/bin/<bin>`, `/sbin/<bin>`, `/usr/sbin/<bin>` -> `None` (caller falls back to `current_dir()`)
/// - Any other standalone portable path `<dir>/<bin>` -> `<dir>`
pub(crate) fn resolve_root_from_exe(exe_path: &Path) -> Option<PathBuf> {
    let exe_dir = exe_path.parent()?;
    if exe_dir.as_os_str().is_empty() {
        return None;
    }

    if is_system_bin_dir(exe_dir) {
        return None;
    }

    let profile_dir = exe_dir.file_name().and_then(|n| n.to_str());
    if matches!(profile_dir, Some("release" | "debug")) {
        if let Some(parent) = exe_dir.parent() {
            if parent.file_name().and_then(|n| n.to_str()) == Some("target") {
                if let Some(repo_root) = parent.parent() {
                    if !repo_root.as_os_str().is_empty() {
                        return Some(repo_root.to_path_buf());
                    }
                }
            } else if let Some(grandparent) = parent.parent() {
                if grandparent.file_name().and_then(|n| n.to_str()) == Some("target") {
                    if let Some(repo_root) = grandparent.parent() {
                        if !repo_root.as_os_str().is_empty() {
                            return Some(repo_root.to_path_buf());
                        }
                    }
                }
            }
        }
    }

    Some(exe_dir.to_path_buf())
}

/// Strip Windows `\\?\` verbatim prefixes produced by `fs::canonicalize()` for normal
/// `< 248`-char drive and UNC paths so browser CLI flags (`--user-data-dir`, `-profile`),
/// working directories, and copied MCP JSON configs remain clean and compatible.
pub fn normalize_windows_verbatim_path(path: PathBuf) -> PathBuf {
    let Some(raw) = path.to_str() else {
        return path;
    };
    if let Some(unc_rest) = raw.strip_prefix(r"\\?\UNC\") {
        let candidate = format!(r"\\{unc_rest}");
        if candidate.len() < 248 {
            return PathBuf::from(candidate);
        }
        return path;
    }
    if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        let bytes = stripped.as_bytes();
        if bytes.len() >= 2
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && stripped.len() < 248
        {
            return PathBuf::from(stripped);
        }
    }
    path
}

fn is_system_bin_dir(dir: &Path) -> bool {
    matches!(
        dir.to_str(),
        Some("/usr/bin" | "/bin" | "/usr/local/bin" | "/sbin" | "/usr/sbin")
    )
}

fn write_secret_file(path: &Path, content: &str) -> AppResult<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

        let mut file = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        file.write_all(content.as_bytes())?;
        file.write_all(b"\n")?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }

    #[cfg(not(unix))]
    {
        fs::write(path, format!("{content}\n"))?;
    }

    Ok(())
}

/// Locate a MaxMind `.mmdb` GeoIP database from env override, `data/geoip/`, or system caches.
fn detect_geoip_path(data_dir: &Path) -> Option<PathBuf> {
    if let Ok(env_path) = std::env::var("CAMOUFOX_GEOIP_PATH") {
        let path = PathBuf::from(env_path);
        if path.is_file() {
            return Some(path);
        }
    }

    let local_direct = data_dir.join("geoip.mmdb");
    if local_direct.is_file() {
        return Some(local_direct);
    }

    if let Some(found) = find_first_mmdb(&data_dir.join("geoip")) {
        return Some(found);
    }

    if let Some(base) = BaseDirs::new() {
        let cache = base.cache_dir();
        let known = cache
            .join("camoucore")
            .join("geoip")
            .join("mmdb")
            .join("geoip aio by daijro-combined.mmdb");
        if known.is_file() {
            return Some(known);
        }
        if let Some(found) = find_first_mmdb(&cache.join("camoucore").join("geoip")) {
            return Some(found);
        }
        if let Some(found) = find_first_mmdb(&cache.join("camoucat")) {
            return Some(found);
        }
    }

    None
}

fn find_first_mmdb(dir: &Path) -> Option<PathBuf> {
    if !dir.is_dir() {
        return None;
    }
    for entry in walkdir::WalkDir::new(dir)
        .max_depth(4)
        .into_iter()
        .flatten()
    {
        let path = entry.path();
        if path.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("mmdb"))
        {
            return Some(path.to_path_buf());
        }
    }
    None
}

fn detect_system_camoucat_cache() -> Option<PathBuf> {
    let base = BaseDirs::new()?;
    let cache = base.cache_dir();
    let direct = cache.join("camoucat");
    if direct.join("browsers").is_dir() {
        return Some(direct);
    }
    #[cfg(windows)]
    {
        let platformdirs_win = direct.join("camoucat").join("Cache");
        if platformdirs_win.join("browsers").is_dir() {
            return Some(platformdirs_win);
        }
    }
    if direct.is_dir() {
        Some(direct)
    } else {
        None
    }
}

// ============================================================================
// Secret Redaction & Diagnostics Log Ring Buffer
// ============================================================================

/// Redact auth tokens, proxy credentials (`scheme://user:pass@`), and auth headers from logs.
pub fn redact_secrets(input: &str, auth_token: &str) -> String {
    static URL_CREDS_RE: OnceLock<Regex> = OnceLock::new();
    static AUTH_HEADER_RE: OnceLock<Regex> = OnceLock::new();
    static KV_SECRET_RE: OnceLock<Regex> = OnceLock::new();

    let url_re = URL_CREDS_RE.get_or_init(|| {
        Regex::new(r"(?i)(https?|socks5h?)://[^/\s:@]+:[^/\s@]+@")
            .unwrap_or_else(|_| unreachable!("static regex is valid"))
    });
    let header_re = AUTH_HEADER_RE.get_or_init(|| {
        Regex::new(r"(?i)(authorization|proxy-authorization)\s*:\s*(bearer|basic)\s+\S+")
            .unwrap_or_else(|_| unreachable!("static regex is valid"))
    });
    let kv_re = KV_SECRET_RE.get_or_init(|| {
        Regex::new(r#"(?i)(password|passwd|auth_token|github_token)["']?\s*[:=]\s*["']?[^\s"',}]+"#)
            .unwrap_or_else(|_| unreachable!("static regex is valid"))
    });

    let mut out = if !auth_token.is_empty() {
        input.replace(auth_token, "[REDACTED]")
    } else {
        input.to_string()
    };
    out = url_re.replace_all(&out, "$1://[REDACTED]@").into_owned();
    out = header_re
        .replace_all(&out, "$1: $2 [REDACTED]")
        .into_owned();
    out = kv_re.replace_all(&out, "$1=[REDACTED]").into_owned();
    out
}

/// Thread-safe bounded ring buffer capturing recent application logs for `GET /api/diagnostics`.
#[derive(Debug)]
pub struct LogRingBuffer {
    entries: Mutex<VecDeque<LogEntry>>,
    capacity: usize,
    auth_token: String,
}

impl LogRingBuffer {
    pub fn new(capacity: usize, auth_token: String) -> Self {
        Self {
            entries: Mutex::new(VecDeque::with_capacity(capacity)),
            capacity: capacity.max(1),
            auth_token,
        }
    }

    pub fn push(&self, mut entry: LogEntry) {
        entry.message = redact_secrets(&entry.message, &self.auth_token);
        if let Ok(mut guard) = self.entries.lock() {
            if guard.len() >= self.capacity {
                guard.pop_front();
            }
            guard.push_back(entry);
        }
    }

    /// Return up to `limit` most recent log entries (oldest to newest within that slice).
    pub fn recent(&self, limit: usize) -> Vec<LogEntry> {
        let Ok(guard) = self.entries.lock() else {
            return Vec::new();
        };
        let len = guard.len();
        let skip = len.saturating_sub(limit);
        guard.iter().skip(skip).cloned().collect()
    }
}

// ============================================================================
// Runtime Handle Traits & Shared Application State
// ============================================================================

/// OS-agnostic control handle for a running browser process tree
/// (Win32 Job Object on Windows, PID/PGID process group on Linux/macOS).
pub trait ProcessHandle: Send + Sync {
    fn pid(&self) -> u32;
    fn is_alive(&self) -> bool;
    fn terminate(&self) -> AppResult<()>;
}

/// Control handle for a per-profile local proxy relay (`127.0.0.1:<ephemeral_port>`).
pub trait ProxyRelayHandle: Send + Sync {
    fn listen_port(&self) -> u16;
    fn upstream_diag(&self) -> RelayDiag;
    fn update_upstream(&self, proxy: Option<Proxy>) -> AppResult<()>;
    fn shutdown(&self);
}

/// Metadata + live process control stored in `AppState::running_profiles`.
pub struct RunningProfileEntry {
    pub profile_id: String,
    pub profile_name: String,
    pub engine: EngineType,
    pub core_version: String,
    pub window_class: String,
    pub debug_port: Option<u16>,
    pub ws_endpoint: Option<String>,
    pub relay_port: Option<u16>,
    pub started_at: String,
    pub handle: Arc<dyn ProcessHandle>,
}

impl RunningProfileEntry {
    pub fn to_diag(&self) -> RunningProfileDiag {
        RunningProfileDiag {
            profile_id: self.profile_id.clone(),
            name: self.profile_name.clone(),
            engine: self.engine,
            pid: self.handle.pid(),
            core_version: self.core_version.clone(),
            debug_port: self.debug_port,
            relay_port: self.relay_port,
            started_at: self.started_at.clone(),
        }
    }
}

/// Commands dispatched to an active Action Synchronizer background task.
#[derive(Debug, Clone)]
pub enum SyncCommand {
    Navigate(String),
    Stop,
}

/// Runtime holder for the active Action Synchronizer session.
#[derive(Default)]
pub struct SyncSessionHandle {
    pub status: SyncStatus,
    pub cmd_tx: Option<mpsc::UnboundedSender<SyncCommand>>,
}

/// Shared application state injected into Axum routers, MCP handlers, and background workers.
#[derive(Clone)]
pub struct AppState {
    pub db: Arc<Database>,
    pub paths: Arc<AppPaths>,
    pub auth_token: Arc<String>,
    pub running_profiles: Arc<RwLock<HashMap<String, RunningProfileEntry>>>,
    pub launching_profiles: Arc<Mutex<HashSet<String>>>,
    pub proxy_relays: Arc<RwLock<HashMap<String, Arc<dyn ProxyRelayHandle>>>>,
    pub core_tasks: Arc<RwLock<HashMap<String, CoreTaskStatus>>>,
    pub sync_session: Arc<RwLock<SyncSessionHandle>>,
    pub log_buffer: Arc<LogRingBuffer>,
}

impl AppState {
    /// Initialize directories, auth token, SQLite database (with migrations), and runtime registries.
    pub fn init(paths: AppPaths) -> AppResult<Self> {
        paths.ensure_dirs()?;
        let auth_token = paths.load_or_create_auth_token()?;
        let db = Database::open(&paths.db_path)?;

        Ok(Self::from_parts(paths, db, auth_token))
    }

    /// Construct `AppState` from pre-built components (useful for integration & unit tests).
    pub fn from_parts(paths: AppPaths, db: Database, auth_token: String) -> Self {
        let log_buffer = Arc::new(LogRingBuffer::new(LOG_RING_CAPACITY, auth_token.clone()));
        Self {
            db: Arc::new(db),
            paths: Arc::new(paths),
            auth_token: Arc::new(auth_token),
            running_profiles: Arc::new(RwLock::new(HashMap::new())),
            launching_profiles: Arc::new(Mutex::new(HashSet::new())),
            proxy_relays: Arc::new(RwLock::new(HashMap::new())),
            core_tasks: Arc::new(RwLock::new(HashMap::new())),
            sync_session: Arc::new(RwLock::new(SyncSessionHandle::default())),
            log_buffer,
        }
    }

    /// Collect snapshots of currently alive running profiles (pruning any already-exited handles
    /// and shutting down their matching dead local proxy relays as defense-in-depth).
    pub async fn running_profile_diags(&self) -> Vec<RunningProfileDiag> {
        let (diags, dead_relays) = {
            let mut guard = self.running_profiles.write().await;
            let mut dead: Vec<(String, Option<u16>)> = Vec::new();
            guard.retain(|id, entry| {
                if entry.handle.is_alive() {
                    true
                } else {
                    dead.push((id.clone(), entry.relay_port));
                    false
                }
            });
            let diags = guard.values().map(RunningProfileEntry::to_diag).collect();
            (diags, dead)
        };

        if !dead_relays.is_empty() {
            let mut relays = self.proxy_relays.write().await;
            for (profile_id, expected_port) in dead_relays {
                let matches = match (relays.get(&profile_id), expected_port) {
                    (Some(relay), Some(port)) => relay.listen_port() == port,
                    (Some(_), None) => true,
                    (None, _) => false,
                };
                if matches {
                    if let Some(relay) = relays.remove(&profile_id) {
                        relay.shutdown();
                    }
                }
            }
        }

        diags
    }

    /// Collect redacted snapshots of all active local proxy relays.
    pub async fn active_relay_diags(&self) -> Vec<RelayDiag> {
        let guard = self.proxy_relays.read().await;
        guard.values().map(|relay| relay.upstream_diag()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn auth_token_generation_and_persistence() {
        let tmp = TempDir::new().expect("tempdir");
        let paths = AppPaths::from_root(tmp.path().to_path_buf());

        let token1 = paths.load_or_create_auth_token().expect("create token");
        assert_eq!(token1.len(), 64);

        let token2 = paths.load_or_create_auth_token().expect("reload token");
        assert_eq!(token1, token2);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&paths.auth_token_path)
                .expect("meta")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn resolve_rel_blocks_traversal_and_absolute_paths() {
        let tmp = TempDir::new().expect("tempdir");
        let paths = AppPaths::from_root(tmp.path().to_path_buf());

        let ok = paths
            .resolve_rel("profiles/abc-123")
            .expect("valid relative path");
        assert_eq!(ok, paths.data_dir.join("profiles/abc-123"));

        assert!(paths.resolve_rel("../secret").is_err());
        assert!(paths.resolve_rel("/etc/passwd").is_err());
        assert!(paths.resolve_rel("").is_err());
    }

    #[test]
    fn redact_secrets_scrubs_credentials_and_tokens() {
        let raw = "Connecting socks5://alice:s3cr3t@1.2.3.4:1080 Authorization: Bearer tok_xyz password=\"hunter2\"";
        let scrubbed = redact_secrets(raw, "tok_xyz");
        assert!(!scrubbed.contains("s3cr3t"));
        assert!(!scrubbed.contains("tok_xyz"));
        assert!(!scrubbed.contains("hunter2"));
        assert!(scrubbed.contains("socks5://[REDACTED]@1.2.3.4:1080"));
    }

    #[test]
    fn log_ring_buffer_redacts_and_bounds() {
        let ring = LogRingBuffer::new(2, "secret-token-123".to_string());
        for i in 0..4 {
            ring.push(LogEntry {
                timestamp: "2026-12-21T00:00:00Z".into(),
                level: "ERROR".into(),
                target: "test".into(),
                message: format!("msg {i} secret-token-123"),
            });
        }
        let recent = ring.recent(10);
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].message, "msg 2 [REDACTED]");
        assert_eq!(recent[1].message, "msg 3 [REDACTED]");
    }

    #[test]
    fn resolve_root_from_exe_handles_cargo_target_standalone_and_system_dirs() {
        let release_bin = Path::new("/home/user/camoufox-manager/target/release/camoufox-manager");
        assert_eq!(
            resolve_root_from_exe(release_bin),
            Some(PathBuf::from("/home/user/camoufox-manager"))
        );

        let debug_bin = Path::new("/home/user/camoufox-manager/target/debug/camoufox-manager");
        assert_eq!(
            resolve_root_from_exe(debug_bin),
            Some(PathBuf::from("/home/user/camoufox-manager"))
        );

        let triple_bin = Path::new(
            "/home/user/camoufox-manager/target/x86_64-unknown-linux-gnu/release/camoufox-manager",
        );
        assert_eq!(
            resolve_root_from_exe(triple_bin),
            Some(PathBuf::from("/home/user/camoufox-manager"))
        );

        let standalone_bin = Path::new("/opt/camoufox-portable/camoufox-manager");
        assert_eq!(
            resolve_root_from_exe(standalone_bin),
            Some(PathBuf::from("/opt/camoufox-portable"))
        );

        assert_eq!(
            resolve_root_from_exe(Path::new("/usr/bin/camoufox-manager")),
            None
        );
        assert_eq!(
            resolve_root_from_exe(Path::new("/bin/camoufox-manager")),
            None
        );
        assert_eq!(
            resolve_root_from_exe(Path::new("/usr/local/bin/camoufox-manager")),
            None
        );
    }

    #[test]
    fn normalize_windows_verbatim_path_strips_short_drive_and_unc_prefixes() {
        assert_eq!(
            normalize_windows_verbatim_path(PathBuf::from(
                r"\\?\C:\Users\alice\camoufox-manager\data"
            )),
            PathBuf::from(r"C:\Users\alice\camoufox-manager\data")
        );
        assert_eq!(
            normalize_windows_verbatim_path(PathBuf::from(r"\\?\UNC\fileserver\share\camoufox")),
            PathBuf::from(r"\\fileserver\share\camoufox")
        );
        assert_eq!(
            normalize_windows_verbatim_path(PathBuf::from(r"D:\portable\camoufox")),
            PathBuf::from(r"D:\portable\camoufox")
        );

        // Paths at or above MAX_PATH safety threshold must keep `\\?\`.
        let long_verbatim = format!(r"\\?\C:\{}\data", "a".repeat(250));
        assert_eq!(
            normalize_windows_verbatim_path(PathBuf::from(&long_verbatim)),
            PathBuf::from(&long_verbatim)
        );
    }

    #[cfg(windows)]
    #[test]
    fn resolve_root_from_exe_handles_windows_paths() {
        let release_exe = Path::new(r"C:\Users\alice\camoufox-manager\target\release\camoufox.exe");
        assert_eq!(
            resolve_root_from_exe(release_exe),
            Some(PathBuf::from(r"C:\Users\alice\camoufox-manager"))
        );

        let triple_exe = Path::new(
            r"C:\Users\alice\camoufox-manager\target\x86_64-pc-windows-msvc\release\camoufox.exe",
        );
        assert_eq!(
            resolve_root_from_exe(triple_exe),
            Some(PathBuf::from(r"C:\Users\alice\camoufox-manager"))
        );

        let portable_exe = Path::new(r"D:\Tools\camoufox-manager\camoufox-manager.exe");
        assert_eq!(
            resolve_root_from_exe(portable_exe),
            Some(PathBuf::from(r"D:\Tools\camoufox-manager"))
        );
    }

    #[tokio::test]
    async fn running_profile_diags_reaps_matching_dead_relay_and_preserves_relaunched_relay() {
        use crate::models::ProxyProtocol;
        use std::sync::atomic::{AtomicBool, Ordering};

        struct DeadProc;
        impl ProcessHandle for DeadProc {
            fn pid(&self) -> u32 {
                99999
            }
            fn is_alive(&self) -> bool {
                false
            }
            fn terminate(&self) -> AppResult<()> {
                Ok(())
            }
        }

        struct MockRelay {
            port: u16,
            stopped: Arc<AtomicBool>,
        }
        impl ProxyRelayHandle for MockRelay {
            fn listen_port(&self) -> u16 {
                self.port
            }
            fn upstream_diag(&self) -> RelayDiag {
                RelayDiag {
                    profile_id: "p".into(),
                    listen_port: self.port,
                    upstream_protocol: ProxyProtocol::Http,
                    upstream_host: String::new(),
                    upstream_port: 0,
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

        let tmp = TempDir::new().expect("tempdir");
        let paths = AppPaths::from_root(tmp.path().to_path_buf());
        let db = Database::open_in_memory().expect("db");
        let state = AppState::from_parts(paths, db, "tok".into());

        // Case 1: Dead profile with matching relay port -> pruned AND relay shut down.
        let stopped_dead = Arc::new(AtomicBool::new(false));
        state.running_profiles.write().await.insert(
            "p-dead".into(),
            RunningProfileEntry {
                profile_id: "p-dead".into(),
                profile_name: "Dead".into(),
                engine: EngineType::Camoucat,
                core_version: "159".into(),
                window_class: "camou-prof-p-dead".into(),
                debug_port: None,
                ws_endpoint: None,
                relay_port: Some(41001),
                started_at: "2026-12-28T00:00:00Z".into(),
                handle: Arc::new(DeadProc),
            },
        );
        state.proxy_relays.write().await.insert(
            "p-dead".into(),
            Arc::new(MockRelay {
                port: 41001,
                stopped: Arc::clone(&stopped_dead),
            }),
        );

        // Case 2: Dead entry whose relay_port (41002) differs from current relay (41999) -> preserve 41999.
        let stopped_new = Arc::new(AtomicBool::new(false));
        state.running_profiles.write().await.insert(
            "p-relaunched".into(),
            RunningProfileEntry {
                profile_id: "p-relaunched".into(),
                profile_name: "Relaunched".into(),
                engine: EngineType::Camoucat,
                core_version: "159".into(),
                window_class: "camou-prof-p-relaunched".into(),
                debug_port: None,
                ws_endpoint: None,
                relay_port: Some(41002),
                started_at: "2026-12-28T00:00:00Z".into(),
                handle: Arc::new(DeadProc),
            },
        );
        state.proxy_relays.write().await.insert(
            "p-relaunched".into(),
            Arc::new(MockRelay {
                port: 41999,
                stopped: Arc::clone(&stopped_new),
            }),
        );

        let diags = state.running_profile_diags().await;
        assert!(diags.is_empty());
        assert!(stopped_dead.load(Ordering::SeqCst));
        assert!(!state.proxy_relays.read().await.contains_key("p-dead"));
        assert!(!stopped_new.load(Ordering::SeqCst));
        assert!(state.proxy_relays.read().await.contains_key("p-relaunched"));
    }
}
