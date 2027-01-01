# Changelog

All notable changes to `camoufox-manager` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

> **Maintainer Rule:** Every SQLite schema migration, MCP tool addition/change, REST API contract change, or browser core compatibility update MUST be logged here.

---

## [0.1.4] - 2027-01-01

### Added & Redesigned
* **Obsidian Matte Dark UI v2 Overhaul — Dolphin{anty} / GPM Login Minimalism (`src/gui/*.rs`, `src/main.rs`):**
  * Eliminated all 9 raw `ui.columns(...)` calls across `src/gui/` (fixing 2-column card overlap on Browser Cores, Sync & Tiler, Backup, and Settings) by introducing strictly clipped `theme::responsive_two_col` / `responsive_two_col_mut` helpers and exact-size galley painting for `dot_pill_badge`, `pill_badge`, and `stat_chip` (immune to RTL blowout and vertical stretch).
  * Refined Obsidian Matte palette (`#090c12` canvas, `#0d111a` 204px sidebar with minimalist footer strip, `#111622` cards, `#161d2d` borderless inset rows, `#4f6ef7` brand accent), friendly Vietnamese nav (`Hồ sơ`, `Proxy`, `Đồng bộ`, `Trình duyệt`, `Sao lưu`, `Cài đặt`), single-row 48px contextual topbar (zero right-edge clipping across `1000px–4K`), `Ctrl+1..6` / `Ctrl+N` shortcuts, and hidden `--tab <profiles|proxies|sync|cores|backup|settings>` CLI flag.
  * Replaced shrink-wrapped `egui::Grid` tables in **Profiles** and **Proxies** with **100% full-width proportional tables** (eliminating empty right-side voids, with `ui.new_child` cursor-safe cells and `60px` rows), split **Đồng bộ** into 2 clean GPM sub-tabs (`Xếp cửa sổ (Grid)` with 4 preset cards | `Đồng bộ thao tác (Sync)` 3-step flow), simplified **Trình duyệt** cards with collapsible manual version input, and split **Cài đặt** into 3 clean sub-tabs (`Cài đặt chung` | `Kết nối AI (MCP)` | `Chẩn đoán & Nhật ký`).
* **Host OS Auto-Detection & 3-Mode Inline Proxy Picker (`src/gui/profiles.rs`, `src/gui/mod.rs`, `web/`):**
  * Create Profile now automatically detects and defaults `os_target` and initial fingerprint to the host OS (`OsTarget::current_host()` in Native GUI; `state.diagnostics.os` / platform fallback in Web UI) instead of hardcoding Windows.
  * Added a **3-mode Proxy selector** (`Trực tiếp` | `Chọn từ kho (N)` | `+ Nhập Proxy`) right inside the Create/Edit Profile modal in both Native GUI and Embedded Web UI, supporting inline proxy parsing/creation (`host:port:user:pass`, `http://`, `https://`, `socks5://`) with inline error feedback, rollback/dedup safety, and automatic Profiles + Proxies refresh.
  * Simplified Create/Edit Profile modal with collapsed **`Tùy chọn nâng cao`** (Tags, Core Pin, Opt-in Debug, Fingerprint JSON Preview + `Random Fingerprint`) so Save/Cancel fit without scrolling.
* **Automatic Pre-Launch Proxy GeoIP & Timezone Sync (`src/models.rs`, `src/lib.rs`, `src/gui/mcp_diag.rs`, `web/`):**
  * Added `service::sync_proxy_geo_before_launch` inside `service::launch_profile` (bounded `6s` timeout so unreachable proxies never block launch): newly added `Unchecked` proxies (or proxies missing `timezone`/`exit_ip`) are **always** checked and synced (`timezone`, `locale`, `Accept-Language`, `geolocation`, `webrtc:ipv4`/`ipv6`, persisted to SQLite when changed) immediately before spawning the browser.
  * Added `AppSettings::auto_sync_geoip_on_launch` (default `false`, backwards-compatible via `#[serde(default)]`) with matching toggles in both the Native Desktop GUI (`src/gui/mcp_diag.rs`) and Embedded Web UI (`web/index.html`, `web/app.js`) so rotating/residential proxies can optionally re-check GeoIP & timezone on every launch (full offline Linux test suite: **149/149 passing** — `148` lib + `1` bin).

---

## [0.1.3] - 2026-12-28

### Fixed (Deep Audit Track A — Fingerprint Coherence, Browser Realism & Leak Protection)
* **Launch-Time Binary ↔ UA / Client Hints Alignment & Hardware Realism (`src/lib.rs`, `src/models.rs`, `src/fingerprint.rs`):**
  * Invoked `fingerprint::smart_ua_sync` inside `service::launch_profile` immediately after `resolve_core_for_profile` (persisting `updated_at` when changed) so every launch aligns `User-Agent`, `Sec-CH-UA`, and full 4-part Chromium `--fingerprint-brand-version` to the resolved binary version while preserving hardware/seed/screen/GPU/locale/timezone.
  * Bumped `DEFAULT_CHROMIUM_MAJOR` and `FingerprintConfig::baseline` Chromium default from `136` → `150`, added `MACOS_HW_CONCURRENCY_POOL = &[8, 10, 12, 16]` (preventing impossible 4-core Apple Silicon Macs), and added Windows 11 24H2 (`19.0.0`) & macOS Sequoia (`15.2.0`) platform versions.
* **Chromium `--accept-lang`, WebRTC Dual-Switch, Memory, Window Clamp & Linux `Intl` (`src/fingerprint.rs`, `src/engine/chromium.rs`, `src/engine/mod.rs`, `src/models.rs`):**
  * Added `format_chromium_accept_lang` / `sanitize_chromium_accept_lang` so Chromium `--accept-lang` strictly emits plain comma-separated BCP-47 tags without `;q=...` quality weights (fixing duplicated `Accept-Language: ...;q=0.9;q=0.8` and `navigator.languages` corruption on both fresh and legacy profiles).
  * Emitted BOTH `--webrtc-ip-handling-policy=disable_non_proxied_udp` (Chromium 150+) and `--force-webrtc-ip-handling-policy=disable_non_proxied_udp` (Chromium 132–149), and added `--webrtc-ip-handling-policy` & `--disable-non-proxied-udp` to `ALWAYS_BLOCKED` `extra_args`.
  * Clamped `--window-size` inside spoofed `avail` dimensions (`avail_w.min(1280),avail_h.min(720)`), emitted `--fingerprint-memory` when `device_memory > 0`, added `--fingerprint-platform-version` fallback, and set Linux `LANG`/`LC_ALL` POSIX UTF-8 env (`bcp47_to_posix_utf8`) so ICU/`Intl` matches `--lang`.
* **Camoucat Linux `FONTCONFIG_FILE`, Startup `Intl`, Window Clamp, Config Projection & Partial GeoIP/WebRTC (`src/engine/camoucat.rs`, `src/fingerprint.rs`, `src/lib.rs`, `src/api.rs`):**
  * Generated per-profile `<user_data_dir>/camoucat-fonts.conf` from `<core_dir>/fontconfig/{windows,macos,linux}/fonts.conf` + `fonts/groups.json` and exported `FONTCONFIG_FILE` on Linux so spoofed Windows/macOS fonts render cleanly with zero host Linux font leaks.
  * Injected `intl.locale.requested` and `intl.accept_languages` into `CAMOU_PREFS_*` when unset, clamped `-width`/`-height` inside spoofed avail dimensions (with GTK CSD margin) so `window.outer* <= screen.*`, and projected `navigator.appVersion`, `locale:language`/`region`/`all`, `screen.availTop`/`availLeft`, and `input:windowsKeyboard`.
  * Kept WebRTC proxy-only prefs (`media.peerconnection.ice.proxy_only_if_behind_proxy` & `proxy_only_if_pbmode`) enabled whenever `relay_port > 0` (preventing UDP leaks after Direct → Proxy hot-swap).
  * Wired `apply_proxy_geo_to_fingerprint` (handling partial GeoIP `country`/`timezone`/`exit_ip` → `webrtc:ipv4`/`ipv6` across create, update, bulk assign, and check) and `clear_proxy_network_fp` on proxy unassign or delete.

### Hardened & Fixed (Deep Audit Track B — Backend Security, Relay, Core, Sync, Backup & MCP)
* **Local Proxy Relay (`src/proxy_relay.rs`):** Enforced `MAX_ACTIVE_CONNECTIONS = 256` semaphore cap, wired `tokio::select!` shutdown cancellation across pre-tunnel SOCKS5/HTTP handshakes (immediate close on `stop_profile`), rejected empty SOCKS5 domains/zero ports, and added anti-slowloris `timeout_at` total header deadlines.
* **Core Manager (`src/core_manager.rs`):** Added `60s` per-chunk streaming read timeout, cleaned up `.tmp/` and corrupt `.download` artifacts on extraction failure, bounded `core_tasks` map (`64` finished tasks), and sorted discovered cores deterministically by semver.
* **Action Synchronizer (`src/synchronizer.rs`, `src/lib.rs`):** Serialized session lifecycle with a dedicated mutex lock and added `on_profile_stopped` hook in `service::stop_profile` to immediately prune stopped/deleted slaves and auto-stop sync when no slaves remain.
* **Backup Merge & Decompression Caps (`src/backup.rs`):** Enforced `validate_safe_profile_id` in `RestoreMode::Merge`, required exact 5-field `(protocol, host, port, username, password)` match before reusing existing proxies on ID collision, and enforced zip-bomb limits (`16 MiB` metadata, `100,000` entries, `4 GiB` total extracted bytes).
* **Fingerprint Bounds & MCP Batch Cap (`src/lib.rs`, `src/mcp.rs`):** Extended `validate_profile_fingerprint` to reject out-of-range `GeoLocation`, zero/negative screen dimensions, `DPR`, `CPU`, and `color_depth`; enforced `MAX_MCP_BATCH_SIZE = 64` returning JSON-RPC `-32600` on oversized batches.

### Fixed (Deep Audit Track C — Native GUI & Embedded Web UI Resilience)
* **Ghost Selection Pruning & Visible Bulk Scoping (`src/gui/`, `web/app.js`):** Pruned deleted profile/proxy IDs across Backup, Sync, Tiler, Profiles, and Proxies selections; scoped bulk actions strictly to currently visible filtered rows; preserved Tiler uncheck state across live polls.
* **Concurrency, Modal & Preview Guards (`src/gui/`, `web/app.js`):** Added `bulk_busy` / `savingSettings` guards, `Escape` & mid-flight modal close guards (with `confirmCallback` cleanup and always-closeable `CookiesModal`), synced `ProfileEditorModal` Pin core UA previews, added Sync Broadcast `https://` auto-prepend, and tightened narrow Backup/Diagnostics responsive layout (**139/139** offline Linux tests passing: `138` lib + `1` bin).

---

## [0.1.2] - 2026-12-28

### Added & Improved (Documentation)
* **First-Class Linux Documentation (`README.md`, `docs/README.vi.md`):** Added prebuilt Linux binary installation (`camoufox-manager-linux-x86_64` + `camoufox-manager-linux-x86_64.sha256` verification, portable `~/Applications/camoufox-manager/` layout, GUI / `--headless` / `--mcp` modes), source-build dependencies for **Arch / CachyOS**, **Ubuntu / Debian**, and **Fedora** with `./run.sh` flags, `~/.cache/camoucat/` & GeoIP auto-discovery notes, Wayland `vsync: false` / `WINIT_UNIX_BACKEND=x11` / SSH `--headless` tips, and per-DE Linux Window Tiler setup.

### Fixed (Linux QA Track 1 — GUI, Web UI, Fingerprint Integrity & Packaging)
* **Linux `.desktop` Installer Path & Escaping (`scripts/install-desktop.sh`, `assets/camoufox-manager.desktop.template`):** Canonicalizes `EXEC_PATH` to an absolute path, sets `WORK_DIR` to `$REPO_DIR` for Cargo `target/{release,debug}` builds or `dirname "$EXEC_PATH"` for standalone portable binaries, applies Freedesktop double-quoting & special-character escaping (`__EXEC_CMD__`, `__TRY_EXEC__`, `__WORK_DIR__`), and sets `Categories=Network;WebBrowser;` for zero `desktop-file-validate` errors/warnings/hints.
* **Strict Profile Fingerprint Engine/OS Validation (`src/lib.rs`, `src/api.rs`, `web/app.js`):** Added `service::validate_profile_fingerprint` in `create_profile` and `update_profile` rejecting mismatched `fp.os`, engine payload, `chromium.platform`, or forbidden `extra_args` with `400 Bad Request`; added `invalidatePendingFingerprint()` and `isPendingFingerprintCompatible()` in `web/app.js` whenever Engine, OS, Core, or Proxy changes.
* **Native GUI Bulk Proxy Partial Errors (`src/gui/proxies.rs`, `src/gui/mod.rs`):** Added `summarize_add_proxies_result` so partial parse errors display `ToastKind::Warning` with the first error message and preserve `raw_input` instead of clearing the textarea with a green toast.
* **Embedded Web UI `1280×720` Backups Fit (`web/app.js`, `web/style.css`):** Added `.backup-filename` ellipsis truncation + responsive `.grid-2-asym` tightening so `#backups-table` renders with `0px` horizontal overflow at `1280×720` and `1440×900`.

### Fixed (Linux QA Track 2 — Runtime, Wayland Tiling, Atomic Restore & Proxy Parser)
* **External Exit Proxy Relay Leak (`src/process.rs`, `src/config.rs`):** Fixed `spawn_exit_watcher` to still reap the watched relay port when `running_profiles` was already pruned (`None => true`, keeping the `watched_relay_port` guard against stale relaunch races), plus defense-in-depth dead-relay cleanup in `AppState::running_profile_diags()`.
* **Camoucat Linux Wayland `app_id` Matching (`src/engine/camoucat.rs`):** Under `#[cfg(target_os = "linux")]`, passes both `--class` and `--name` plus `MOZ_APP_REMOTINGNAME=<window_class>` so Wayland compositors (`kwin_wayland`, Hyprland, Sway, `kdotool`) and X11 (`WM_CLASS`) reliably match `camou-prof-<id>`.
* **KDE KWin 6 Panel/Dock Grid Projection (`src/window_tiler/linux.rs`):** Updated `build_kwin_tile_script` to query live `workspace.clientArea(KWin.MaximizeArea, ...)` and project non-overlapping `(cols, rows, gap)` grids cleanly inside usable monitor bounds without clipping behind top panels or bottom docks.
* **Atomic SQLite Full Restore Rollback (`src/db.rs`, `src/backup.rs`):** Added `FullRestorePlan` + `Database::apply_full_restore_tx` executing all Full Restore deletes and inserts inside a single SQLite `conn.transaction()`, ensuring any mid-restore FK/constraint failure rolls back 100% cleanly and removes `.restore-stage-*` temp dirs without wiping live profiles/proxies/settings.
* **Bracketed IPv6 Proxy Parsing with `@` in Password (`src/proxy_checker.rs`):** Validated `[ipv6]:port[:user:pass]` before `rsplit_once('@')` so inputs like `[::1]:8081:u:p@ss` parse cleanly (full Linux offline test suite: **110/110 passing** — `109` lib + `1` bin).

---

## [0.1.1] - 2026-12-27

### Security
* **Full Restore Path Escape & Staging Hardening (`src/backup.rs`):** Enforced strict `profiles/<safe_id>` direct-child path validation (`validate_safe_profile_id` + `resolve_profile_dir_strict`) before deleting or moving profile directories during Full Restore, added unique `.restore-stage-<uuid>` staging with automatic rollback cleanup on failure, and cleared host-specific `core_remote_*` / `core_etag_*` metadata on cross-OS restore.
* **Chained-Symlink Tar Extraction Guard (`src/core_manager.rs`):** Added ancestor symlink validation (`ensure_no_symlink_ancestors`) in `extract_tar_safe` to prevent tar archives from escaping `dest_dir` through intermediate symlinked directories.
* **Persisted Chromium `extra_args` Validation (`src/engine/mod.rs`, `src/engine/chromium.rs`, `src/lib.rs`):** Unified CLI flag blocklists into `engine::validate_extra_args` and enforced validation both at profile creation/update and inside `ChromiumEngine::build_launch_spec` so stored `fingerprint.chromium.extra_args` cannot inject `--remote-debugging-port`, `--proxy-server`, `--no-proxy-server`, `--proxy-auto-detect`, `--host-resolver-rules`, or `--force-webrtc-ip-handling-policy`.
* **HTTPS Upstream Proxy TLS Encryption (`src/proxy_relay.rs`):** Wrapped `ProxyProtocol::Https` upstream connections (both `CONNECT` tunnels and plain HTTP forwarding) in `tokio-rustls` + `rustls` (`ring`) + `webpki-roots` TLS so `Proxy-Authorization` headers and target hostnames are never transmitted in plaintext over HTTPS proxy links.
* **Expanded Loopback IPv6 & HTTP MCP JSON-RPC Compliance (`src/api.rs`, `src/mcp.rs`):** Updated `is_loopback_hostname` to parse `std::net::IpAddr::is_loopback()` (supporting expanded IPv6 `[0000:...:0001]` and `127.0.0.2`), returned standard JSON-RPC `-32700` parse errors on malformed `/mcp` JSON payloads, and returned JSON-RPC `-32600` when a `notifications/*` request erroneously includes an `id`.

### Fixed
* **Proxy Line Parser Edge Cases (`src/proxy_checker.rs`):** Prioritized valid `host:port:user:pass` parsing before `rsplit_once('@')` so passwords containing `@` or `:` parse accurately, and bypassed `url::Url::parse` when raw `#`/`?`/`/` delimiters appear inside scheme credentials before `@`.
* **Core Manager Concurrency, SHA-256 Cache & HTTP 416 Resume (`src/core_manager.rs`, `src/backup.rs`):**
  * Prevented concurrent downloads for the same engine (`409 Conflict`), auto-reset stale `.download` files on HTTP `416 Range Not Satisfiable`, resolved sibling `.sha256` assets before caching, validated host OS/arch on cached release URLs, replaced hardcoded `0.1.0` User-Agent with `CARGO_PKG_VERSION`, and prevented duplicate `is_active = 1` core rows during Full Restore.
* **Process Exit Watcher Race (`src/process.rs`, `src/lib.rs`):** Guarded `spawn_exit_watcher` with `watched_relay_port` and stopped removing relays when `running_profiles` no longer holds the watched PID, preventing stale exit watchers from terminating a relaunched profile's proxy relay.
* **Action Synchronizer Teardown Under Backlog (`src/synchronizer.rs`):** Added a `watch` cancellation channel (`cancel_rx`) to slave workers so `stop_sync()` immediately aborts queued jitter delays and completes W3C WebDriver BiDi `session.end` promptly even under heavy event bursts.
* **REST API & Settings Validation (`src/api.rs`):** Added read-only `POST /api/fingerprint/preview` and clamped negative `default_click_jitter_px` to `0` in `PUT /api/settings`.
* **Native Desktop GUI (`src/gui/`):**
  * Refreshed cores & backups after Backup Restore (`src/gui/mod.rs`).
  * Prevented `Cores` Auto-Update toggle and failed saves from clobbering unsaved Global Settings drafts (`saving_settings` guard + `from_global_panel` flag in `src/gui/{mod,mcp_diag,cores}.rs`).
  * Wired `default_grid_cols`/`default_grid_rows` into `SyncTilerViewState` (`grid_dims_dirty` tracking in `src/gui/sync_tiler.rs`).
  * Stopped opening the Edit Profile modal from persisting temporary Sync `debug_enabled` flags into `debug_prefs`, and guarded `spawn_quick_arrange` with `tiling_busy` (`src/gui/profiles.rs`).
* **Embedded Web UI (`web/app.js`):**
  * Switched Edit Profile "Ngẫu nhiên Fingerprint" to read-only `POST /api/fingerprint/preview` so clicking Cancel never mutates SQLite.
  * Surfaced partial parse errors (`res.errors`) during bulk proxy import without wiping the textarea.
  * Kept live polling active in the Sync & Tiler view and during active Sync sessions, refreshed settings & cores after Backup Restore, and used backend `res.imported` count on Cookie Import.

---

## [0.1.0] - 2026-12-27

### Added
* **Dual-Engine Profile Manager (Pure Rust, Single Binary):**
  * Native support for **Camoucat (Camoufox / Firefox)** via `CAMOU_CONFIG_1..N` / `CAMOU_PREFS_1..N` chunked env vars (`<= 2048` bytes/var) and **`adryfish/fingerprint-chromium`** via CLI flags (`--fingerprint`, `--fingerprint-platform`, `--fingerprint-brand`, `--host-resolver-rules`).
  * Pure-Rust realistic fingerprint generator + **Smart UA Sync** (updates browser version tokens while preserving hardware/WebGL/canvas/screen identity).
* **Built-in Local Proxy Relay (`src/proxy_relay.rs`):**
  * Per-profile ephemeral `127.0.0.1:0` proxy forwarder handling HTTP CONNECT `Proxy-Authorization` and SOCKS5 RFC 1929 authentication with live hot-swap and zero credentials in browser CLI/prefs.
  * Async Tokio proxy checker + local GeoIP (`maxminddb`).
* **Native Desktop GUI & Custom Branding (`src/gui/`, `assets/`, `build.rs`, `scripts/install-desktop.sh`):**
  * Pure-Rust Native Desktop GUI built with **`eframe 0.31` / `egui 0.31`** (`glow` + `wayland` + `x11`) as the default entrypoint, running Axum Local API + HTTP MCP in a background Tokio runtime (with `--headless` for server-only mode and `--mcp` for Stdio MCP).
  * Embedded Vietnamese-capable **Noto Sans** fonts (`assets/fonts/NotoSans-{Regular,Bold}.ttf`) and custom cyber-fox shield app icon (`assets/icon-{64,256,512}.png`, `assets/icon.ico`, served on Web UI at `GET /icon.png`).
  * Windows `.exe` icon & PE version metadata embedding via `build.rs` (`winresource`), plus Linux/CachyOS KDE application menu installer (`scripts/install-desktop.sh` + `assets/camoufox-manager.desktop.template`).
* **Embedded Dark-Mode Web UI (`web/`):**
  * Pure vanilla HTML5/CSS3/ES2022 dashboard embedded via `rust-embed` (Profiles, Proxies, Synchronizer & Window Tiler, Browser Cores, Backup & Restore, MCP & Diagnostics) with custom `/icon.png` branding.
* **Cross-Platform Process & Window Management:**
  * Windows: Win32 Job Objects (`CreateJobObjectW`) + `EnumWindows`/`SetWindowPos` multi-monitor grid tiling.
  * Linux: Process groups + `--class` / `app_id` (`camou-prof-<id>`) tiling via Hyprland (`hyprctl`), KDE Plasma (`kdotool`/KWin), Sway (`swaymsg`), and X11 (`wmctrl`/`xdotool`), with explicit unsupported-compositor warning for GNOME Wayland.
* **Opt-In Action Synchronizer (`src/synchronizer.rs`):**
  * Zero debug ports opened on standard profile launch.
  * Opt-in Master → Slave input/navigation sync using CDP without `Runtime.enable` (Chromium) and W3C WebDriver BiDi (Camoucat), with configurable human jitter (`50–300ms`, `±2–4px`).
* **Safe Backup/Restore & Core Auto-Updater:**
  * SQLite `VACUUM INTO` hot backups, engine-specific cache exclusion, optional AES-256-GCM + Argon2id encryption (`.cfbak`), and Cross-OS `cookies/<profile_id>.json` + `manifest.json` portability bundle (Linux ↔ Windows).
  * Core auto-updater with GitHub `ETag` caching, optional `GITHUB_TOKEN`, resumable streaming downloads, SHA-256 verification, and atomic rename with rollback.
* **MCP Server & Self-Diagnostics:**
  * Dual-transport MCP JSON-RPC 2.0 server (`--mcp` Stdio + `/mcp` Streamable HTTP) with `127.0.0.1` binding, `Host`/`Origin` validation, Bearer token auth (`data/auth.token`), `confirm: true` guard on destructive tools, and `GET /api/diagnostics` / `get_diagnostics` with secret redaction.
* **AI-Maintainable Documentation & CI:**
  * `AGENTS.md`, `ARCHITECTURE.md`, `.agent/rules/rust-conventions.md`, `docs/PROTOCOL_NOTES.md`, `docs/TROUBLESHOOTING.md`, ADRs `0001–0004`, `run.sh`, and cross-platform GitHub Actions workflow (`.github/workflows/release.yml`).

### Hardened & Fixed (QA Rounds)
* **Wayland GUI & Launch Resilience:**
  * Disabled `eframe` `vsync` on Linux Wayland (`src/gui/mod.rs`) to eliminate Mesa `eglSwapBuffers` `(Not Responding)` freezes on KDE Plasma.
  * Anchored `AppPaths::detect()` to `current_exe()` (`src/config.rs`) and added `Path=`/`TryExec=` to `assets/camoufox-manager.desktop.template` so KDE menu launches never create stray `~/data/`.
  * Added automatic Local API port fallback (`8765 -> 8766..8785 -> :0`) with amber startup toast in default GUI mode while keeping `--headless` and explicit `--port` strict.
* **Native GUI & Web UI Polish:**
  * Added pure-Rust Noto Sans TTF `cmap` glyph test (`all_gui_source_non_ascii_glyphs_are_supported_by_noto_sans`) and replaced all unsupported dingbats (`✕`/`→`/`↔`/`▼`/`▶`/`★`); fixed compact bottom-right LTR toasts and topbar stat chips.
  * Consolidated Native GUI tables to 6 compact Profiles columns and 7 Proxies columns (zero clipping down to `1000×620` / KDE `1.25×`), bounded modal `ScrollArea` heights, added Core/Proxy delete confirmations + active-core delete protection + in-flight double-click guards, and closed view modals on tab switch.
  * Fixed Web UI `1280×720` zero-overflow layout, Bulk Launch error reporting (`res.errors`), Global Settings `0` jitter persistence, Backup `Xóa` button, Restore modal reset/password validation, and `POST /api/profiles/{id}/randomize-fp` `{ os_target }` support.
* **Backend Security, Launch Concurrency, Core, Proxy, Backup & Sync:**
  * Added atomic `AppState::launching_profiles` RAII `LaunchGuard` (`409 Conflict` on concurrent double-launch, zero orphan processes) and `start_url`/`extra_args` CLI flag-injection guards across `service` and both engines (protecting ADR-0002).
  * Enforced strict 32-bit `i32` bounds on `CAMOU_PREFS_*` integers (`CamoucatEngine::validate_camou_prefs` -> `fingerprint::validate_camou_prefs`), strict bracketed IPv6 + explicit `:port` + bulk deduplication in `proxy_checker.rs` and `add_proxies`.
  * Fixed Windows GitHub release matcher excluding `darwin`/`macos` tokens and `extract_tar_safe` preserving validated internal relative symlinks on Unix.
  * Fixed Camoucat BiDi sync restart via W3C `session.end` + awaited worker teardown + `connected_slaves.is_empty()` failure guard + `started_at`-keyed `action_registry`, and added Chromium Master Back/Forward (`Page.getNavigationHistory`).
  * Preserved and re-discovered local host `core_versions` on `RestoreMode::Full` while pruning missing foreign cores (full offline test suite: **89/89 passing** on Linux, **90/90 passing** on Windows).
* **Windows QA & Build/Runtime Hardening (`fix/windows-qa`):**
  * Fixed GNU `windres` resource compilation in `build.rs` when building inside Windows paths containing spaces (`write_resource_file` + manifest-relative `windres --use-temp-file -I.`), keeping MSVC CI untouched.
  * Stripped Windows `\\?\` verbatim prefixes (`normalize_windows_verbatim_path` in `src/config.rs`) after `fs::canonicalize()` for `< 248`-char paths so `--user-data-dir`, `-profile`, `GET /api/diagnostics`, and MCP JSON configs emit clean `C:\...` paths; added Windows `platformdirs` Camoucat cache fallback.
  * Added graceful `WM_CLOSE` top-level window shutdown pass (up to `1500ms`) before `TerminateJobObject` escalation in `src/process.rs`, case-insensitive `CAMOU_CONFIG_*`/`CAMOU_PREFS_*` env scrubbing, and Windows Job Object + exit watcher unit tests.
  * Hardened `src/window_tiler/windows.rs` to filter out `WS_EX_TOOLWINDOW` and zero-area helper windows, rank main browser windows by title + area (`select_best_hwnd`), and only call `ShowWindow(SW_RESTORE)` when minimized or maximized (`IsIconic` / `IsZoomed`).
  * Fixed `src/core_manager.rs` sibling `.old` backup naming (`sibling_old_dir`) so dotted versions (e.g., `136.0.7103.48`) do not truncate to `136.0.7103.old`, and cleaned up temporary SQLite `-wal`/`-shm` sidecars on Windows during backup restore (`Database::list_all_settings` + `remove_sqlite_temp_files`).
  * Pinned `ThemePreference::Dark` and populated both `Theme::Dark` and `Theme::Light` styles in `src/gui/theme.rs` so Windows Light Mode no longer overrides `TextEdit`, `ComboBox`, or `Checkbox` widgets to white-on-dark light visuals (verified with `apply_dark_slate_theme_pins_dark_visuals_for_both_os_themes`; **91/91** tests passing on Windows).

### Database Migrations
* `migrations/0001_init.sql` (`PRAGMA user_version = 1`): Initial schema (`profiles`, `proxies`, `core_versions`, `settings`, `backup_history`) using portable relative paths.

### Core Compatibility
* Tested against **Camoucat `159.0-beta.48`** (Firefox-based) and **`adryfish/fingerprint-chromium`** latest Linux/Windows releases.
