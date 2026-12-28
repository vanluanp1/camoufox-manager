# Technical Architecture (`camoufox-manager`)

`camoufox-manager` is a single-binary, zero-runtime-dependency (no Python, no Node.js) antidetect browser profile manager written in Rust. By default it launches a **Native Rust Desktop GUI (`eframe 0.31` / `egui 0.31`)** on the main OS thread while running its embedded Axum Local API + Web Dashboard + HTTP MCP server in the background, orchestrating **Camoucat** (Firefox-based Camoufox) and **`adryfish/fingerprint-chromium`** across **Linux** (CachyOS/Arch/Ubuntu) and **Windows (10/11)**.

---

## 1. High-Level System Architecture

```mermaid
flowchart TB
    subgraph Clients["Control Plane Clients"]
        NativeGUI["Native Desktop GUI (Default)<br/>eframe 0.31 / egui 0.31 (src/gui/)<br/>Noto Sans VI Fonts + Cyber-Fox Icon"]
        WebUI["Embedded Dark-Mode Web UI<br/>(web/* via rust-embed + /icon.png)"]
        MCPStdio["AI Agent (MCP Stdio)<br/>camoufox-manager --mcp"]
        MCPHttp["AI Agent (Streamable HTTP)<br/>POST /mcp + Bearer Token"]
    end

    subgraph Core["camoufox-manager Single Rust Binary (127.0.0.1)"]
        Service["Shared Service Orchestration<br/>(src/lib.rs :: service)"]
        API["Axum REST API & Auth Guard<br/>(src/api.rs: Bearer + Host/Origin)"]
        MCP["MCP JSON-RPC 2.0 Server<br/>(src/mcp.rs)"]
        State["AppState & Diagnostics Ring Buffer<br/>(src/config.rs)"]
        DB["SQLite WAL + Versioned Migrations<br/>(src/db.rs -> data/manager.db)"]
        FP["Pure-Rust Fingerprint + Smart UA Sync<br/>(src/fingerprint.rs)"]
        GeoIP["Async Proxy Checker + GeoIP<br/>(src/proxy_checker.rs + maxminddb)"]
        Cores["Core Auto-Updater<br/>(src/core_manager.rs: ETag, SHA-256, Atomic Swap)"]
        Backup["Backup & Restore Engine<br/>(src/backup.rs: VACUUM INTO, AES-256-GCM)"]
        Relay["Local Proxy Relay Pool<br/>(src/proxy_relay.rs: 127.0.0.1:0/profile)"]
        Engines["BrowserEngine Trait<br/>(src/lib.rs -> src/engine/{camoucat,chromium}.rs)"]
        Proc["Process Tracker<br/>(src/process.rs: Win32 Job Object / Unix PGID)"]
        Tiler["WindowTiler Trait<br/>(src/lib.rs -> src/window_tiler/{linux,windows}.rs)"]
        Sync["Action Synchronizer<br/>(src/synchronizer.rs: Opt-in CDP / BiDi + Jitter)"]
    end

    subgraph Runtime["Isolated Browser Processes & External Network"]
        Camou["Camoucat (Firefox)<br/>CAMOU_CONFIG_* / CAMOU_PREFS_*"]
        Chrome["fingerprint-chromium<br/>--fingerprint / --host-resolver-rules"]
        Upstream["Upstream Proxies<br/>(HTTP/HTTPS / SOCKS5 + Auth)"]
    end

    NativeGUI -->|"Tokio rt.spawn + mpsc GuiEvent"| Service
    WebUI -->|"HTTP + Bearer"| API
    MCPHttp -->|"HTTP + Bearer"| API
    API --> Service
    API --> MCP
    MCPStdio -->|"stdin/stdout JSON-RPC"| MCP
    MCP --> Service
    Service --> State
    State --> DB
    State --> FP
    State --> GeoIP
    State --> Cores
    State --> Backup
    State --> Relay
    State --> Engines
    State --> Tiler
    State --> Sync
    Engines --> Proc
    Proc --> Camou
    Proc --> Chrome
    Camou -->|"No-auth loopback"| Relay
    Chrome -->|"No-auth loopback"| Relay
    Relay -->|"HTTP CONNECT / SOCKS5 RFC 1929"| Upstream
    Sync -.->|"Opt-in 127.0.0.1:0<br/>BiDi / CDP (no Runtime.enable)"| Camou
    Sync -.->|"Opt-in 127.0.0.1:0<br/>CDP (no Runtime.enable)"| Chrome
```

---

## 2. Entrypoint Modes, Native Desktop GUI & OS Packaging

`src/main.rs` supports three execution modes from the same single binary:

| CLI Invocation | Behavior |
| :--- | :--- |
| `camoufox-manager` *(default)* | Launches the **Native Rust Desktop GUI** (`eframe 0.31` / `egui 0.31`, `glow` renderer over Wayland/X11/Win32, `vsync: false` on Linux Wayland — see [ADR-0004](docs/adr/0004-native-gui-and-wayland-vsync.md)) on the **main OS thread**, while running the Axum Local API + Embedded Web UI + HTTP `/mcp` server on a background Tokio multi-threaded runtime (`127.0.0.1:<port>`). If `--port` is omitted and `8765` is busy, `bind_local_listener` automatically falls back to `8766..=8785` then `:0` and displays a non-blocking amber toast so the GUI always opens. Closing the window triggers graceful server shutdown and `service::shutdown_all`. |
| `camoufox-manager --headless` *(or `--server-only`)* | Runs ONLY the Axum HTTP server (`http://127.0.0.1:8765`, REST API, Web UI, and `/mcp`) with strict `AddrInUse` bind behavior and no desktop window until `Ctrl+C`/`SIGTERM`. |
| `camoufox-manager --mcp` | Runs pure **MCP Stdio** JSON-RPC 2.0 mode on `stdin`/`stdout` (zero `stdout` log pollution, no desktop window, no HTTP listener). |

### Native GUI Architecture (`src/gui/`)
* **Modules:** `mod.rs` (app shell, sidebar, event loop, icon/font loader, Wayland `vsync: false`), `theme.rs` (Dark Slate palette, widgets, bottom-right compact LTR toasts), `profiles.rs` (6-column table + modals), `proxies.rs` (7-column table + bulk importer), `sync_tiler.rs`, `cores.rs`, `backup.rs`, `mcp_diag.rs`.
* **Responsive Viewport & Layout Safety:** Window defaults to `1340×720` (`min 1000×620`) so it fits inside `1920×1080 @ 1.25×` HiDPI work areas (e.g., KDE Plasma `1528×754`). Compact **6-column Profiles** (Checkbox | Profile/Group/Tags/Notes | Engine/OS + Core | Proxy | Status | 5 Actions) and **7-column Proxies** tables keep all action buttons visible without clipping down to `1000px`; modals bound `ScrollArea::vertical().max_height((height - 120.0).max(260.0))` and close on sidebar tab switch.
* **Non-Blocking Async Bridge:** `eframe::App::update()` never executes blocking I/O or awaits directly. User actions spawn tasks on the shared `tokio::runtime::Handle` calling `crate::service::*`, returning typed `GuiEvent` messages over an `mpsc` channel and calling `ctx.request_repaint()`.
* **Embedded Assets (`include_bytes!`):**
  * Window icon (`assets/icon-256.png`) decoded via `image` into `egui::IconData` (`with_app_id("camoufox-manager")`), sidebar brand texture (`assets/icon-64.png`), and Web UI favicon/logo served at `GET /icon.png`.
  * Bundled **`assets/fonts/NotoSans-Regular.ttf`** and **`assets/fonts/NotoSans-Bold.ttf`** loaded into `egui::FontDefinitions` for crisp Vietnamese diacritics on both Linux and Windows, automatically verified against all `src/gui/*.rs` strings by `gui::theme::tests::all_gui_source_non_ascii_glyphs_are_supported_by_noto_sans`.
* **Native OS Packaging:**
  * **Windows:** `build.rs` embeds `assets/icon.ico` (multi-res 16–256px) and PE version metadata (`ProductName = "Camoufox Manager"`) into `camoufox-manager.exe` via `winresource`.
  * **Linux / CachyOS KDE:** `scripts/install-desktop.sh` installs `assets/icon-{64,256,512}.png` into `~/.local/share/icons/hicolor/` and renders `assets/camoufox-manager.desktop.template` (with `Exec=`, `TryExec=`, `Path=`, and `StartupWMClass=camoufox-manager`) to `~/.local/share/applications/camoufox-manager.desktop`.

---

## 3. Core Trait & Module Boundaries

Strict trait boundaries isolate OS-specific and engine-specific logic so future maintainers can upgrade one browser engine or OS backend without destabilizing core orchestration:

| Trait / Component | Location | Implementations | Responsibility |
| :--- | :--- | :--- | :--- |
| `BrowserEngine` | `src/lib.rs` (trait), `src/engine/` (impls) | `CamoucatEngine` (`camoucat.rs`), `ChromiumEngine` (`chromium.rs`) | Resolve binary path from active/pinned core, construct safe CLI args & env vars, apply relay endpoint, attach optional debug port, return launch spec. |
| `WindowTiler` | `src/lib.rs` (trait), `src/window_tiler/` (impls) | `LinuxWindowTiler` (`linux.rs`), `WindowsWindowTiler` (`windows.rs`) | Detect monitors & desktop environment, compute grid rects `(x, y, w, h)` with gaps, locate target browser windows via Job Object PID tree (`HWND`, ranking main windows & filtering tool windows) or `--class`/`--name`/`MOZ_APP_REMOTINGNAME` (`camou-prof-<id>`), and project KDE KWin 6 grids inside live `workspace.clientArea(KWin.MaximizeArea, ...)`. |
| `SyncTransport` | `src/lib.rs`, `src/synchronizer.rs` | `CdpSyncTransport` (Chromium), `BiDiSyncTransport` (Camoucat) | Connect over loopback WebSocket (`tokio-tungstenite`), serialize session lifecycle, observe Master input/navigation (incl. Chromium Master Back/Forward), dispatch jittered events without `Runtime.enable`, cancel queued backlog on stop, send BiDi `session.end`, and auto-prune stopped slaves via `on_profile_stopped`. |
| `ProxyRelay` | `src/proxy_relay.rs` | `LocalProxyRelay` (Tokio TCP listener pool) | Spawn one `127.0.0.1:0` relay per active profile (`MAX_ACTIVE_CONNECTIONS = 256`), authenticate upstream over HTTP `CONNECT`, **HTTPS TLS (`tokio-rustls` + `webpki-roots`)**, or SOCKS5 (`RFC 1929`), cancel pre-tunnel handshakes immediately on stop (`tokio::select!`), enforce anti-slowloris `timeout_at` deadlines, and hot-swap upstreams live via `RwLock`. |

Supporting modules:
* `src/error.rs`: Unified `AppError` (`thiserror`) implementing Axum `IntoResponse` and mapping to structured JSON error payloads (`{ "error", "code" }`).
* `src/models.rs`: Single source of truth for Serde DTOs shared by `db.rs`, `api.rs`, `mcp.rs`, and `web/app.js`.
* `src/config.rs`: Portable `AppPaths` with strict executable-anchored `AppPaths::detect()` precedence:
  1. Explicit `--data-dir` CLI flag or `CAMOUFOX_DATA_DIR` env var.
  2. `std::env::current_exe()` (`resolve_root_from_exe`): binaries inside `<repo>/target/{release,debug}/` or `<repo>/target/<triple>/{release,debug}/` anchor `root_dir` to `<repo>`; standalone portable binaries anchor `root_dir` to `exe_dir` (preventing stray `~/data/` creation from OS menu shortcuts).
  3. Fallback to `current_dir()` only when `current_exe()` fails or resides in system bin paths (`/usr/bin`, `/bin`, `/usr/local/bin`, `/sbin`, `/usr/sbin`).
  Also holds `auth.token` bootstrap (`0600` on Unix) and `AppState` (DB handle, `running_profiles`, `launching_profiles` atomic RAII set, relay pool, download tasks, sync session, redacted log ring buffer).
* `src/process.rs`: Platform-abstracted child process supervision — **Win32 Job Objects** (`CreateJobObjectW` + graceful `WM_CLOSE` pass before `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) on Windows and Unix process groups (`-pgid`) on Linux, paired with a race-safe `spawn_exit_watcher` (`watched_relay_port` guard + `None => true` cleanup after diagnostics pruning) and `service::stop_profile` → `synchronizer::on_profile_stopped` pruning.

---

## 4. Profile Launch Lifecycle (Dual-Engine)

```mermaid
sequenceDiagram
    participant User as Web UI / MCP
    participant API as api.rs / mcp.rs
    participant DB as db.rs
    participant Relay as proxy_relay.rs
    participant FP as fingerprint.rs
    participant Eng as BrowserEngine
    participant Proc as process.rs

    User->>API: POST /api/profiles/:id/launch { enable_debug }
    API->>DB: Load Profile, Proxy (optional), CoreVersion
    API->>API: Resolve relative data_dir/profiles/<id> & core binary
    alt Profile has Proxy configured
        API->>Relay: start_relay(profile_id, upstream_proxy)
        Relay-->>API: Bound loopback 127.0.0.1:<ephemeral_port>
    end
    API->>FP: Build engine launch payload (FP JSON + locale/tz + proxy)
    API->>Eng: build_command(profile, core_path, relay_addr, enable_debug)
    Eng->>Proc: spawn_tracked(profile_id, cmd) [direct exec, no shell]
    Proc-->>API: RunningHandle (PID / Win32 Job Object / debug_port?)
    API-->>User: 200 OK { profile_id, engine, pid, core_version, relay_port, debug_port, ws_endpoint, window_class, started_at }
```

### Concurrency, Input Validation, Launch-Time UA Sync & OS-Coherence Guards
* **Atomic `LaunchGuard` (`AppState::launching_profiles`):** `service::launch_profile` acquires an RAII `LaunchGuard` on `profile_id` before checking `running_profiles`, starting a proxy relay, or spawning a browser. Concurrent double-launches deterministically return `409 Conflict` with zero orphan processes or leaked relays; the guard releases automatically on return, error, or cancellation.
* **Launch-Time `smart_ua_sync` ([ADR-0005](docs/adr/0005-fingerprint-coherence-and-leak-prevention.md)):** Immediately after `core_manager::resolve_core_for_profile`, `service::launch_profile` executes `fingerprint::smart_ua_sync(&mut profile.fingerprint, profile.engine, &core_version)` (persisting `updated_at` if changed) so every launch aligns `User-Agent`, `Sec-CH-UA`, and full 4-part Chromium `--fingerprint-brand-version` to the resolved core binary while preserving hardware identity.
* **Defense-in-Depth CLI Sanitization & Fingerprint Bounds:** Both `service` and `engine` validate `start_url` (`http://`/`https://`/`about:blank`, no leading `-` or control chars) and `extra_args` (blocking profile/proxy/WebRTC isolation flags including `--webrtc-ip-handling-policy` & `--disable-non-proxied-udp` unconditionally, and blocking `--remote-debugging*` / `-marionette` / `--devtools` / `--inspect*` when `enable_debug == false`). `service::validate_profile_fingerprint` rejects mismatched engine/OS payloads and out-of-range `GeoLocation`, screen, `DPR`, `CPU`, and `color_depth` values on create/update.
* **Profile OS ↔ Fingerprint Coherence & Read-Only Preview:** `PUT /api/profiles/{id}` changing `os_target` without an explicit fingerprint regenerates a matching OS fingerprint (preserving attached proxy GeoIP & `exit_ip` → `webrtc:ipv4`/`ipv6`); `POST /api/profiles/{id}/randomize-fp` accepts optional `{ "os_target" }`; `POST /api/fingerprint/preview` previews fingerprints without mutating SQLite.

### Engine-Specific Launch Paths

1. **Camoucat (Firefox / Camoufox) — `src/engine/camoucat.rs`:**
   * Resolves `camoucat` (Linux) or `camoucat.exe` (Windows) from `data/cores/camoucat/<version>/` (or auto-discovered local cache fallback).
   * Under Linux (`#[cfg(target_os = "linux")]`), generates `<user_data_dir>/camoucat-fonts.conf` from `<core_dir>/fontconfig/{windows,macos,linux}/fonts.conf` + `fonts/groups.json` and exports `FONTCONFIG_FILE` (isolating spoofed OS fonts with zero host Linux font leaks), and sets `--class`, `--name`, and `MOZ_APP_REMOTINGNAME=camou-prof-<id>` for Wayland/X11 window matching.
   * Passes `-profile <abs_profile_dir>`, `-no-remote`, and `-width`/`-height` clamped inside spoofed avail dimensions (GTK CSD margin) so `window.outer* <= screen.*`.
   * Injects spoofed fingerprint attributes (`navigator.appVersion`, `locale:*`, `screen.availTop`/`availLeft`, `input:windowsKeyboard`, `webrtc:ipv4`/`ipv6`) via compact JSON chunked into `CAMOU_CONFIG_1..N` (`<= 2048` bytes) and startup Firefox prefs (strict `String`/`bool`/`i32` validated: `intl.locale.requested`, `intl.accept_languages`, loopback proxy host/port, and hot-swap-safe WebRTC `proxy_only_if_behind_proxy` whenever `relay_port > 0`) into `CAMOU_PREFS_1..N` (`<= 2048` bytes).
   * **Opt-in Debug:** Only passes `--remote-debugging-port <port>` (bound loopback BiDi endpoint) when `enable_debug == true`.

2. **`adryfish/fingerprint-chromium` — `src/engine/chromium.rs`:**
   * Resolves `chrome` / `chromium` (Linux) or `chrome.exe` (Windows) from `data/cores/chromium/<version>/`.
   * Passes `--user-data-dir=<abs_profile_dir>`, `--fingerprint=<seed>`, `--fingerprint-platform=<os>`, `--fingerprint-platform-version=<ver>`, `--fingerprint-brand=<brand>`, `--fingerprint-brand-version=<ver>`, `--fingerprint-memory=<gb>`, `--timezone=<tz>`, `--lang=<bcp47>`, plain BCP-47 `--accept-lang=<tags>` (sanitized with zero `;q=...` weights), clamped `--window-size=<w>,<h>`, and `--class=camou-prof-<id>` (Linux). Under Linux, exports `LANG` and `LC_ALL` (`bcp47_to_posix_utf8`) so ICU/`Intl` matches `--lang`.
   * When proxied/relayed: passes `--proxy-server=http://127.0.0.1:<relay_port>` (or `socks5://...`), `--host-resolver-rules="MAP * ~NOTFOUND , EXCLUDE 127.0.0.1"`, and **both** `--webrtc-ip-handling-policy=disable_non_proxied_udp` (Chromium 150+) & `--force-webrtc-ip-handling-policy=disable_non_proxied_udp` (Chromium 132–149).
   * **Opt-in Debug:** Only passes `--remote-debugging-port=<ephemeral_port>` when `enable_debug == true`.

---

## 5. Local Proxy Relay Data Flow

See [ADR-0001](docs/adr/0001-local-proxy-relay.md).

```mermaid
flowchart LR
    Browser["Browser Profile<br/>(Camoucat / Chromium)"]
    Relay["LocalProxyRelay<br/>127.0.0.1:&lt;port&gt; (Cap: 256)<br/>(No Auth Required)"]
    Upstream["Upstream Proxy<br/>(HTTP / HTTPS TLS / SOCKS5 + Auth)"]
    Target["Destination Site"]

    Browser -->|"HTTP CONNECT / SOCKS5<br/>(no credentials in argv/prefs)"| Relay
    Relay -->|"Proxy-Authorization / tokio-rustls TLS<br/>or RFC 1929 User/Pass Auth"| Upstream
    Upstream -->|"Encrypted TLS Tunnel"| Target
```

* **Credential Isolation & HTTPS Proxy TLS:** Upstream credentials stay in memory inside `camoufox-manager` and never appear in process command lines (`ps aux` / Task Manager), `prefs.js`, or Chromium flags. `ProxyProtocol::Https` upstreams wrap the proxy hop in `tokio-rustls` + `webpki-roots` TLS so `Proxy-Authorization` headers and target hostnames are encrypted in transit.
* **Connection Caps, Fast Cancellation & Hot-Swap:** Enforces `MAX_ACTIVE_CONNECTIONS = 256`, anti-slowloris `timeout_at` header deadlines, and `tokio::select!` shutdown cancellation across pre-tunnel handshakes. Each relay holds an `Arc<RwLock<UpstreamProxy>>` for zero-restart upstream hot-swap.
* **Leak Prevention:** Local DNS resolution is blocked on Chromium via `--host-resolver-rules="MAP * ~NOTFOUND , EXCLUDE 127.0.0.1"` and forced through SOCKS/proxy on Camoucat (`network.proxy.socks_remote_dns = true`), paired with dual Chromium WebRTC flags and hot-swap-safe Camoucat WebRTC ICE prefs.

---

## 6. Cross-OS Backup & Restore Flow

See [ADR-0003](docs/adr/0003-cross-os-cookie-portability.md).

```mermaid
flowchart TD
    Req["POST /api/backups/create"] --> Check["1. Verify target profiles are STOPPED"]
    Check --> Snap["2. SQLite VACUUM INTO temp snapshot<br/>(WAL-safe atomic DB copy)"]
    Snap --> Cookie{"cross_os_cookies<br/>enabled?"}
    Cookie -->|Yes| Extract["3a. Export decrypted cookies/&lt;profile_id&gt;.json per profile<br/>(bridges Windows DPAPI <-> Linux Keyring)"]
    Cookie -->|No| Pack
    Extract --> Pack["4. Archive profiles + DB snapshot + manifest.json<br/>(exclude engine Cache dirs if exclude_cache=true)"]
    Pack --> Enc{"Password<br/>provided?"}
    Enc -->|Yes| AES["5a. Derive 256-bit key via Argon2id<br/>Encrypt payload with AES-256-GCM (.cfbak, CFBK01 header)"]
    Enc -->|No| Plain["5b. Write plain .zip archive to data/backups/"]
```

* **Restore (`Full` vs `Merge`) & Safety Caps:**
  1. Validates `confirm: true`, stops target profiles, decrypts `.cfbak` (if encrypted), and enforces decompression zip-bomb caps (`16 MiB` metadata, `100,000` entries, `4 GiB` total extracted bytes) plus Zip Slip and `validate_safe_profile_id` path containment.
  2. **`RestoreMode::Merge`:** Checks `validate_safe_profile_id`, remaps colliding profile UUIDs, and requires an exact 5-field `(protocol, host, port, username, password)` match before reusing an existing proxy ID.
  3. **`RestoreMode::Full`:** Writes a `pre-restore-*.db` safety snapshot, stages profile dirs under `.restore-stage-<uuid>` with rollback cleanup, and executes all DB deletes & inserts atomically inside a single SQLite transaction (`Database::apply_full_restore_tx(&plan)`) so any mid-restore FK/constraint failure leaves live data 100% untouched.
  4. **Host Core Preservation (`RestoreMode::Full`):** Checks `core_binary_exists_on_host` to preserve valid local host `core_versions` (and their active selection), prunes foreign/missing core rows from the archive, and re-runs `core_manager::discover_installed_cores` so local system/cache cores remain active after cross-machine full restores.
  5. If `manifest.source_os != current_os` and per-profile `cookies/<profile_id>.json` entries are present, schedules or executes cookie re-import on Chromium profiles so active sessions survive Linux ↔ Windows transfers.

---

## 7. Core Auto-Update, Atomic Swap & Smart UA Sync

Handling ~1.34 GB browser core archives reliably on both Linux and Windows requires a 5-stage transactional pipeline (`src/core_manager.rs`):

1. **Metadata Check (ETag & Tokenized OS Matching):** Queries GitHub Releases with cached `If-None-Match` (`ETag`) and optional `GITHUB_TOKEN` env var to avoid anonymous 60 req/hr rate limits. Matches platform archives via delimited tokens (`asset_tokens`, explicitly excluding `darwin`/`macos` on Windows and Linux so `"darwin"` can never falsely match `"win"`), with deterministic semver discovery sorting and same-engine concurrent install lock (`409 Conflict`).
2. **Resumable Streaming Download:** Streams directly to sibling `data/cores/<engine>/<version>.download` using HTTP `Range` headers (auto-recovering on HTTP `416` stale downloads) with a `60s` per-chunk read timeout and bounded finished task retention (`64` entries in `core_tasks`); reports progress via `GET /api/cores/tasks/:task_id`.
3. **Cryptographic Verification:** Computes incremental SHA-256 during/after download and compares against release checksum metadata (`version.json` / `.sha256`). Aborts and cleans `<version>.download` / `<version>.tmp/` on mismatch or extraction failure.
4. **Safe Extraction, Atomic Swap & Rollback:** Extracts into sibling `data/cores/<engine>/<version>.tmp/` (`extract_tar_safe` checks `ensure_no_symlink_ancestors` and preserves validated internal relative symlinks on Unix while rejecting absolute or root-escaping symlinks and Zip Slip paths), verifies executable exists, then atomically renames into `data/cores/<engine>/<version>/` (preserving dotted-version `.old` siblings safely). Existing active version remains intact for instant rollback (critical on Windows where running `.exe` files are locked).
5. **Smart UA Sync (`src/fingerprint.rs`):** Runs both on core activation (for `core_policy = "auto"` profiles) and on every launch (`service::launch_profile`), updating ONLY browser version tokens in `user_agent` and `Sec-CH-UA` / `--fingerprint-brand-version` while **strictly preserving** WebGL vendor/renderer, canvas noise seed, screen geometry, CPU/memory, fonts, and OS platform.

---

## 8. MCP Server & Local Security Model

`camoufox-manager` exposes identical MCP tools over two transports (`src/mcp.rs`), enforcing `MAX_MCP_BATCH_SIZE = 64` (returning JSON-RPC `-32600` on oversized batches) and strict JSON-RPC `-32700`/`-32600` parse & notification-`id` compliance:

| Aspect | Stdio Mode (`camoufox-manager --mcp`) | Streamable HTTP Mode (`POST /mcp`) |
| :--- | :--- | :--- |
| **Intended Client** | Local desktop AI agents spawning subprocesses (Antigravity, Claude Code, Codex) | Long-running GUI/CLI agents connecting to running dashboard |
| **Transport** | JSON-RPC 2.0 line-delimited on `stdin`/`stdout` | Axum HTTP endpoint bound strictly to `127.0.0.1` |
| **Authentication** | OS process ownership | `Authorization: Bearer <token>` (`data/auth.token`, `0600` on Unix) |
| **CSRF / DNS Rebinding Guard** | N/A | Rejects non-loopback `Host` and untrusted `Origin` headers |
| **Logging Safety** | `tracing` writes ONLY to `stderr` + `data/logs/app.jsonl`; `clippy::print_stdout = "deny"` guarantees clean `stdout` | Same structured JSON logs + secret redaction |
| **Destructive Guard** | `delete_profile` and `restore_backup` require explicit `confirm: true` | Same explicit `confirm: true` requirement |

### Self-Diagnostics (`GET /api/diagnostics` & MCP `get_diagnostics`)
Returns a single redacted JSON snapshot containing:
* Host OS, architecture, detected Linux Desktop Environment / display server (Wayland vs X11), and WindowTiler capability status.
* Installed & active versions of both `camoucat` and `chromium` cores.
* Active running profiles (PID, engine, relay port, debug mode flag) and proxy relay health.
* Last 100 warning/error entries from the in-memory `tracing` ring buffer / `data/logs/app.jsonl` with all proxy passwords (`user:pass@`) and `auth.token` values stripped.

---

## 9. SQLite Schema Overview (`migrations/0001_init.sql`)

Configured with `PRAGMA journal_mode = WAL`, `PRAGMA foreign_keys = ON`, and `PRAGMA busy_timeout = 5000`. Schema version is tracked via `PRAGMA user_version`.

```mermaid
erDiagram
    proxies ||--o{ profiles : "assigned to (proxy_id)"
    profiles {
        TEXT id PK "UUID v4"
        TEXT name
        TEXT engine "camoucat | chromium"
        TEXT os_target "windows | macos | linux"
        TEXT core_policy "auto | pin"
        TEXT pinned_core_version "nullable"
        TEXT fingerprint_json "Engine-specific FP payload"
        TEXT proxy_id FK "nullable -> proxies.id"
        TEXT group_name
        TEXT tags_json "JSON string array"
        TEXT notes
        TEXT user_data_rel_path "Relative: profiles/<id>"
        TEXT created_at
        TEXT updated_at
    }
    proxies {
        TEXT id PK "UUID v4"
        TEXT protocol "http | https | socks5"
        TEXT host
        INTEGER port
        TEXT username "nullable"
        TEXT password "nullable (redacted in logs)"
        TEXT status "unchecked | live | dead"
        TEXT exit_ip "nullable"
        TEXT country "nullable"
        TEXT timezone "nullable"
        INTEGER latency_ms "nullable"
        TEXT created_at
    }
    core_versions {
        INTEGER id PK
        TEXT engine "camoucat | chromium"
        TEXT version
        TEXT rel_path "Relative: cores/<engine>/<version>"
        TEXT sha256
        INTEGER is_active "0 | 1"
        TEXT installed_at
    }
    settings {
        TEXT key PK
        TEXT value
        TEXT updated_at
    }
    backup_history {
        TEXT id PK
        TEXT filename "Relative inside data/backups/"
        TEXT mode "full | selected"
        INTEGER size_bytes
        INTEGER encrypted "0 | 1"
        INTEGER cross_os_cookies "0 | 1"
        TEXT source_os "linux | windows"
        TEXT created_at
    }
```

**Portability rule:** Every path column (`user_data_rel_path`, `core_versions.rel_path`, `backup_history.filename`) MUST use forward slashes (`/`) relative to `data/` and be joined onto `AppPaths::data_dir` at runtime.
