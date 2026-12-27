# AGENTS.md — AI Maintainer Guide (`camoufox-manager`)

Single-binary, dual-engine antidetect profile manager in pure Rust (**Camoucat/Firefox** + **`adryfish/fingerprint-chromium`**) for Linux and Windows, with a **Native Desktop GUI (`eframe 0.31` / `egui 0.31`)**, embedded dark-mode Web UI, Local Proxy Relay, Window Tiler, Action Synchronizer, and MCP Server.

> **Read next:** [ARCHITECTURE.md](ARCHITECTURE.md) · [.agent/rules/rust-conventions.md](.agent/rules/rust-conventions.md) · [docs/PROTOCOL_NOTES.md](docs/PROTOCOL_NOTES.md) · [docs/TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md)

## 1. Repository Map

```text
camoufox-manager/
├── Cargo.toml                        # Pure-Rust deps (eframe 0.31, rustls, rusqlite bundled, windows-sys)
├── build.rs                          # Windows .exe icon/metadata embedding (winresource + assets/icon.ico)
├── assets/                           # icon-{64,256,512}.png, icon.ico, NotoSans-{Regular,Bold}.ttf, .desktop template
├── scripts/install-desktop.sh        # Installs Linux/KDE hicolor icons + ~/.local/share/applications desktop entry (Path=/TryExec=)
├── migrations/0001_init.sql          # Versioned SQLite migrations (PRAGMA user_version)
├── src/
│   ├── main.rs                       # CLI (default Native GUI w/ port fallback | --headless | --mcp), tracing, Axum
│   ├── lib.rs                        # Module exports, service orchestration (LaunchGuard, guards) & core traits
│   ├── gui/                          # Native Desktop GUI (mod, theme, profiles, proxies, sync_tiler, cores, backup, mcp_diag)
│   ├── error.rs                      # AppError (thiserror) -> Axum IntoResponse, AppResult<T>
│   ├── models.rs                     # Serde DTOs/enums shared across DB, REST API, GUI, and MCP
│   ├── config.rs                     # Exe-anchored AppPaths, data/auth.token (0600), AppState (launching_profiles)
│   ├── db.rs                         # SQLite WAL + migration runner + CRUD + VACUUM INTO
│   ├── api.rs                        # REST API, Bearer auth, Host/Origin guard, /icon.png, GET /api/diagnostics
│   ├── mcp.rs                        # MCP JSON-RPC 2.0 (Stdio --mcp & Streamable HTTP /mcp)
│   ├── proxy_relay.rs                # Per-profile 127.0.0.1:0 proxy relay (HTTP CONNECT + SOCKS5 auth, hot-swap)
│   ├── proxy_checker.rs              # Strict proxy/IPv6 parser + async Tokio checker + maxminddb GeoIP
│   ├── fingerprint.rs                # Pure-Rust FP generator, CAMOU_CONFIG/PREFS chunking (i32), Smart UA Sync
│   ├── core_manager.rs               # ETag + streaming Range download, tokenized OS match, SHA-256, safe tar symlinks, swap
│   ├── process.rs                    # Win32 Job Objects (Windows) / process groups (Linux)
│   ├── engine/{mod,camoucat,chromium}.rs   # Dual-engine BrowserEngine impls + defense-in-depth start_url/extra_args guards
│   ├── window_tiler/{mod,linux,windows}.rs # OS WindowTiler impls + grid layout
│   ├── synchronizer.rs               # Opt-in Master->Slave sync (CDP no Runtime.enable / BiDi w/ session.end + jitter)
│   └── backup.rs                     # VACUUM INTO + cache filter + AES-256-GCM (.cfbak) + cross-OS cookies + host core preserve
├── web/{index.html,style.css,app.js} # Vanilla HTML/CSS/JS embedded via rust-embed (NO npm build!)
├── docs/                             # PROTOCOL_NOTES.md, TROUBLESHOOTING.md, adr/0001..0004
├── .agent/rules/rust-conventions.md  # Mandatory Rust + egui/eframe coding standards
└── .github/workflows/release.yml     # Linux (with GUI apt deps) + Windows CI & release builds
```

Runtime data lives strictly under `data/` (gitignored, portable): `manager.db`, `auth.token`, `profiles/`, `cores/`, `backups/`, `logs/app.jsonl`, `geoip/`.

## 2. Mandatory Quality Gate (Run Before Every Commit / Handoff)

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings -D clippy::print_stdout
cargo test
```

* Zero warnings allowed. Current baseline: **110/110 tests passing** on Linux (`109` lib + `1` bin), including `gui::theme::tests::all_gui_source_non_ascii_glyphs_are_supported_by_noto_sans` (scans all `src/gui/*.rs` against embedded Noto Sans TTF `cmap`s).
* Every new module or bugfix MUST add offline unit tests.

## 3. Non-Negotiable Architectural Invariants

Do **NOT** violate or "simplify away" these design choices (see `docs/adr/0001..0004`):

1. **NO `println!` / `print!` anywhere in `src/`:** `--mcp` owns `stdout`. Log only via `tracing` to `stderr` + `data/logs/app.jsonl` (`build.rs` is the sole `#![allow(clippy::print_stdout)]` exception).
2. **Opt-in debug ports, flag-injection & fingerprint integrity (`adr/0002`):** Normal launch MUST NOT open debug ports. Validate `start_url` (`http://`/`https://`/`about:blank`, no leading `-`) and `extra_args` (block profile/proxy overrides and `--remote-debugging*` when `enable_debug == false`) in both `service` and `engine`. Enforce `service::validate_profile_fingerprint` on `create_profile`/`update_profile` (strict engine payload, `os_target`, `chromium.platform`, and `extra_args` coherence).
3. **NEVER call `Runtime.enable` on Chromium sync slaves (`adr/0002`):** Use only `Input.dispatch*` / `Page.navigate` + jitter (`50–300ms`, `±2–4px`). Camoucat uses W3C **WebDriver BiDi** and MUST send `session.end` + await worker teardown on stop, reject `connected_slaves.is_empty()` on start, and match `started_at` on `action_registry` cleanup.
4. **Relative paths in SQLite & exe-anchored `AppPaths::detect()`:** Store only `data/`-relative paths in DB. Anchor `AppPaths::detect()` via `CAMOUFOX_DATA_DIR` > `current_exe()` (`target/{release,debug}` -> repo; standalone -> `exe_dir`) > `current_dir()` so KDE `.desktop` launches never create stray `~/data/`.
5. **Local Proxy Relay (`adr/0001`) & atomic `LaunchGuard`:** Route all proxied profiles through per-profile `127.0.0.1:0` relays (zero credentials in CLI/prefs/logs). Guard launches with `AppState::launching_profiles` RAII `LaunchGuard` so concurrent double-launches return `409 Conflict` with zero orphan processes.
6. **Atomic Backups & `RestoreMode::Full` host-core preservation (`adr/0003`):** Snapshot SQLite via `VACUUM INTO`, strip engine caches, encrypt with AES-256-GCM + Argon2id (`.cfbak`), bundle `cookies/<profile_id>.json`, execute `RestoreMode::Full` DB replacement atomically via `Database::apply_full_restore_tx` (rolls back cleanly on FK/constraint errors), and preserve/re-discover local host `core_versions` while pruning missing foreign cores.
7. **Windows env-block, `CAMOU_PREFS_*` `i32` & Linux Wayland tiling:** Chunk `CAMOU_CONFIG_1..N` / `CAMOU_PREFS_1..N` at `<= 2048` bytes (UTF-8 char boundaries), compact JSON, direct spawn (no `cmd.exe`), and validate `CAMOU_PREFS_*` strictly as `String`, `bool`, or `i32` (`> i32::MAX` triggers `eForceQuit`). On Linux, Camoucat MUST set `--class`, `--name`, and `MOZ_APP_REMOTINGNAME=<window_class>` so Wayland (`xdg_toplevel.app_id`) matches, and KWin DBus tiling MUST project grids inside `workspace.clientArea(KWin.MaximizeArea, ...)`.
8. **Native GUI Wayland VSync, port fallback & Noto Sans glyphs (`adr/0004`):** Disable `vsync` on Linux Wayland (`src/gui/mod.rs`) to prevent KDE/Mesa `eglSwapBuffers` `(Not Responding)` freeze; never block `update()`; keep automatic GUI port fallback (`8765 -> 8766..8785 -> :0` when `--port` omitted, strict in `--headless`); keep `all_gui_source_non_ascii_glyphs_are_supported_by_noto_sans` green; keep `web/` zero-NPM (`rust-embed`).
9. **Local security & secret redaction:** Bind `127.0.0.1`, enforce `Host`/`Origin` + `Bearer` (`data/auth.token`), require `confirm: true` on destructive MCP calls, and redact proxy secrets + tokens in all logs/diagnostics.

## 4. Database Migration Rules

* Migrations live in `migrations/NNNN_description.sql` (`PRAGMA user_version` in `src/db.rs`). **NEVER edit a shipped migration.** Keep paths relative, `PRAGMA foreign_keys = ON`, pass `:memory:` migration tests, and log changes in `CHANGELOG.md`.

## 5. Fast Bug Diagnosis Workflow (Self-Diagnostics)

1. **REST API:** `curl -sS -H "Authorization: Bearer $(cat data/auth.token)" http://127.0.0.1:8765/api/diagnostics | jq .`
2. **MCP:** Call `get_diagnostics` (OS/DE, cores, active profiles/relays, last 100 redacted error logs).
3. **Logs & Playbook:** Inspect `data/logs/app.jsonl` and [docs/TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md).

## 6. Safe Modification Scope by Task

| Task | Touch ONLY |
| :--- | :--- |
| Add/fix browser engine flags or env vars | `src/engine/<engine>.rs` + `src/fingerprint.rs` + `docs/PROTOCOL_NOTES.md` |
| Fix window grid layout on an OS/DE | `src/window_tiler/<os>.rs` |
| Fix proxy parsing, auth, leak, or hot-swap | `src/proxy_relay.rs` + `src/proxy_checker.rs` |
| Update Native Desktop GUI views/theme | `src/gui/<view>.rs` + `src/gui/theme.rs` + `src/gui/mod.rs` |
| Add REST endpoint or MCP tool | `src/models.rs` + `src/api.rs` + `src/mcp.rs` + `src/gui/` + `web/app.js` + `CHANGELOG.md` |
| Update core download/matching/swap/UA sync | `src/core_manager.rs` + `src/fingerprint.rs` |
| Schema change | New `migrations/NNNN_*.sql` + `src/db.rs` + `src/models.rs` + `CHANGELOG.md` |
