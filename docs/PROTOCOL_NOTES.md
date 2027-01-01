# Protocol & Engine Integration Reference (`PROTOCOL_NOTES.md`)

Exact low-level wire formats, environment variable contracts, browser CLI flags, synchronization protocols, Smart UA Sync rules, and cache exclusion lists used by `camoufox-manager`.

---

## 1. Camoucat (Camoufox / Firefox) Environment Protocol

Camoucat reads two families of chunked JSON environment variables at startup: `CAMOU_CONFIG_1..N` (C++ anti-detect engine config) and `CAMOU_PREFS_1..N` (JavaScript `camoucat.cfg` AutoConfig startup prefs).

### 1.1. Chunking Contract (`src/fingerprint.rs`)
* **Serialization:** Compact JSON (`serde_json::to_string`, no pretty whitespace).
* **Chunk Size Limit:** Strictly **`<= 2048` bytes** per variable (`CAMOU_CONFIG_1`, `CAMOU_CONFIG_2`, ..., and `CAMOU_PREFS_1`, `CAMOU_PREFS_2`, ...).
* **Indexing:** Strictly **1-based** and contiguous (`1..=N`). Any gap (e.g., missing `_1` or `_2`) stops reading at the gap and truncates the JSON!
* **UTF-8 Safety:** Split chunks on valid UTF-8 `char` boundaries (`str::is_char_boundary`), never arbitrary byte offsets.
* **Direct Exec Only:** Always invoke `Command::new(camoucat_bin)` directly without `cmd.exe` or `sh -c`. On Windows, the total process environment block is capped at **32,767 UTF-16 code units** (and `cmd.exe` imposes an ~8 KB line limit). Keep `CAMOU_CONFIG_*` + `CAMOU_PREFS_*` compact and strip unused keys.
* **Clean Environment:** Clear any inherited `CAMOU_CONFIG_*` / `CAMOU_PREFS_*` variables from the parent environment before attaching the profile's chunks so stale higher-index chunks (e.g., `_9`) cannot bleed into shorter configs.

### 1.2. `CAMOU_PREFS_1..N` Strict Type & Startup Rules (`camoucat.cfg`)
In Camoucat's `camoucat.cfg`, startup prefs are loaded before the first window opens via `Services.prefs.getDefaultBranch(null)`:

```js
// Actual Camoucat startup behavior (camoucat.cfg):
// Reads CAMOU_PREFS_1, CAMOU_PREFS_2, ... until empty, then JSON.parse(raw).
// Supported value types ONLY:
//   - string  -> branch.setStringPref(name, value)
//   - integer -> Number.isInteger(value) -> branch.setIntPref(name, value)
//   - boolean -> branch.setBoolPref(name, value)
// ANY other JSON type (float like 1.5, null, array, object) OR malformed JSON
// triggers: Services.startup.quit(Ci.nsIAppStartup.eForceQuit)
```

**Mandatory rules for `CAMOU_PREFS_*`:**
1. Validate every value via `crate::fingerprint::validate_camou_prefs` (delegated from `CamoucatEngine::validate_camou_prefs`) **before** launching: strictly `Value::String`, `Value::Bool`, or **32-bit signed integer** (`i32::try_from(n)`). Gecko's `branch.setIntPref` rejects 64-bit integers `> i32::MAX` (e.g., `9999999999`), floats, `null`, arrays, and nested objects — any of which triggers `eForceQuit`.
2. **Proxy Relay Prefs (when profile uses a proxy):**
   * `network.proxy.type`: `1` (manual proxy)
   * `network.proxy.http`: `"127.0.0.1"` / `network.proxy.http_port`: `<relay_port>`
   * `network.proxy.ssl`: `"127.0.0.1"` / `network.proxy.ssl_port`: `<relay_port>`
   * `network.proxy.socks`: `"127.0.0.1"` / `network.proxy.socks_port`: `<relay_port>` (if SOCKS5 relay mode)
   * `network.proxy.socks_version`: `5`
   * `network.proxy.socks_remote_dns`: `true` (prevents local DNS leaks)
   * `network.proxy.no_proxies_on`: `""`
   * `network.proxy.allow_hijacking_localhost`: `false`
3. **WebRTC Leak Hardening (Camoucat FF142+ / #538 & Hot-Swap Safety):**
   * Keep host candidates obfuscated via mDNS (`media.peerconnection.ice.obfuscate_host_addresses = true`, `media.peerconnection.ice.no_host = false`) — suppressing host candidates (`no_host = true`) produces an unnatural single-`srflx` ICE shape that anti-bot scripts flag.
   * Keep `media.peerconnection.ice.proxy_only_if_behind_proxy = true` and `media.peerconnection.ice.proxy_only_if_pbmode = true` whenever `relay_port > 0 || has_upstream_proxy` (`build_camoucat_proxy_prefs`), matching `camoucat.cfg` defaults so a live Direct → Proxy hot-swap cannot leak raw UDP candidates.
   * Partial GeoIP & `exit_ip` sync (`apply_proxy_geo_to_fingerprint` / `clear_proxy_network_fp`): populates `webrtc:ipv4` or `webrtc:ipv6` from `exit_ip` (clearing the opposite family) across create, update, bulk assign, and check, and clears stale `webrtc:ipv4`/`ipv6` whenever a proxy is unassigned or deleted.
   * **Automatic Pre-Launch Proxy GeoIP & Timezone Sync (`service::sync_proxy_geo_before_launch`):** Right before building `LaunchSpec`, `service::launch_profile` checks attached proxies inside a bounded `6s` `tokio::time::timeout`: any `Unchecked` proxy (or proxy missing `timezone` / `exit_ip`) is **always** checked and synced (`timezone`, `locale`, `Accept-Language`, `geolocation`, `webrtc:ipv4`/`ipv6`, persisted when changed). Enabling `AppSettings::auto_sync_geoip_on_launch` (default `false`) also re-checks already-checked proxies on every launch for rotating/residential proxies; timeouts or unreachable proxies log `tracing::warn!` and fall back cleanly to cached metadata without blocking launch.
4. **Startup `Intl` Locale Prefs (`src/engine/camoucat.rs`):**
   * Automatically injects `intl.locale.requested` (`fp.locale`) and `intl.accept_languages` (`fp.languages.join(", ")`) into `CAMOU_PREFS_*` when absent from user overrides so `Intl.DateTimeFormat`, `Intl.NumberFormat`, and `Date().toString()` match non-`en-US` profiles from startup.

### 1.3. Camoucat Core Layout, Linux Fontconfig Isolation & CLI Arguments
* Installed directory layout (mirrors official Camoucat archives, ~1.34 GB):
  * Executable: `camoucat` (Linux) / `camoucat.exe` (Windows)
  * Metadata & Fonts: `version.json` (`version`, `build`, `asset_id`, `asset_size`, `sha256`), `camoucat.cfg`, `properties.json`, `fontconfig/{windows,macos,linux}/fonts.conf`, `fonts/groups.json`
* **Linux Per-Profile `FONTCONFIG_FILE` (`prepare_linux_fontconfig`):**
  * Under `#[cfg(target_os = "linux")]`, reads `<core_dir>/fontconfig/{windows,macos,linux}/fonts.conf` and `<core_dir>/fonts/groups.json` (`readBy["win"|"mac"|"lin"]`), rewrites `<dir prefix="cwd">fonts</dir>` into XML-escaped absolute `<dir><core_dir>/fonts/<group></dir>` paths, writes `<user_data_dir>/camoucat-fonts.conf`, and sets `FONTCONFIG_FILE` in the spawned environment — preventing `0/35` missing OS fonts and host Linux font leaks.
* **Projected `CAMOU_CONFIG_*` Coherence Keys (`build_camoucat_config_value` / `build_camou_config_map`):**
  * Projects `navigator.appVersion`, `locale:language`, `locale:region`, `locale:all` (`fp.languages.join(",")`), `screen.availTop` (`25` on macOS, `0` otherwise), `screen.availLeft` (`0`), `input:windowsKeyboard` (`os == OsTarget::Windows`), and `webrtc:ipv4`/`ipv6`.
* Standard CLI invocation:
  * `-profile <abs_profile_dir>`
  * `-no-remote` (allows multiple independent profiles simultaneously)
  * `-width <w> -height <h>` clamped inside spoofed avail dimensions with GTK CSD margin (`avail_w.saturating_sub(140).clamp(800, 1280).min(avail_w)` × `avail_h.saturating_sub(140).clamp(560, 800).min(avail_h)`) so `window.outer* <= screen.*`.
  * Linux window tagging (`#[cfg(target_os = "linux")]`): passes BOTH `--class camou-prof-<profile_id>` and `--name camou-prof-<profile_id>` plus `MOZ_APP_REMOTINGNAME=camou-prof-<profile_id>` in env so Wayland (`xdg_toplevel.app_id` / KWin / Hyprland / Sway / `kdotool`) and X11 (`WM_CLASS`) both match.
  * **ONLY when `enable_debug == true`:** `--remote-debugging-port <port>` (opens WebDriver BiDi on `127.0.0.1:<port>`). Never pass this flag on normal launches!

---

## 2. `adryfish/fingerprint-chromium` CLI Protocol

`adryfish/fingerprint-chromium` applies deterministic hardware/software fingerprint spoofing via native C++ command-line switches.

### 2.1. Required & Recommended CLI Flags (`src/engine/chromium.rs`)

| Flag | Purpose / Value | Notes |
| :--- | :--- | :--- |
| `--user-data-dir=<abs_dir>` | Isolated profile storage (`data/profiles/<id>`) | Must be unique per running instance. |
| `--fingerprint=<u32_seed>` | Deterministic fingerprint seed (canvas, WebGL, audio, client rects) | Generated once per profile; preserved across core upgrades. |
| `--fingerprint-platform=<os>` | Spoofed OS platform: `windows`, `macos`, or `linux` | Must match profile's `os_target` and UA platform token. |
| `--fingerprint-brand=<brand>` | Browser brand (`Chrome`, `Edge`, `Opera`, `Vivaldi`) | Default `Chrome`; aligns `navigator.userAgentData` / `Sec-CH-UA`. |
| `--fingerprint-brand-version=<ver>` | Major/full brand version (when supported by core build) | Kept in sync by Smart UA Sync. |
| `--fingerprint-platform-version=<ver>` | Spoofed OS platform version (emitted in both `Some(chrom)` and fallback branches) | Aligns `Sec-CH-UA-Platform-Version`. |
| `--fingerprint-memory=<gb>` | Spoofed `navigator.deviceMemory` when `device_memory > 0` | Keeps JS memory aligned with FP config. |
| `--timezone=<iana_tz>` | Spoofed IANA timezone (e.g., `America/New_York`) | Derived from GeoIP of assigned proxy or manual override. |
| `--lang=<bcp47>` | Primary UI locale (e.g., `en-US`, `de-DE`) | On Linux, also sets `LANG` & `LC_ALL` to `<lang_underscore>.UTF-8` (`bcp47_to_posix_utf8`) so ICU/`Intl` matches `--lang`. |
| `--accept-lang=<tags>` | Plain comma-separated BCP-47 tags **WITHOUT `;q=...`** (e.g., `de-DE,de,en-US,en`) | Enforced via `format_chromium_accept_lang` / `sanitize_chromium_accept_lang`; Chromium appends `;q=` itself (passing `;q=` corrupts `Accept-Language` & `navigator.languages`!). |
| `--window-size=<w>,<h>` | Initial viewport clamped to `avail_w.min(1280),avail_h.min(720)` | Guarantees `window.outer* <= screen.*`. |
| `--proxy-server=<scheme>://127.0.0.1:<port>` | Points strictly to per-profile Local Proxy Relay | Never include `user:pass` here. |
| `--host-resolver-rules="MAP * ~NOTFOUND , EXCLUDE 127.0.0.1"` | Blocks all local OS DNS lookups when proxied | **Mandatory** whenever `--proxy-server` is set; prevents DNS leaks! |
| `--webrtc-ip-handling-policy=disable_non_proxied_udp` & `--force-webrtc-ip-handling-policy=disable_non_proxied_udp` | Prevents raw UDP WebRTC WAN/LAN IP leaks across both Chromium 150+ and 132–149 | Emit **BOTH** switches whenever a proxy/relay is active; both flags (+ `--disable-non-proxied-udp`) are blocked in `extra_args`. |
| `--class=camou-prof-<profile_id>` | Linux WM_CLASS / Wayland `app_id` tag | Enables `WindowTiler` matching on Linux. |
| `--no-first-run` `--no-default-browser-check` | Suppresses first-run dialogs and prompts | Standard clean launch flags. |
| `--remote-debugging-port=<port>` | **OPT-IN ONLY** (`enable_debug == true`) | Bound to `127.0.0.1`; omitted on normal launches (see ADR-0002). |

### 2.2. Launch Argument Sanitization, Profile OS & Proxy Parsing Contracts

* **`start_url` & `extra_args` Defense-in-Depth (`src/lib.rs` + `src/engine/{mod,camoucat,chromium}.rs`):**
  * `start_url`: Rejects leading `-` (CLI flag injection), ASCII control chars, and schemes other than `http://`, `https://`, or `about:blank`.
  * `extra_args`: Unconditionally blocks isolation & leak overrides (`-profile`, `--profile`, `--user-data-dir`, `--proxy-server`, `--proxy-pac-url`, `--no-proxy-server`, `--proxy-auto-detect`, `--host-resolver-rules`, `--webrtc-ip-handling-policy`, `--force-webrtc-ip-handling-policy`, `--disable-non-proxied-udp`); blocks `--remote-debugging*`, `-marionette`, `--devtools`, and `--inspect*` whenever `enable_debug == false` (protects [ADR-0002](adr/0002-opt-in-debug-port.md)).
* **Profile Fingerprint Validation, OS Update & Randomize-FP API (`src/api.rs`, `src/lib.rs`):**
  * `service::validate_profile_fingerprint` validates engine payload/OS coherence (`fp.os`, `camoucat`/`chromium` presence, `chromium.platform`, `extra_args`) plus finite numeric bounds (`GeoLocation` lat/lon/accuracy, positive screen width/height, `DPR`, `CPU`, `color_depth`) on `create_profile` and `update_profile`.
  * `PUT /api/profiles/{id}` applies `os_target` and `req.fingerprint` so stale `fp.os` can never overwrite a newly selected OS; when `os_target` changes with `req.fingerprint == None`, regenerates a full OS-matching fingerprint while preserving attached proxy GeoIP.
  * `POST /api/profiles/{id}/randomize-fp` accepts an optional JSON body `{ "os_target": "windows" | "macos" | "linux" }` (empty body still uses the saved profile OS); `POST /api/fingerprint/preview` previews without mutating SQLite.
* **Strict Proxy Parsing & Deduplication (`src/proxy_checker.rs`, `src/lib.rs`):**
  * Bracketed IPv6 `[ipv6]:port[:user:pass]` is validated strictly via `std::net::Ipv6Addr::from_str` **before** `rsplit_once('@')` (so passwords with `@` like `[::1]:8081:u:p@ss` parse cleanly while `[bad host]:8080` and `[]:8080` are rejected) and formatted with brackets in display names (`http://[::1]:8080`, `socks5://[::1]:1080`).
  * Scheme URLs (`http://`, `https://`, `socks5://`) MUST include an explicit `:port` in the authority (including `:80`/`:443`); portless URLs return `400 BadRequest("proxy missing :port")`.
  * Structured `POST /api/proxies` runs the same `validate_proxy_host` rules. Bulk `raw_lines` deduplicates identical `(protocol, host_lowercase, port, username, password)` entries preserving first-seen order.
* **Resource & DoS Caps (`src/proxy_relay.rs`, `src/backup.rs`, `src/mcp.rs`, `src/core_manager.rs`):**
  * Proxy relay: `MAX_ACTIVE_CONNECTIONS = 256`, anti-slowloris `timeout_at` header deadline, `tokio::select!` shutdown cancellation across pre-tunnel handshakes.
  * Backup restore decompression caps: `16 MiB` metadata (`manifest.json` / `cookies/*.json`), `100,000` archive entries, `4 GiB` total extracted bytes; `RestoreMode::Merge` enforces `validate_safe_profile_id` and exact 5-field proxy collision matching.
  * MCP JSON-RPC batch cap: `MAX_MCP_BATCH_SIZE = 64` (oversized batches return `-32600`).
  * Core downloads: `60s` streaming chunk read timeout and bounded `core_tasks` retention (`64` finished tasks).

---

## 3. Synchronization Protocols: CDP (No `Runtime.enable`) vs WebDriver BiDi

See [ADR-0002](adr/0002-opt-in-debug-port.md).

### 3.1. Chromium Sync via Stealth CDP (`src/synchronizer.rs`)
* **Forbidden CDP calls on Slaves:**
  * **NEVER call `Runtime.enable`** — triggers `console.debug` / `Error.stack` serialization traps used by Cloudflare Turnstile, DataDome, PerimeterX, and CreepJS to detect CDP.
  * **NEVER call `Page.addScriptToEvaluateOnNewDocument`** on slaves unless explicitly required for an isolated non-antidetect debugging tool.
* **Allowed Slave CDP commands:**
  * `Input.dispatchMouseEvent` (`mousePressed`, `mouseReleased`, `mouseMoved`, `mouseWheel`)
  * `Input.dispatchKeyEvent` (`keyDown`, `keyUp`, `rawKeyDown`, `char`)
  * `Page.navigate` (for Quick Broadcast URL bar: `POST /api/sync/navigate`)
* **Chromium Master Navigation Actions:**
  * `MasterObserver::execute_master_action` handles `SyncAction::Back` and `SyncAction::Forward` on Chromium Master via `Page.getNavigationHistory` + `Page.navigateToHistoryEntry` (and updates `last_url` so the next poll tick does not emit a duplicate slave navigation).
* **Humanization Jitter (Mandatory per slave dispatch):**
  * Delay jitter: uniform random `jitter_min_ms..=jitter_max_ms` (default `50–300 ms`) scheduled independently per slave so actions do not hit target servers at identical millisecond timestamps.
  * Coordinate jitter: `±click_jitter_px` (default `±2–4 px`) clamped to viewport bounds on mouse events.

### 3.2. Camoucat Sync via W3C WebDriver BiDi
* Camoucat (Firefox) supports the standard **W3C WebDriver BiDi** protocol over WebSocket when launched with `--remote-debugging-port` (opt-in only).
* **Why BiDi instead of Juggler:** Playwright's internal Juggler protocol changes frequently between Firefox betas and requires invasive startup plumbing; WebDriver BiDi is standardized across Gecko releases.
* **Key BiDi lifecycle & commands used by `BiDiSyncTransport`:**
  * Session init: `session.new` → discover active browsing context via `browsingContext.getTree`.
  * Navigation broadcast: `browsingContext.navigate` (`{ context, url, wait: "none" }`).
  * Input replay: `input.performActions` (pointer move/down/up + key down/up actions) with the same per-slave random delay & coordinate jitter.
  * **Mandatory Teardown (`session.end`):** Firefox allows only a single active WebDriver BiDi session per browser instance. `BiDiSyncTransport::close()` MUST send `{"id": ..., "method": "session.end", "params": {}}` (with bounded 2s send/ack timeouts) before closing the WebSocket so subsequent Sync restarts never fail with `"invalid session id"`.
  * **Session Coordinator Safety:** Lifecycle start/stop is serialized under a dedicated mutex; `stop_sync` cancels queued jitter delays via `cancel_rx` and awaits all slave worker `JoinHandle`s and `master.close()` before returning; `service::stop_profile` calls `on_profile_stopped` to immediately prune stopped/deleted slaves and auto-stop sync when the last slave exits; `start_sync` returns `AppError::Internal` and resets `active = false` whenever `connected_slaves.is_empty()`; `action_registry` keys unregistration on `started_at` so an exiting old session can never wipe a newly started session's channel.

---

## 4. Core Release Matching, Safe Extraction & Smart UA Sync (`src/core_manager.rs`, `src/fingerprint.rs`)

### 4.1. GitHub Asset Tokenization & Safe Tar Symlinks (`src/core_manager.rs`)
* **Delimited OS/Arch Matching:** Asset filenames are split on non-alphanumeric separators (`asset_tokens`). Windows and Linux matchers explicitly reject `darwin`/`macos`/`mac` assets (preventing naive `"darwin".contains("win")` false positives on Windows) and match only delimited tokens (`win`/`win64`/`win32`/`windows`, `lin`/`linux`).
* **Safe Tar Symlink Extraction (`extract_tar_safe`):** Linux `.tar.xz`/`.tar.gz` Chromium archives rely on internal symlinks (e.g., `lib*.so`, binary wrappers). `extract_tar_safe` validates symlink targets via `validate_relative_symlink_target` (rejects empty, absolute, or `dest_dir`-escaping `..` targets) and creates safe internal relative symlinks on Unix (`std::os::unix::fs::symlink`).

### 4.2. Smart UA Sync & Hardware Pool Realism (`src/fingerprint.rs`, `src/lib.rs`)

When a browser core upgrades (e.g., Camoucat `158.0` → `159.0` or Chromium `150.0.7871.186` → `158.0.8127.107`), profiles with `core_policy = "auto"` update **only version tokens** so their HTTP/JS version matches the actual engine TLS/HTTP2/JS-engine behavior without resetting hardware identity. Additionally, `service::launch_profile` executes `fingerprint::smart_ua_sync(&mut profile.fingerprint, profile.engine, &core_version)` immediately after `resolve_core_for_profile` (persisting `updated_at` if version tokens changed) so restored, pre-install, or switched profiles never launch a binary with mismatched `User-Agent`, `Sec-CH-UA`, or `--fingerprint-brand-version`.

* **Realistic OS & Hardware Pools (`src/fingerprint.rs`, `src/models.rs`):**
  * `DEFAULT_CHROMIUM_MAJOR = 150` (both generator and `FingerprintConfig::baseline`).
  * `MACOS_HW_CONCURRENCY_POOL = &[8, 10, 12, 16]` for `OsTarget::Macos` (Apple Silicon M1/M2/M3/Pro start at 8 cores; Windows/Linux use `&[4, 8, 12, 16]`).
  * Platform version pools include Windows 11 24H2 (`"19.0.0"`) and macOS Sequoia (`"15.2.0"`).

#### Invariant Preservation Rules
* **MUST UPDATE:**
  * **Camoucat / Firefox UA:**
    * Regex `rv:(\d+\.\d+)` → `rv:<major>.<minor>` (e.g., `rv:159.0`)
    * Regex `Firefox/(\d+\.\d+)` → `Firefox/<major>.<minor>` (e.g., `Firefox/159.0`)
    * Keep `Gecko/20100101` frozen (standard Firefox token).
  * **Chromium UA & Client Hints:**
    * Regex `Chrome/(\d+)\.\d+\.\d+\.\d+` → `Chrome/<major>.0.0.0` (matches Chromium UA-Reduction format!)
    * `Sec-CH-UA` / `navigator.userAgentData.brands`: update `"Chromium"` and `"Google Chrome"` major version token `v="<major>"`; update `uaFullVersion` to `<full_version>`.
* **MUST NEVER CHANGE during Smart UA Sync:**
  * `os_target` / OS string (`Windows NT 10.0; Win64; x64`, `Macintosh; Intel Mac OS X 10_15_7`, `X11; Linux x86_64`)
  * `fingerprint` seed, WebGL vendor/renderer, Canvas/Audio noise, Screen width/height/DPR, `hardwareConcurrency`, `deviceMemory`, Fonts list, Timezone, Locale.
* **Pinned profiles (`core_policy = "pin"`):** Completely skipped during core activation/auto-update.

---

## 5. Backup Cache Exclusion Lists (`src/backup.rs`)

When `exclude_cache = true`, backups shrink by **70–90%** while preserving logins, cookies, IndexedDB, LocalStorage, extensions, and bookmarks.

### 5.1. Chromium (`adryfish/fingerprint-chromium`) Excluded Subpaths
Relative to `data/profiles/<id>/`:
* `Default/Cache/`, `Default/Code Cache/`, `Default/GPUCache/`, `Default/DawnCache/`, `Default/DawnGraphiteCache/`, `Default/DawnWebGPUCache/`
* `Default/Service Worker/CacheStorage/`, `Default/Service Worker/ScriptCache/`
* `ShaderCache/`, `GrShaderCache/`, `GraphiteDawnCache/`
* `Crashpad/`, `BrowserMetrics/`, `component_crx_cache/`, `extensions_crx_cache/`
* `OptimizationGuidePredictionModels/`, `Safe Browsing/`
* Transient lock files: `SingletonLock`, `SingletonCookie`, `SingletonSocket`, `LOCK`

### 5.2. Camoucat (Firefox) Excluded Subpaths
Relative to `data/profiles/<id>/`:
* `cache2/`
* `startupCache/`
* `jumpListCache/`
* `thumbnails/`
* `shader-cache/`
* `safebrowsing/`
* `crashes/`, `minidumps/`, `datareporting/archived/`
* Transient lock files: `lock`, `.parentlock`, `parent.lock`

### 5.3. Preserved Critical State (NEVER Excluded)
* **Chromium:** `Default/Cookies`, `Default/Login Data`, `Default/Web Data`, `Default/Preferences`, `Default/Local Storage/`, `Default/IndexedDB/`, `Default/Extensions/`, `Local State`.
* **Camoucat:** `cookies.sqlite`, `places.sqlite`, `prefs.js`, `storage/`, `extensions/`, `cert9.db`, `key4.db`, `logins.json`.
