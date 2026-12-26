# ADR-0002: Opt-In Debug Ports & `Runtime.enable`-Free Action Synchronization

* **Status:** Accepted
* **Date:** 2026-12-21
* **Applies to:** `src/engine/camoucat.rs`, `src/engine/chromium.rs`, `src/synchronizer.rs`, `src/api.rs`

## Context

Many antidetect managers unconditionally pass `--remote-debugging-port` (CDP) or Juggler pipes on every browser launch so automation/sync can attach at any time. However:
1. An open debugging port increases local attack surface and leaves detectable process/flag artifacts when the user is only browsing manually.
2. Modern anti-bot systems (Cloudflare Turnstile, DataDome, PerimeterX, Akamai) actively probe for **CDP `Runtime.enable`** side effects (such as `Error.stack` getter invocation during console serialization) and immediately flag or challenge automated sessions.
3. Relying on Playwright's private **Juggler** protocol for Firefox/Camoucat causes frequent breakage across Firefox release cycles.
4. Synchronizing multiple browser windows with identical millisecond timestamps and pixel coordinates creates trivially detectable cross-account bot correlation.

## Decision

1. **Opt-In Debugging Only:** Standard profile launches (`enable_debug: false`, the default) **MUST NOT** pass `--remote-debugging-port` or open any BiDi/CDP socket. Debug ports are bound strictly on `127.0.0.1:0` only when the user explicitly launches a profile for **Action Sync** or **MCP Automation** (`enable_debug: true`).
2. **No `Runtime.enable` on Sync Slaves:** In `src/synchronizer.rs`, Chromium slave connections use minimal CDP exclusively (`Input.dispatchMouseEvent`, `Input.dispatchKeyEvent`, `Page.navigate`) and **MUST NEVER** send `Runtime.enable`.
3. **W3C WebDriver BiDi for Camoucat:** Synchronizing Camoucat profiles uses the standard W3C WebDriver BiDi protocol (`browsingContext.navigate`, `input.performActions`) rather than internal Juggler internals.
4. **Mandatory Per-Slave Jitter:** Every mirrored action applies independent randomized latency (`50–300 ms` default) and pointer offset (`±2–4 px` default).

## Consequences

* **Positive:** Standard browsing sessions have a 100% clean anti-detect posture with zero open debugging sockets; synced Chromium slaves evade `Runtime.enable` traps; Camoucat sync stays resilient across Firefox upgrades.
* **Negative / Trade-offs:** A profile launched in normal mode cannot join an active Sync session until relaunched with `enable_debug: true` (the UI provides a one-click "Launch Selected for Sync" action).

## Do NOT Revert

* **Do NOT** turn `--remote-debugging-port` on by default for normal profile launches.
* **Do NOT** introduce `Runtime.enable` (or Playwright/Puppeteer default attach flows that silently call `Runtime.enable`) into `src/synchronizer.rs` slave dispatch.
* **Do NOT** replace WebDriver BiDi with Juggler for Camoucat synchronization.
