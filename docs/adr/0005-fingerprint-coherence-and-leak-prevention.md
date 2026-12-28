# ADR-0005: Empirical Browser Fingerprint Coherence & Leak-Prevention Invariants

* **Status:** Accepted
* **Date:** 2026-12-28
* **Applies to:** `src/fingerprint.rs`, `src/engine/camoucat.rs`, `src/engine/chromium.rs`, `src/engine/mod.rs`, `src/lib.rs`, `src/models.rs`

## Context

Empirical local-loopback testing (`127.0.0.1` probe server) across real **Camoucat `159.0-beta.48`** and **`adryfish/fingerprint-chromium` `150.0.7871.186`** binaries uncovered subtle, high-impact realism and leak defects that static code review alone missed:
1. **Camoucat Linux Missing OS Fonts (`0/35` detected):** Without an explicit per-profile `FONTCONFIG_FILE`, Gecko on Linux failed to load Camoucat's bundled OS font groups (rendering identical widths for `monospace`, `sans-serif`, and `serif`) or fell back to host Linux fonts on spoofed Windows/macOS profiles.
2. **Non-English GeoIP `Intl` Leaks & Chromium `;q=` Corruption:** Camoucat leaked `en-US` in `Intl.DateTimeFormat` / `Date().toString()` without `intl.locale.requested` in `CAMOU_PREFS_*`; Chromium on Linux leaked host locale without POSIX `LANG`/`LC_ALL`; and passing HTTP `;q=0.9` weights into Chromium's `--accept-lang` caused Chromium to append a second `;q=` weight (`Accept-Language: en-US,en;q=0.9,en;q=0.9;q=0.8` and malformed `navigator.languages`).
3. **WebRTC Flag Drift & Direct-to-Proxy Hot-Swap Leaks:** Chromium 150+ switched WebRTC handling from `--force-webrtc-ip-handling-policy` to `--webrtc-ip-handling-policy`, while Direct-with-relay Camoucat profiles risked raw UDP leaks after live Direct → Proxy hot-swap if `proxy_only_if_behind_proxy` started `false`.
4. **Launch-Time Binary ↔ UA/Client-Hints Drift & Hardware Impossibilities:** Profiles created before a core was installed, restored from backup, or switched between `Pin`/`Auto` could launch a Chrome `150`/`158` binary sending `--fingerprint-brand-version=136.0.0.0`, or spawn a `1366×768` profile at `1536×792` (`window.outerWidth > screen.width`), or assign 4 CPU cores to an Apple Silicon Mac (M1/M2/M3 start at 8 cores).

## Decision

Lock in seven empirically verified invariants across both browser engines:
1. **Camoucat Linux Per-Profile `FONTCONFIG_FILE` (`src/engine/camoucat.rs`):** Rewrite `<core_dir>/fontconfig/{windows,macos,linux}/fonts.conf` + `fonts/groups.json` into `<user_data_dir>/camoucat-fonts.conf` with XML-escaped absolute `<dir>` paths and export `FONTCONFIG_FILE` on Linux.
2. **Startup `Intl` & Plain Chromium `--accept-lang`:** Inject `intl.locale.requested` and `intl.accept_languages` into Camoucat `CAMOU_PREFS_*`; set Linux `LANG`/`LC_ALL` via `bcp47_to_posix_utf8` for Chromium; always strip `;q=...` from Chromium `--accept-lang` via `format_chromium_accept_lang` / `sanitize_chromium_accept_lang` (reserving `;q=` strictly for Camoucat's HTTP `headers.Accept-Language`).
3. **Dual WebRTC Switches & Hot-Swap-Safe Proxy Prefs:** Emit **both** `--webrtc-ip-handling-policy=disable_non_proxied_udp` and `--force-webrtc-ip-handling-policy=disable_non_proxied_udp` on Chromium (and block both + `--disable-non-proxied-udp` in `ALWAYS_BLOCKED` `extra_args`); keep Camoucat `media.peerconnection.ice.proxy_only_if_behind_proxy` and `proxy_only_if_pbmode` set to `true` whenever `relay_port > 0` (`obfuscate_host_addresses = true`, `no_host = false`).
4. **Partial GeoIP & `webrtc:ipv4`/`ipv6` Lifecycle:** Sync partial GeoIP (`country`, `timezone`, `exit_ip`) into unified, Camoucat, and Chromium fields (`apply_proxy_geo_to_fingerprint`) and clear stale `webrtc:ipv4`/`ipv6` on proxy unassign or delete (`clear_proxy_network_fp`).
5. **Clamped Window Geometry & Full Config Projection:** Clamp Camoucat `-width`/`-height` (with GTK CSD margin) and Chromium `--window-size` inside spoofed `avail` dimensions so `window.outer* <= screen.*`; emit `--fingerprint-memory` when `device_memory > 0`; project Camoucat `navigator.appVersion`, `locale:language`/`region`/`all`, `screen.availTop`/`availLeft`, and `input:windowsKeyboard`.
6. **Launch-Time `smart_ua_sync` (`src/lib.rs`):** Run `fingerprint::smart_ua_sync(&mut profile.fingerprint, profile.engine, &core_version)` immediately after `resolve_core_for_profile` on every launch (persisting when changed) so binary version, `User-Agent`, `Sec-CH-UA`, and full 4-part `--fingerprint-brand-version` always match while preserving hardware identity.
7. **Modern Desktop Hardware & OS Pools (`src/fingerprint.rs`, `src/models.rs`):** Keep `DEFAULT_CHROMIUM_MAJOR = 150`, `MACOS_HW_CONCURRENCY_POOL = &[8, 10, 12, 16]` for `OsTarget::Macos`, and modern platform versions (Windows 11 24H2 `"19.0.0"`, macOS Sequoia `"15.2.0"`), enforced alongside strict `validate_profile_fingerprint` bounds (`GeoLocation`, screen, `DPR`, `CPU`, `color_depth`).

## Consequences

* **Positive:** Verified 36/36 live `127.0.0.1` coherence assertions across Camoucat 159 and Chromium 150 (real OS fonts with zero host Linux leaks, matching `Intl`/`Date`, zero WebRTC/DNS/CDP leaks, exact binary↔UA alignment, realistic window & hardware metrics).
* **Negative / Trade-offs:** Adds a tiny per-launch `<user_data_dir>/camoucat-fonts.conf` write on Linux and a conditional DB `updated_at` write when a stale profile auto-syncs its UA on launch.

## Do NOT Revert

* **Do NOT** embed `;q=...` quality weights in Chromium `accept_lang` or remove `sanitize_chromium_accept_lang`.
* **Do NOT** drop either `--webrtc-ip-handling-policy` or `--force-webrtc-ip-handling-policy`, or turn off Camoucat `proxy_only_if_behind_proxy` on Direct-with-relay launches.
* **Do NOT** remove Linux `FONTCONFIG_FILE` generation (`prepare_linux_fontconfig`), Camoucat `intl.locale.requested` prefs, Chromium Linux `LANG`/`LC_ALL`, launch-time `smart_ua_sync`, or `MACOS_HW_CONCURRENCY_POOL` (`>= 8` cores).
