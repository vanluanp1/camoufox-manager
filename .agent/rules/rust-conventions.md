# Rust Coding Conventions (Mandatory for AI & Human Maintainers)

These rules are enforced across `camoufox-manager` to guarantee single-binary cross-platform reliability (Linux + Windows), MCP Stdio protocol safety, and zero silent regressions.

---

## 1. Stdout & Logging Discipline (CRITICAL)

* **NEVER use `println!`, `print!`, `eprintln!`, `dbg!`, or `std::io::stdout()` outside `src/mcp.rs`.**
  * `Cargo.toml` enforces `[lints.clippy] print_stdout = "deny"` and CI runs `cargo clippy --all-targets -- -D warnings -D clippy::print_stdout`.
  * Reason: In `--mcp` mode, `stdout` is exclusively owned by JSON-RPC 2.0 framing. A single stray `println!` corrupts the MCP client session. (`build.rs` is the sole exception using `#![allow(clippy::print_stdout)]` strictly for `cargo:rerun-if-changed=...` directives.)
* **Use `tracing` macros exclusively:** `tracing::error!`, `tracing::warn!`, `tracing::info!`, `tracing::debug!`, `tracing::trace!`.
* **Log destination:** `tracing_subscriber` writes structured output to **`stderr`** and rotating JSON lines to **`data/logs/app.jsonl`** (`tracing-appender`), feeding the in-memory ring buffer exposed by `GET /api/diagnostics`.
* **Mandatory Secret Redaction:**
  * NEVER log raw proxy URLs containing `username:password`, raw `Proxy-Authorization` headers, `data/auth.token`, AES backup passwords, or `GITHUB_TOKEN`.
  * Implement custom `Debug` or helper formatters (e.g., `Proxy::redacted_display()`) that render `socks5://***@host:port`.
  * Pass every diagnostic log string through the central secret redactor before returning it from `/api/diagnostics` or `get_diagnostics`.

---

## 2. Error Handling (`thiserror` + `anyhow`)

* **Domain & API errors (`src/error.rs`):** Define structured error variants with `thiserror::Error` in `AppError`. Implement Axum `IntoResponse` with explicit HTTP status codes (`400`, `401`, `403`, `404`, `409`, `500`) and machine-readable error codes.
* **Internal utilities / CLI bootstrap:** `anyhow::Result` is acceptable inside `main.rs` startup or internal helpers, converted cleanly into `AppError` at module boundaries.
* **NEVER use `.unwrap()`, `.expect()`, `panic!()`, `todo!()`, or `unimplemented!()` in production code paths.**
  * Allowed ONLY inside `#[cfg(test)]` modules or provably infallible compile-time static literals (prefer `ok_or_else` / `?` even there).
* **Attach actionable context:** Include `profile_id`, `engine`, `path`, or `os` in error messages without leaking credentials.

---

## 3. Async Runtime & Locking Rules (`tokio` + `rusqlite`)

* **Never hold a `std::sync::Mutex` across an `.await` point.** Scope lock guards tightly inside `{ ... }` blocks or use `tokio::sync::{Mutex, RwLock}` only when an async guard is genuinely required.
* **Offload blocking I/O:** `rusqlite` queries, ZIP compression/extraction, `VACUUM INTO`, `Argon2id` key derivation, and `SHA-256` hashing of large core files MUST run inside `tokio::task::spawn_blocking` when invoked from Axum/MCP handlers so the async executor never stalls proxy relays.
* **Bounded resources:** Always set explicit timeouts on outbound HTTP/proxy checks (`reqwest::ClientBuilder::timeout`) and WebSocket handshakes (`tokio::time::timeout`).
* **Graceful cancellation:** Every background proxy relay, download task, and synchronizer loop must support clean shutdown via `tokio::sync::watch` or `CancellationToken` / `oneshot` when a profile stops or the app exits.

---

## 4. Cross-Platform Isolation (`Linux` & `Windows`)

* **Isolate OS-specific code behind traits and `#[cfg(...)]` modules:**
  * Window tiling: `src/window_tiler/linux.rs` (`#[cfg(target_os = "linux")]`) and `src/window_tiler/windows.rs` (`#[cfg(target_os = "windows")]`).
  * Process tracking: `src/process.rs` isolates `windows-sys` Job Objects (`#[cfg(windows)]`) from Unix process groups (`#[cfg(unix)]`).
* **Pure-Rust TLS & SQLite only:** Always use `reqwest` with `rustls-tls` (disable default OpenSSL features) and `rusqlite` with `bundled` feature so both `ubuntu-latest` and `windows-latest` CI runners build without system C library headaches.
* **Direct Process Spawning:** Always spawn browsers with `std::process::Command` / `tokio::process::Command` directly (`Command::new(&binary_path)`). **NEVER** wrap browser invocations in `sh -c` or `cmd.exe /C` (breaks quoting, leaks env limits on Windows, breaks PID/Job tracking).
* **Path Portability:**
  * Persist relative forward-slash paths in SQLite (`profiles/<id>`).
  * Construct OS paths at runtime with `Path::join`, never string concatenation with `\` or `/`.
  * Set restrictive permissions (`0o600`) on `data/auth.token` under `#[cfg(unix)]`.

---

## 5. Security & Anti-Detect Coding Rules

* **No silent debug flags:** Never default `enable_debug` to `true`.
* **No `Runtime.enable` in `src/synchronizer.rs`:** Add a unit test or assertion verifying CDP slave commands never emit `"Runtime.enable"`.
* **Strict UTF-8 chunking:** When chunking `CAMOU_CONFIG_*` and `CAMOU_PREFS_*` to `<= 2048` bytes, split strictly on UTF-8 `char` boundaries (`is_char_boundary`), never raw byte slices (`&s[..2048]`) which panic on multi-byte characters.
* **No unsafe unless strictly required for Win32 FFI:** Any `unsafe` block (e.g., `windows-sys` `CreateJobObjectW`, `EnumWindows`, `SetWindowPos`) MUST carry a `// SAFETY: ...` comment explaining pointer validity, lifetime, and error checking.

---

## 6. Native Desktop GUI Rules (`eframe` / `egui` in `src/gui/`)

Hard-won rules from live KDE Plasma Wayland (`1920×1080 @ 1.25×`) and `1000×620` min-viewport QA:

* **Disable `vsync` on Linux Wayland (`src/gui/mod.rs`):** Always set `vsync: !(cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some())` in `eframe::NativeOptions`. Enabling `vsync` on Mesa Wayland deadlocks `eglSwapBuffers` and triggers KWin `(Not Responding)`.
* **Never block `eframe::App::update()`:** Spawn all DB, network, browser launch, backup, and sync calls onto the shared `tokio::runtime::Handle`, send `GuiEvent` back through `mpsc`, and call `ctx.request_repaint()`.
* **Keep embedded Noto Sans glyph test green:** Bundled `NotoSans-{Regular,Bold}.ttf` covers all Vietnamese diacritics but **lacks** decorative dingbats (`'✕'`, `'→'`, `'↔'`, `'▼'`, `'▶'`, `'★'`). Use Noto-safe ASCII/text (`"X"`, `"->"`, `"<->"`, `"v"`, `">"`, `"[Chính]"`). Never delete or ignore `gui::theme::tests::all_gui_source_non_ascii_glyphs_are_supported_by_noto_sans`.
* **Never wrap horizontal toasts in `Layout::bottom_up`:** `Area::anchor(Align2::RIGHT_BOTTOM, Vec2::new(-18.0, -18.0))` already grows upward from the bottom-right corner. Putting `Layout::bottom_up(Align::RIGHT)` around toasts reverses inner `ui.horizontal` to RTL AND causes inner `Layout::left_to_right` to expand vertically across the window (~450px). Use plain `ui.vertical` + `ui.horizontal` with a `max_width` text container.
* **Guard widgets inside `Layout::right_to_left`:** Any multi-part widget (`stat_chip`, `dot_pill_badge`) rendered inside an RTL row MUST wrap its contents in `ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), ...)` so dots/labels/values never reverse or overlap.
* **No stretched or mid-word-wrapped pills:** Set `ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend)` inside `pill_badge` / `dot_pill_badge`, and wrap `egui::Grid` badge cells in `ui.horizontal(|ui| ...)` so multi-line rows never stretch frames vertically.
* **Fit `1000×620` minimum viewport & `1.25×` HiDPI:**
  * Keep Profiles table at 6 compact columns and Proxies table at 7 compact columns so all action buttons stay visible without horizontal clipping down to `1000px` logical width.
  * Bound every modal's `ScrollArea::vertical().max_height((ctx.screen_rect().height() - 120.0).max(260.0))` so footer submit/cancel buttons remain reachable at `620px` height.
  * Collapse multi-column cards (`ui.columns(3, ...)`) to 1 column below `860px` available width, and close view-scoped modals on sidebar tab switch (`close_view_modals()`).
* **Destructive confirmations & in-flight button guards:** Require confirmation modals before destructive deletes (Profile, Proxy, Core — and disable Core Delete on the active core) and Restore. Track in-flight busy sets (`starting_core_installs`, `pending_core_task_ids`, `activating_cores`, `adding_proxies`, `sync_busy`, `tiling_busy`, `cloning_profiles`) to prevent double-click races. Inspect `errors` arrays in bulk results (`summarize_bulk_result`) instead of blindly showing green success toasts.

---

## 7. Testing & Verification Standards

Every PR or feature module MUST satisfy:

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings -D clippy::print_stdout
cargo test
```

Required unit test coverage (must run offline with zero network dependency; current baseline **89/89 tests**):
1. **SQLite Migrations (`src/db.rs`):** Run all migrations on `:memory:`, verify `PRAGMA user_version`, CRUD roundtrips, foreign keys, and `VACUUM INTO` onto a temp file.
2. **Fingerprint, `CAMOU_PREFS` & Chunking (`src/fingerprint.rs`, `src/engine/`):** Verify `CAMOU_CONFIG_1..N` / `CAMOU_PREFS_1..N` chunks are `<= 2048` bytes, valid UTF-8, reassemble identically, reject non-`i32` ints (`> i32::MAX`) & floats/objects, verify Smart UA Sync, and test `start_url`/`extra_args` flag-injection guards.
3. **Local Proxy Relay & Strict Proxy Parser (`src/proxy_relay.rs`, `src/proxy_checker.rs`):** Mock upstream TCP on `127.0.0.1:0` for HTTP CONNECT/SOCKS5 auth + hot-swap; test strict IPv6 bracketing, explicit `:port` requirement, whitespace host rejection, and bulk deduplication.
4. **Backup, Restore & Core Manager (`src/backup.rs`, `src/core_manager.rs`):** Roundtrip `.cfbak` AES-256-GCM encrypt/decrypt, cache exclusion, cross-OS `cookies/<profile_id>.json`, `RestoreMode::Full` host-core preservation, tokenized OS/arch GitHub asset matching (excluding `darwin` on Windows), and `extract_tar_safe` internal vs escaping symlinks.
5. **Sync, Launch Guard & Security (`src/synchronizer.rs`, `src/lib.rs`, `src/api.rs`, `src/mcp.rs`):** Verify BiDi `session.end` on restart + zero-slave failure guard, atomic `LaunchGuard` `409 Conflict` on concurrent double-launch, `401`/`403` auth/Origin guards, MCP `confirm: true`, and secret redaction.
6. **Native GUI & Launch Resilience (`src/gui/theme.rs`, `src/config.rs`, `src/main.rs`):** Verify embedded 256×256/64×64 icons, Noto Sans TTF `cmap` coverage across all `src/gui/*.rs`, executable-anchored `AppPaths::detect()`, and `bind_local_listener` fallback vs strict mode.
