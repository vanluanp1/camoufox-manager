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
├── docs/                             # PROTOCOL_NOTES.md, TROUBLESHOOTING.md, README.vi.md, adr/0001..0005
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

* Zero warnings allowed on BOTH `ubuntu-latest` and `windows-latest` (`#[cfg(target_os = ...)]` blocks MUST NOT leave unused `mut`/assignments on the other OS!). Current baseline: **149/149 tests passing** on Linux (`148` lib + `1` bin), including `gui::theme::tests::all_gui_source_non_ascii_glyphs_are_supported_by_noto_sans` (scans all `src/gui/*.rs` against embedded Noto Sans TTF `cmap`s).
* Every new module or bugfix MUST add offline unit tests.

## 3. Non-Negotiable Architectural Invariants

Do **NOT** violate or "simplify away" these design choices (see `docs/adr/0001..0005`):

1. **NO `println!` / `print!` anywhere in `src/`:** `--mcp` owns `stdout`. Log only via `tracing` to `stderr` + `data/logs/app.jsonl` (`build.rs` is the sole `#![allow(clippy::print_stdout)]` exception).
2. **Opt-in debug ports, flag-injection & fingerprint integrity (`adr/0002`):** Normal launch MUST NOT open debug ports. Validate `start_url` (`http://`/`https://`/`about:blank`, no leading `-`) and `extra_args` (block profile/proxy/WebRTC overrides incl. `--webrtc-ip-handling-policy`/`--disable-non-proxied-udp` and `--remote-debugging*` when `enable_debug == false`) in both `service` and `engine`. Enforce `service::validate_profile_fingerprint` on `create_profile`/`update_profile` (engine/OS coherence + valid `GeoLocation`, screen, `DPR`, `CPU`, `color_depth`).
3. **NEVER call `Runtime.enable` on Chromium sync slaves (`adr/0002`):** Use only `Input.dispatch*` / `Page.navigate` + jitter (`50–300ms`, `±2–4px`). Camoucat uses W3C **WebDriver BiDi** and MUST send `session.end` + await worker teardown on stop, reject `connected_slaves.is_empty()` on start, match `started_at` on `action_registry` cleanup, serialize lifecycle starts, and prune/auto-stop via `on_profile_stopped` in `service::stop_profile`.
4. **Relative paths in SQLite & exe-anchored `AppPaths::detect()`:** Store only `data/`-relative paths in DB. Anchor `AppPaths::detect()` via `CAMOUFOX_DATA_DIR` > `current_exe()` (`target/{release,debug}` -> repo; standalone -> `exe_dir`) > `current_dir()` so KDE `.desktop` launches never create stray `~/data/`.
5. **Local Proxy Relay (`adr/0001`) & atomic `LaunchGuard`:** Route all proxied profiles through per-profile `127.0.0.1:0` relays (`MAX_ACTIVE_CONNECTIONS=256`, `tokio::select!` handshake cancel, slowloris `timeout_at`, zero credentials in CLI/prefs/logs). Guard launches with `AppState::launching_profiles` RAII `LaunchGuard` (`409 Conflict` on concurrent double-launch).
6. **Atomic Backups, Zip-Bomb Caps & Host-Core Preservation (`adr/0003`):** Snapshot SQLite via `VACUUM INTO`, strip engine caches, encrypt with AES-256-GCM + Argon2id (`.cfbak`), bundle `cookies/<profile_id>.json`, enforce decompression caps (`16 MiB` metadata, `100k` entries, `4 GiB` extracted), `validate_safe_profile_id` + 5-field proxy match on Merge, atomic `Database::apply_full_restore_tx`, and host `core_versions` preservation/re-discovery.
7. **Fingerprint Coherence, Launch-Time `smart_ua_sync` / GeoIP Sync & Linux Font/Locale/Wayland Safety (`adr/0005`):** Chunk `CAMOU_CONFIG_1..N`/`CAMOU_PREFS_1..N` at `<= 2048B` UTF-8 boundaries (direct spawn, strict `String`/`bool`/`i32`). Run `sync_proxy_geo_before_launch` (bounded `6s` timeout; always checks `Unchecked`/missing-GeoIP proxies, re-checks already-checked proxies when `auto_sync_geoip_on_launch == true`) and `fingerprint::smart_ua_sync` in `service::launch_profile` (`DEFAULT_CHROMIUM_MAJOR = 150`, `MACOS_HW_CONCURRENCY_POOL = &[8, 10, 12, 16]`). Camoucat Linux generates per-profile `FONTCONFIG_FILE` (`camoucat-fonts.conf`), sets `intl.locale.requested`/`intl.accept_languages`, clamps `-width`/`-height`, keeps WebRTC proxy-only prefs `true` when `relay_port > 0`, syncs/clears `webrtc:ipv4`/`ipv6`, and sets `--class`/`--name`/`MOZ_APP_REMOTINGNAME` (+ KWin `MaximizeArea`). Chromium strips `;q=...` from `--accept-lang`, emits BOTH `--webrtc-ip-handling-policy` & `--force-webrtc-ip-handling-policy`, `--fingerprint-memory`, clamped `--window-size`, and Linux `LANG`/`LC_ALL`.
8. **Native GUI Wayland VSync, Full-Width Tables, Host OS Default & Noto Sans Glyphs (`adr/0004`):** Disable `vsync` on Linux Wayland (`src/gui/mod.rs`); never block `update()`; keep GUI port fallback (`8765 -> 8766..8785 -> :0`, strict in `--headless`); keep full-width proportional Profiles/Proxies tables, zero `ui.columns(...)` (use `theme::responsive_two_col` + exact-size pills), host-OS default (`OsTarget::current_host()`), 3-mode inline proxy picker, ghost-selection pruning, visible-filtered bulk scoping, and `all_gui_source_non_ascii_glyphs_are_supported_by_noto_sans` green; keep `web/` zero-NPM (`rust-embed`).
9. **Local security, MCP batch cap & secret redaction:** Bind `127.0.0.1`, enforce `Host`/`Origin` + `Bearer` (`data/auth.token`), enforce `MAX_MCP_BATCH_SIZE = 64` (`-32600`), require `confirm: true` on destructive MCP calls, and redact proxy secrets + tokens in all logs/diagnostics.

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
