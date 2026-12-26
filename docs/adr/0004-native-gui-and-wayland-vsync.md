# ADR-0004: Pure-Rust Native Desktop GUI (`eframe`/`egui`), Wayland `vsync: false` & Startup Resilience

* **Status:** Accepted
* **Date:** 2026-12-24
* **Applies to:** `src/gui/`, `src/main.rs`, `src/config.rs`, `build.rs`, `assets/`, `scripts/install-desktop.sh`

## Context

Users expect an antidetect profile manager to open directly as a standalone desktop application from their OS menu (KDE Plasma on CachyOS/Arch Linux or double-clicking `.exe` on Windows) without manually opening a browser URL — while keeping the single-binary, zero-Python/Node.js, low-RAM footprint.

During real-world KDE Plasma (Wayland, `1920x1080 @ 1.25x`) and desktop-menu launch testing, four subtle production pitfalls emerged:
1. **Wayland Mesa EGL VSync Deadlock:** With `eframe`'s default `vsync: true` on Linux Wayland, Mesa `eglSwapBuffers` blocked the main UI thread indefinitely inside `__x64_sys_ppoll` after 2 `wl_surface.commit()` calls, starving `xdg_wm_base.ping` and causing KWin to mark the window `(Not Responding)`.
2. **Silent Startup Exit on Busy Port `8765`:** When launched from a KDE `.desktop` menu (`Terminal=false`) while an earlier instance held `127.0.0.1:8765`, `TcpListener::bind` failed with `AddrInUse` and exited `status=1` before creating any GUI window.
3. **Stray `~/data/` Directory on Menu Launch:** Launching via `.desktop` defaults `CWD` to `$HOME`. Anchoring `AppPaths::detect()` purely to `current_dir()` silently created an empty `~/data/` instead of opening the installation's `data/`.
4. **Missing Unicode Glyphs (`□` Tofu) & Compact Viewport Clipping:** `egui`'s default font lacks full Vietnamese diacritics, and even bundled `NotoSans-{Regular,Bold}.ttf` lacks decorative dingbats (`'✕'`, `'→'`, `'↔'`, `'▼'`, `'▶'`, `'★'`), rendering `□` boxes in production UIs.

## Decision

1. **Pure-Rust `eframe 0.31` / `egui 0.31` Default Entrypoint (`src/gui/`):**
   * Default launch runs the Native Desktop GUI (`glow` + `wayland` + `x11`) on the main OS thread while running the Axum Local API + embedded Web UI + HTTP `/mcp` server on a background Tokio runtime (`--headless` runs server-only; `--mcp` runs pure Stdio JSON-RPC).
   * Embed `assets/fonts/NotoSans-{Regular,Bold}.ttf` for complete Vietnamese rendering on both Linux and Windows, and enforce glyph coverage automatically in CI via `gui::theme::tests::all_gui_source_non_ascii_glyphs_are_supported_by_noto_sans`.
   * Embed custom cyber-fox icons (`assets/icon-256.png` for window `IconData` & `/icon.png`, `assets/icon-64.png` for sidebar, `assets/icon.ico` via `build.rs` + `winresource` on Windows, and `scripts/install-desktop.sh` hicolor icons + `.desktop` with `Path=` and `TryExec=` on Linux).
2. **Disable `vsync` on Linux Wayland (`src/gui/mod.rs`):**
   * Configure `eframe::NativeOptions { vsync: !(cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some()), .. }`. Wayland compositors already pace surface presentation, while `ctx.request_repaint_after(...)` keeps idle CPU near 0% and eliminates the Mesa EGL deadlock (`xdg_wm_base.ping` answered in microseconds).
3. **Executable-Anchored `AppPaths::detect()` (`src/config.rs`):**
   * Precedence: `CAMOUFOX_DATA_DIR` / `--data-dir` > `current_exe()` (`<repo>/target/{release,debug}` or `<repo>/target/<triple>/{release,debug}` -> `<repo>`; standalone portable binary -> `exe_dir`) > `current_dir()` fallback only when `current_exe()` fails or resides in system bin dirs (`/usr/bin`, `/bin`, `/usr/local/bin`, `/sbin`, `/usr/sbin`).
4. **Automatic Local API Port Fallback in Default GUI Mode (`src/main.rs`):**
   * When `!cli.headless && !cli.mcp && cli.port.is_none()`, `bind_local_listener` tries `preferred_port` (`8765`), then `(port + 1)..=(port + 20)`, then `127.0.0.1:0`, surfacing a non-blocking amber toast on fallback so the GUI window always opens. `--headless` and explicit `--port` retain strict `AddrInUse` failure.

## Consequences

* **Positive:** Single-binary ~34 MB desktop app with instant launch from KDE/Windows, zero browser-runtime overhead (no Electron/WebView2), zero Wayland `(Not Responding)` freezes, crisp Vietnamese typography verified at compile/test time, and resilient menu launching even when `:8765` is busy.
* **Negative / Trade-offs:** Compiling on Linux requires X11/Wayland/EGL dev headers (handled in `.github/workflows/release.yml` and documented in `README.md`); UI strings in `src/gui/` must stay within Noto Sans's `cmap`.

## Do NOT Revert

* **Do NOT** re-enable `vsync: true` unconditionally on Linux Wayland in `src/gui/mod.rs`.
* **Do NOT** revert `AppPaths::detect()` to bare `std::env::current_dir()` or remove `Path=` / `TryExec=` from `assets/camoufox-manager.desktop.template`.
* **Do NOT** remove GUI port fallback (`bind_local_listener`) or weaken strict bind errors for `--headless` / explicit `--port`.
* **Do NOT** delete or bypass `gui::theme::tests::all_gui_source_non_ascii_glyphs_are_supported_by_noto_sans`.
