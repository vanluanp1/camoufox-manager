# ADR-0001: Built-In Local Proxy Relay for Upstream Authentication & Hot-Swap

* **Status:** Accepted
* **Date:** 2026-12-21
* **Applies to:** `src/proxy_relay.rs`, `src/engine/camoucat.rs`, `src/engine/chromium.rs`

## Context

Both browser engines fail to handle authenticated proxies (`user:pass@host:port`) cleanly when passed directly:
1. **Chromium (`--proxy-server`)** intentionally ignores embedded `user:pass` credentials and opens an interactive OS/browser authentication modal on every launch, breaking unattended multi-profile workflows. Workarounds using MV2/MV3 proxy extensions introduce detectable extension fingerprints and break across Chromium versions.
2. **Firefox / Camoucat** does not accept inline proxy credentials in `prefs.js` / `CAMOU_PREFS_*` without triggering an auth dialog or relying on an extension.
3. Passing credentials via CLI arguments or profile files exposes secrets to local process tables (`ps aux`, Windows Task Manager) and accidental backups/logs.
4. Rotating a proxy on a live profile normally requires restarting the browser.

## Decision

Embed a lightweight, pure-Rust Tokio **Local Proxy Relay** inside `camoufox-manager` (`src/proxy_relay.rs`):
* For every launched profile that has a proxy assigned, bind a dedicated loopback TCP listener on `127.0.0.1:0` (OS-assigned ephemeral port).
* Point the browser exclusively at `127.0.0.1:<relay_port>` with **no authentication**.
* The relay accepts browser connections (HTTP `CONNECT` / plain HTTP and SOCKS5) and authenticates upstream to the configured HTTP/HTTPS proxy (`Proxy-Authorization: Basic ...`) or SOCKS5 proxy (**RFC 1929** username/password negotiation).
* Store the upstream target behind `Arc<RwLock<UpstreamProxy>>` so proxy reassignment hot-swaps upstream routing for new connections without restarting the browser.
* Combine with DNS/WebRTC leak controls (`--host-resolver-rules="MAP * ~NOTFOUND , EXCLUDE 127.0.0.1"` on Chromium, `network.proxy.socks_remote_dns = true` on Camoucat).

## Consequences

* **Positive:** Zero auth popups on both Camoucat and Chromium; zero browser extensions needed (clean fingerprint); upstream credentials never appear in CLI args, `prefs.js`, or backups; live proxy hot-swap works seamlessly; relays auto-shutdown when a profile stops.
* **Negative / Trade-offs:** Adds one local loopback TCP hop per connection (negligible latency, `< 0.5 ms`); `camoufox-manager` must remain running while proxied profiles are open.

## Do NOT Revert

* **Do NOT** replace the Local Proxy Relay with Chromium/Firefox auth extensions (`webRequestAuthRequired`) or by injecting `user:pass@` directly into `--proxy-server` / `CAMOU_PREFS_*`.
* **Do NOT** bind the relay listener to `0.0.0.0`; it MUST bind strictly to `127.0.0.1`.
