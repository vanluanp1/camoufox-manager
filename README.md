<p align="center">
  <img src="assets/icon-256.png" alt="Camoufox Manager" width="112" height="112" />
</p>

<h1 align="center">Camoufox Manager</h1>

<p align="center">
  <strong>Pure-Rust, Single-Binary, Dual-Engine Isolated Browser Profile Manager &amp; AI Automation Control Plane for Windows &amp; Linux.</strong>
</p>

<p align="center">
  <a href="https://github.com/vanluanp1/camoufox-manager/releases/latest">
    <img alt="Release: v0.1.4" src="https://img.shields.io/badge/Release-v0.1.4-0ea5e9" />
  </a>
  <a href="https://github.com/vanluanp1/camoufox-manager/actions/workflows/release.yml">
    <img alt="CI & Release" src="https://github.com/vanluanp1/camoufox-manager/actions/workflows/release.yml/badge.svg" />
  </a>
  <img alt="Language: Rust" src="https://img.shields.io/badge/Rust-2021%20Single%20Binary-orange?logo=rust" />
  <img alt="Platforms: Windows & Linux" src="https://img.shields.io/badge/Platforms-Windows%2010%2F11%20%7C%20Linux-2563eb" />
  <img alt="Engines: Camoucat & Chromium" src="https://img.shields.io/badge/Engines-Camoucat%20(Firefox)%20%2B%20Chromium-6366f1" />
  <img alt="MCP: Stdio + Streamable HTTP" src="https://img.shields.io/badge/MCP%20Server-Stdio%20%2B%20HTTP%20(18%20Tools)-10b981" />
  <a href="LICENSE">
    <img alt="License: MIT" src="https://img.shields.io/badge/License-MIT-slate" />
  </a>
</p>

<p align="center">
  <strong>English</strong> · <a href="docs/README.vi.md">Tiếng Việt</a> · <a href="ARCHITECTURE.md">Architecture</a> · <a href="docs/PROTOCOL_NOTES.md">Protocol Reference</a> · <a href="docs/TROUBLESHOOTING.md">Troubleshooting</a> · <a href="CHANGELOG.md">Changelog</a>
</p>

---

## Overview

**Camoufox Manager** is a self-contained, zero-runtime-dependency desktop application and local control plane written entirely in **Rust** (no Electron, no Python, no Node.js). From a single portable executable, it orchestrates isolated browser environments across **two engines** — **Camoucat** (Firefox/Camoufox-based) and **`adryfish/fingerprint-chromium`** (Chromium-based) — while providing:

* A **Native Desktop GUI** (`eframe`/`egui`, Dark Slate UI, embedded Vietnamese/Latin Noto Sans typography) plus a **zero-NPM embedded Web Dashboard** (`rust-embed`) and **Local REST API** on `127.0.0.1`.
* A **per-profile Tokio Local Proxy Relay** that handles authenticated HTTP `CONNECT` and SOCKS5 (`RFC 1929`) upstreams with live hot-swap, zero credentials in process arguments or browser prefs, and DNS/WebRTC leak prevention.
* **Cross-platform Process Supervision, Multi-Monitor Window Tiling & Opt-In Action Synchronization** (Win32 Job Objects + `WM_CLOSE` graceful teardown on Windows; process groups + Hyprland / KDE Plasma / Sway / X11 tiling on Linux).
* **Cryptographically Authenticated Cross-OS Backups** (SQLite `VACUUM INTO`, 70–90% cache pruning, `Argon2id + AES-256-GCM` `.cfbak` archives, and decrypted `cookies/<profile_id>.json` bundles for Linux ↔ Windows migration).
* A **dual-transport Model Context Protocol (MCP) Server** (`--mcp` Stdio and `/mcp` Streamable HTTP) exposing **18 structured tools** plus redacted self-diagnostics for AI agents (**Antigravity, Claude Code, Codex**).

### Designed For

* **Multi-Environment QA & Geo-Testing:** Test regional storefronts, localized apps, and multi-tenant SaaS sessions simultaneously with deterministic OS/locale/timezone profiles and GeoIP-aligned proxies.
* **Isolated Multi-Account Operations:** Maintain strictly separated cookie jars, storage directories, hardware profiles, and authenticated proxies with zero browser extensions required.
* **AI-Agent Browser Orchestration:** Give local coding and operations agents structured, audited control over profile lifecycle, window layouts, proxy pools, backups, and diagnostics over MCP.
* **Portable Cross-OS Teams:** Move profiles seamlessly between Linux workstations and Windows desktops without losing Chromium sessions to OS-bound cookie encryption (DPAPI vs. Keyring).

---

## Screenshots

<p align="center">
  <img src="docs/screenshots/desktop-profiles.png" alt="Camoufox Manager — Native Rust Desktop GUI (Profiles Workspace)" width="100%" />
  <br/>
  <em>Native Rust Desktop GUI (<code>eframe</code>/<code>egui</code> Dark Slate) — Dual-Engine Profiles, Core Auto-Versioning, Local Proxy Relay &amp; Quick Grid Tiling</em>
</p>

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/desktop-sync-tiler.png" alt="Window Tiler & Action Synchronizer" width="100%" />
      <br/>
      <em>Multi-Monitor Window Tiler &amp; Opt-In Action Synchronizer with Random Jitter</em>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/desktop-mcp-diag.png" alt="MCP Server & Diagnostics" width="100%" />
      <br/>
      <em>Dual-Transport MCP Server (Stdio &amp; Streamable HTTP), Global Settings &amp; Redacted Diagnostics</em>
    </td>
  </tr>
</table>

---

## Table of Contents

1. [Key Capabilities](#key-capabilities)
2. [System Architecture](#system-architecture)
3. [Security & Isolation Model](#security--isolation-model)
4. [Installation & Quick Start](#installation--quick-start)
5. [Application Guide (6 Workspaces)](#application-guide-6-workspaces)
6. [AI Agent Integration (MCP Server)](#ai-agent-integration-mcp-server)
7. [Local REST API Overview](#local-rest-api-overview)
8. [CLI Reference, Environment Variables & Portable Data Layout](#cli-reference-environment-variables--portable-data-layout)
9. [Engineering Quality, Testing & CI/CD](#engineering-quality-testing--cicd)
10. [Documentation Index & License](#documentation-index--license)

---

## Key Capabilities

| Area | Technical Implementation |
| :--- | :--- |
| **Single-Binary Desktop + Server** | Native `eframe 0.31` / `egui 0.31` GUI on the main OS thread + background Tokio/Axum HTTP server (`127.0.0.1:8765`, automatic fallback `8766..8785` / `:0` in GUI mode; strict bind in `--headless`). Wayland Mesa EGL `vsync: false` avoids KDE `(Not Responding)` deadlocks ([ADR-0004](docs/adr/0004-native-gui-and-wayland-vsync.md)). |
| **Dual-Engine Orchestration** | **Camoucat (Firefox):** Compact JSON chunked strictly at `<= 2048` bytes on UTF-8 char boundaries (`CAMOU_CONFIG_1..N`, `CAMOU_PREFS_1..N`) with strict `string \| bool \| i32` validation, per-profile Linux `FONTCONFIG_FILE` OS font isolation, startup `intl.locale.requested` prefs, clamped `-width`/`-height`, and `webrtc:ipv4`/`ipv6` sync.<br/>**`fingerprint-chromium` (Chrome):** Native C++ `--fingerprint*` & `--fingerprint-memory` switches, plain BCP-47 `--accept-lang` (no `;q=...`), dual WebRTC switches (`--webrtc-ip-handling-policy` & `--force-webrtc-ip-handling-policy`), `--host-resolver-rules`, clamped `--window-size`, and Linux `LANG`/`LC_ALL` ICU sync. |
| **Built-In Local Proxy Relay** | Spawns one loopback `127.0.0.1:0` relay per running profile (`src/proxy_relay.rs`). Auto-detects HTTP `CONNECT`, plain HTTP, and SOCKS5; injects upstream auth in memory; supports **live upstream hot-swap** without restarting browsers ([ADR-0001](docs/adr/0001-local-proxy-relay.md)). |
| **Process & Window Control** | **Windows:** Win32 Job Objects (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`), graceful `WM_CLOSE` pass before job termination, `EnumWindows`/`SetWindowPos` grid tiling with tool/helper-window filtering.<br/>**Linux:** Dedicated process groups (`SIGTERM` → `SIGKILL`) and `--class`/`app_id` tiling via `hyprctl`, `kdotool`, `swaymsg`, and `wmctrl`/`xdotool`. |
| **Opt-In Action Synchronizer** | Standard launches never open debugging ports ([ADR-0002](docs/adr/0002-opt-in-debug-port.md)). Opt-in Master → Slaves replay uses minimal CDP (**never calling `Runtime.enable`**) on Chromium and W3C **WebDriver BiDi** (with clean `session.end` teardown) on Camoucat, applying randomized per-slave delay (`50–300 ms`) and pointer offset (`±2–4 px`) jitter. |
| **Browser Core Lifecycle** | GitHub Releases checker with persisted `ETag` caching & optional `GITHUB_TOKEN`, HTTP `Range` resumable streaming downloads, incremental **SHA-256** verification, safe zip/tar extraction (Zip Slip & escaping-symlink rejection), versioned atomic directory swap, and **Smart UA Sync** for `Auto`-policy profiles. |
| **Encrypted Cross-OS Backup** | Atomic SQLite WAL snapshots via `VACUUM INTO`, engine-specific cache pruning (70–90% size reduction), `Argon2id + AES-256-GCM` authenticated encryption (`.cfbak`, `CFBK01` AAD header), and decrypted per-profile `cookies/<profile_id>.json` portability bundles ([ADR-0003](docs/adr/0003-cross-os-cookie-portability.md)). |
| **MCP Server & Self-Diagnostics** | Full JSON-RPC 2.0 MCP implementation over **Stdio (`--mcp`)** and **Streamable HTTP (`/mcp`)** with 18 tools, destructive `confirm: true` guards, and `GET /api/diagnostics` returning OS/DE status, active relays, running profiles, and the last 100 redacted log entries. |

---

## System Architecture

```mermaid
flowchart TB
    subgraph Control["Control Plane Clients"]
        GUI["Native Desktop GUI (Default)<br/>eframe 0.31 / egui 0.31 · Noto Sans"]
        Web["Embedded Dark-Mode Web UI<br/>rust-embed (Zero-NPM)"]
        MCPStdio["AI Agent · MCP Stdio<br/>camoufox-manager --mcp"]
        MCPHttp["AI Agent · Streamable HTTP<br/>POST /mcp + Bearer Token"]
    end

    subgraph Binary["camoufox-manager (Single Pure-Rust Binary · 127.0.0.1)"]
        Svc["Shared Service Layer (src/lib.rs :: service)<br/>RAII LaunchGuard · Input Sanitization"]
        API["Axum REST API & Security Middleware<br/>Bearer Auth · Host/Origin Guard"]
        MCP["MCP JSON-RPC 2.0 Router (18 Tools)"]
        DB["SQLite WAL + Versioned Migrations<br/>(data/manager.db · Relative Paths)"]
        FP["Pure-Rust Fingerprint + Smart UA Sync"]
        Cores["Core Auto-Updater<br/>ETag · Range Resume · SHA-256 · Atomic Swap"]
        Bak["Backup & Restore Engine<br/>VACUUM INTO · Argon2id + AES-256-GCM"]
        Relay["Per-Profile Local Proxy Relay Pool<br/>127.0.0.1:0 (HTTP CONNECT / SOCKS5)"]
        Eng["BrowserEngine Trait<br/>CamoucatEngine · ChromiumEngine"]
        Proc["OS Process Supervisor<br/>Win32 Job Objects · Unix PGID"]
        Tiler["WindowTiler Trait<br/>Win32 · Hyprland · KDE · Sway · X11"]
        Sync["Action Synchronizer<br/>Stealth CDP (No Runtime.enable) · BiDi"]
    end

    subgraph Runtime["Isolated Browser Processes & Upstream Network"]
        Camou["Camoucat (Firefox)<br/>CAMOU_CONFIG_* / CAMOU_PREFS_*"]
        Chrome["fingerprint-chromium<br/>--fingerprint / --host-resolver-rules"]
        Proxy["Upstream HTTP / HTTPS / SOCKS5 Proxies"]
    end

    GUI -->|"Tokio Handle + mpsc GuiEvent"| Svc
    Web -->|"HTTP + Bearer"| API
    MCPHttp -->|"HTTP + Bearer"| API
    API --> Svc
    API --> MCP
    MCPStdio -->|"Clean stdin/stdout JSON-RPC"| MCP
    MCP --> Svc
    Svc --> DB
    Svc --> FP
    Svc --> Cores
    Svc --> Bak
    Svc --> Relay
    Svc --> Eng
    Svc --> Tiler
    Svc --> Sync
    Eng --> Proc
    Proc --> Camou
    Proc --> Chrome
    Camou -->|"No-auth loopback"| Relay
    Chrome -->|"No-auth loopback"| Relay
    Relay -->|"Authenticated tunnel"| Proxy
    Sync -.->|"Opt-in 127.0.0.1:0<br/>BiDi / Stealth CDP"| Camou
    Sync -.->|"Opt-in 127.0.0.1:0<br/>Stealth CDP"| Chrome
```

### Modular Trait Boundaries

OS-specific and engine-specific logic is strictly isolated behind Rust traits so individual browser engines, window managers, or sync transports can evolve independently:

| Trait | Implementations | Location |
| :--- | :--- | :--- |
| `BrowserEngine` | `CamoucatEngine`, `ChromiumEngine` | `src/lib.rs`, `src/engine/` |
| `WindowTiler` | `WindowsWindowTiler`, `LinuxWindowTiler` | `src/lib.rs`, `src/window_tiler/` |
| `SyncTransport` | `CdpSyncTransport`, `BiDiSyncTransport` | `src/lib.rs`, `src/synchronizer.rs` |
| `ProxyRelayHandle` | `LocalProxyRelay` | `src/config.rs`, `src/proxy_relay.rs` |
| `ProcessHandle` | `ManagedProcess` (Win32 Job Object / Unix PGID) | `src/config.rs`, `src/process.rs` |

---

## Security & Isolation Model

Security invariants are enforced in code and continuously verified by offline unit tests and CI lints:

| Control | Implementation |
| :--- | :--- |
| **Loopback-Only Binding** | HTTP server, Local Proxy Relays, and opt-in debug ports bind exclusively to `127.0.0.1` — never `0.0.0.0`. |
| **Authentication & Anti-CSRF** | 256-bit cryptographically random Bearer token (`data/auth.token`, mode `0600` on Unix) verified with constant-time comparison, combined with strict loopback `Host` and `Origin` checks against DNS rebinding and CSRF. |
| **Zero Credential Exposure** | Upstream proxy credentials never appear in browser CLI arguments (`ps aux` / Task Manager), `prefs.js`, backups, or logs. All log and diagnostic pipelines run through centralized secret redaction. |
| **Flag Injection & Concurrency Guards** | `start_url` (`http://`, `https://`, `about:blank` only; leading `-` rejected) and `extra_args` (blocking profile/proxy overrides and `--remote-debugging*` when `enable_debug == false`) are validated in both `service` and `engine`. An atomic RAII `LaunchGuard` prevents concurrent double-launches (`409 Conflict`). |
| **Authenticated Backup Encryption** | `.cfbak` archives derive 256-bit keys via **Argon2id** (19 MiB, 2 iterations) and encrypt with **AES-256-GCM**, binding the 34-byte `CFBK01 \|\| salt \|\| nonce` header as AEAD Associated Data (AAD). Every ZIP/TAR entry is checked against Zip Slip and escaping symlinks before writing to disk. |
| **Clean MCP Stdio Framing** | `Cargo.toml` sets `[lints.clippy] print_stdout = "deny"` and CI enforces `-D clippy::print_stdout`. All runtime logging goes strictly to `stderr` and rotating `data/logs/app.jsonl.*`. |
| **Destructive Action Confirmation** | Destructive MCP tools (`delete_profile`, `restore_backup`) and bulk delete API calls require explicit `confirm: true`. |

---

## Installation & Quick Start

### Windows (10 / 11)

#### Option 1: Prebuilt Single Executable (Recommended)
1. Download `camoufox-manager-windows-x86_64.exe` from **[GitHub Releases (latest)](https://github.com/vanluanp1/camoufox-manager/releases/latest)** (includes embedded app icon and PE version metadata).
2. Place it in a dedicated folder (e.g., `D:\camoufox-manager\`) and double-click to launch the Native Desktop GUI — or run from PowerShell:
   ```powershell
   .\camoufox-manager-windows-x86_64.exe
   # Headless server-only mode (Web UI + REST API + HTTP MCP, no desktop window):
   .\camoufox-manager-windows-x86_64.exe --headless
   ```
3. All runtime state is automatically stored in `data\` next to the executable (Windows `\\?\` verbatim prefixes are normalized cleanly for browser CLI compatibility).

#### Option 2: Build from Source on Windows
* **With Rust stable + Visual Studio C++ Build Tools (MSVC — matches CI):**
  ```powershell
  git clone https://github.com/vanluanp1/camoufox-manager.git
  cd camoufox-manager
  cargo build --release
  .\target\release\camoufox-manager.exe
  ```
* **With Rust GNU toolchain (`stable-x86_64-pc-windows-gnu`) + portable `w64devkit` (no Visual Studio required):**
  ```powershell
  $env:PATH = "$env:USERPROFILE\.cargo\bin;C:\path\to\w64devkit\bin;$env:PATH"
  $env:RUSTFLAGS = "-C link-self-contained=yes"
  cargo build --release
  .\target\release\camoufox-manager.exe
  ```

---

### Linux (CachyOS / Arch / Ubuntu / Debian / Fedora)

#### Option 1: Prebuilt Linux Binary (Recommended)
1. Download `camoufox-manager-linux-x86_64` and `camoufox-manager-linux-x86_64.sha256` from **[GitHub Releases (latest)](https://github.com/vanluanp1/camoufox-manager/releases/latest)**.
2. Move both files into a dedicated portable folder (e.g., `~/Applications/camoufox-manager/`) so `data/` stays cleanly beside the binary, verify the checksum, and launch:
   ```bash
   mkdir -p ~/Applications/camoufox-manager
   cd ~/Applications/camoufox-manager
   sha256sum -c camoufox-manager-linux-x86_64.sha256
   chmod +x camoufox-manager-linux-x86_64

   # Default: Native Desktop GUI (+ background Local API / Web UI on 127.0.0.1:8765)
   ./camoufox-manager-linux-x86_64

   # Headless server-only mode (no display required — ideal for SSH / Linux servers):
   ./camoufox-manager-linux-x86_64 --headless

   # Pure MCP Stdio mode (JSON-RPC 2.0 on stdout):
   ./camoufox-manager-linux-x86_64 --mcp
   ```
3. *(Optional)* Register the application icon and Start Menu / KRunner shortcut pointing to your prebuilt binary (from a clone of this repo):
   ```bash
   ./scripts/install-desktop.sh ~/Applications/camoufox-manager/camoufox-manager-linux-x86_64
   ```

#### Option 2: Build from Source on Linux
Install the Rust toolchain (`rustup`) plus the system graphics headers required by `eframe`/`winit`/`glow`:

* **Arch / CachyOS / EndeavourOS:**
  ```bash
  sudo pacman -S --needed base-devel rustup libxkbcommon wayland mesa libglvnd libx11 libxcursor libxrandr libxi
  ```
* **Ubuntu / Debian:**
  ```bash
  sudo apt-get update && sudo apt-get install -y \
    build-essential pkg-config libxkbcommon-dev libwayland-dev \
    libgl1-mesa-dev libegl1-mesa-dev libx11-dev libxcursor-dev libxrandr-dev libxi-dev
  ```
* **Fedora:**
  ```bash
  sudo dnf install -y \
    gcc pkg-config libxkbcommon-devel wayland-devel \
    mesa-libGL-devel mesa-libEGL-devel libX11-devel libXcursor-devel libXrandr-devel libXi-devel
  ```

Clone and launch with `./run.sh` (all launcher notices go to `stderr` so `./run.sh --mcp` keeps `stdout` clean):
```bash
git clone https://github.com/vanluanp1/camoufox-manager.git
cd camoufox-manager
./run.sh                    # Builds release on first run & opens Native Desktop GUI
./run.sh --headless         # Server-only mode (Web UI + REST API + HTTP MCP)
./run.sh --mcp              # Pure MCP Stdio mode
./run.sh --rebuild          # Force cargo build --release after pulling updates
./run.sh --dev              # Build & run debug binary (target/debug/camoufox-manager)
```

#### Desktop Menu Integration, Wayland/X11 & Cache Notes
* **KDE Plasma / FreeDesktop Shortcut:** Run `./scripts/install-desktop.sh` (or pass a custom binary path `./scripts/install-desktop.sh /path/to/camoufox-manager`). Installs `assets/icon-{64,256,512}.png` into `~/.local/share/icons/hicolor/` and writes `~/.local/share/applications/camoufox-manager.desktop` (`Exec=`, `TryExec=`, `Path=`, `StartupWMClass=camoufox-manager`). To uninstall, remove `~/.local/share/applications/camoufox-manager.desktop` and `~/.local/share/icons/hicolor/*/apps/camoufox-manager.png`.
* **Auto-Discovered Local Caches:** On startup, Linux automatically detects existing Camoucat installations under `~/.cache/camoucat/` and offline MaxMind databases under `~/.cache/camoucore/geoip/*.mmdb` (override via `CAMOUFOX_GEOIP_PATH`).
* **Wayland, X11 & Headless Servers:** Native GUI automatically sets `vsync: false` when `WAYLAND_DISPLAY` is present to avoid Mesa `eglSwapBuffers` `(Not Responding)` freezes on KDE Plasma ([ADR-0004](docs/adr/0004-native-gui-and-wayland-vsync.md)). If an unusual Wayland compositor or NVIDIA driver has rendering quirks, force XWayland/X11 with `WINIT_UNIX_BACKEND=x11 ./camoufox-manager-linux-x86_64`. On SSH or headless Linux servers without a display, use `--headless` or `--mcp`.

#### Optional Linux Window Tiling Helpers
| Desktop Environment | Tooling |
| :--- | :--- |
| **KDE Plasma (Wayland)** | `kdotool` / KWin scripting — Arch/CachyOS: `sudo pacman -S kdotool` (or AUR `paru -S kdotool`); Ubuntu/Fedora/other distros: `cargo install kdotool` |
| **Hyprland** | Built-in `hyprctl` |
| **Sway** | Built-in `swaymsg` |
| **X11 (XFCE / i3 / Openbox / ...)** | `wmctrl` & `xdotool` (`pacman -S wmctrl xdotool` / `apt install wmctrl xdotool` / `dnf install wmctrl xdotool`) |
| **GNOME Wayland** | Mutter restricts programmatic window placement; the UI surfaces an explicit warning. |

---

## Application Guide (6 Workspaces)

First-run checklist:
1. Open **Browser Cores** → click **Check Updates** and install **Camoucat** and/or **fingerprint-chromium** (existing host Camoucat caches are auto-discovered on startup).
2. *(Optional)* Open **Proxies** → paste your proxy list and run **Check All** to populate latency, exit IP, and GeoIP metadata.
3. Open **Profiles** → click **+ Create Profile** → pick engine, target OS, and proxy → save and launch.

### 1. Profiles
* Full-width proportional dark table (soft borderless tinted pills, quiet hoverable ghost row actions, and a balanced single-bar toolbar) for creating, editing, cloning, filtering (by engine, group, tag, search text), and bulk-operating (**Launch / Stop / Assign Proxy / Assign Group / Delete**) profiles.
* **Host OS Auto-Detection & 3-Mode Inline Proxy Selector:** Creating a profile automatically defaults **OS Target** to the current host OS (`Linux` on Linux, `Windows` on Windows, `macOS` on macOS) and lets you pick **`Direct`**, **`From Proxy Library (N)`**, or **`+ Add New Proxy`** right inside the modal without switching tabs.
* Choose **Engine** (`Camoucat` / `Chromium`) and **Core Policy** (`Auto` follows active core with Smart UA Sync; `Pin` locks an exact core version); expand the collapsed-by-default **Fingerprint JSON** preview or click **Random Fingerprint**; export/import per-profile **Cookies JSON**; trigger one-click **Quick Grid Arrange** (`Auto`, `2×2`, `3×2`, `4×2`).

### 2. Proxies & Local Proxy Relay
* Bulk-import proxies with automatic comment stripping (`#`), strict IPv6 & `:port` validation, and deduplication:
  ```text
  103.120.10.5:8080
  103.120.10.5:8080:username:password
  username:password@103.120.10.5:8080
  http://username:password@proxy.example.com:8080
  https://proxy.example.com:443
  socks5://username:password@45.77.12.34:1080
  socks5h://[::1]:1080
  ```
* Concurrent proxy checker (up to 16 in flight) detects exit IP, latency, and local MaxMind `.mmdb` GeoIP, syncing timezone/locale/coordinates/`webrtc:ipv4`/`ipv6` into stopped profiles.
* **Automatic Pre-Launch GeoIP & Timezone Sync:** Before launching a proxied profile, `Unchecked` proxies (or those missing timezone/exit IP) are automatically checked (bounded `6s` timeout) and synced into the profile's timezone, locale, `Accept-Language`, geolocation, and WebRTC IP. Turn on **Auto-recheck proxy GeoIP/Timezone on every launch** (`auto_sync_geoip_on_launch` in Global Settings, default `false`) for rotating/residential proxies.
* Reassigning or removing a proxy on a **running** profile hot-swaps the Local Proxy Relay upstream immediately with zero browser restart.

### 3. Sync & Window Tiler
* **Window Tiler:** Enumerate host monitors, select target display, choose a preset (`Auto`, `2×2`, `3×2`, `4×2`) or custom rows/cols/gap, and tile all or selected running windows.
* **Action Synchronizer:** Use the built-in **Opt-in Debug Launcher** to start participating profiles with loopback debug ports, assign **1 Master** and **N Slaves**, tune **Random Jitter** (`Min/Max ms`, `Click ±px`), and start live synchronization plus quick **Broadcast** controls (`Navigate URL`, `Reload`, `Back`, `Forward`).

### 4. Browser Cores
* Check upstream GitHub Releases for `daijro/camoucat` and `adryfish/fingerprint-chromium` with `ETag` caching (`304 Not Modified` preserves rate quota).
* Stream downloads with live progress bar, HTTP `Range` resume, **SHA-256** verification, and atomic versioned swap; keep multiple versions side-by-side for instant rollback.
* Toggle **Smart UA Sync** when activating a new core so `Auto` profiles align their browser version tokens without altering hardware/WebGL/screen identity.

### 5. Backup, Restore & Cross-OS Migration
* **Create Backup:** Choose `Full` (atomic `VACUUM INTO` DB snapshot + all profiles/proxies/settings) or `Selected` profiles; enable **Exclude Cache** (70–90% smaller), **Cross-OS Cookies Bundle** (`cookies/<profile_id>.json`), and optional **AES-256-GCM password encryption** (`.cfbak`).
* **Restore:** Drop any `.zip` / `.cfbak` into `data/backups/` for automatic discovery.
  * **`Merge` (default):** Imports profiles/proxies without overwriting existing records (remaps colliding UUIDs).
  * **`Full`:** Creates a `pre-restore-*.db` safety snapshot first, restores full state, preserves/re-discovers valid host `core_versions`, and automatically imports Cross-OS cookies when `manifest.source_os != current_os`.

| Migration Scenario | Recommended Approach |
| :--- | :--- |
| **Same OS** (Windows ↔ Windows or Linux ↔ Linux) | Stop all profiles and copy the entire portable `data/` directory. All SQLite paths are relative. |
| **Cross OS** (Linux ↔ Windows) | Create a backup with **Cross-OS Cookies** enabled (bridges Windows DPAPI vs. Linux Keyring Chromium cookie encryption), copy the archive into `data/backups/` on the destination host, and restore. |

### 6. MCP, API & Diagnostics
* One-click copy for **Stdio** and **Streamable HTTP** MCP configs with masked/toggleable Bearer token.
* Configure persistent **Global Settings** (auto-update cores, auto-recheck proxy GeoIP/Timezone on every launch for rotating proxies, scheduled daily auto-backup + retention count, bind port, default grid geometry, default jitter).
* Live **Redacted Diagnostics** viewer (filterable by log level and keyword) with one-click **Copy Diagnostics for AI**.

---

## AI Agent Integration (MCP Server)

### Stdio Mode (Recommended for Local Desktop Agents)
```json
{
  "mcpServers": {
    "camoufox-manager": {
      "command": "/absolute/path/to/camoufox-manager",
      "args": ["--mcp", "--data-dir", "/absolute/path/to/data"]
    }
  }
}
```

### Streamable HTTP Mode (Connect to Running Instance)
Read the local token from `data/auth.token` (or copy directly from the **MCP, API & Diagnostics** tab):
```json
{
  "mcpServers": {
    "camoufox-manager-http": {
      "url": "http://127.0.0.1:8765/mcp",
      "transport": "streamable-http",
      "headers": {
        "Authorization": "Bearer <TOKEN_FROM_data/auth.token>"
      }
    }
  }
}
```

### MCP Tool Catalog (18 Tools)

| Category | Tools |
| :--- | :--- |
| **Profiles** | `list_profiles`, `create_profile`, `update_profile`, `delete_profile` *(requires `confirm: true`)*, `launch_profile`, `stop_profile` |
| **Window & Sync** | `arrange_windows`, `start_sync`, `stop_sync`, `sync_navigate` |
| **Proxies** | `list_proxies`, `add_proxy`, `check_proxy` |
| **Browser Cores** | `core_status`, `update_core` |
| **Backup & Ops** | `create_backup`, `restore_backup` *(requires `confirm: true`)*, `get_diagnostics` |

---

## Local REST API Overview

All `/api/*` and `/mcp` endpoints require `Authorization: Bearer <token>` and a loopback `Host`/`Origin` header.

| Domain | Endpoints |
| :--- | :--- |
| **Profiles** | `GET/POST /api/profiles` · `GET/PUT/DELETE /api/profiles/{id}` · `POST /api/profiles/bulk` · `POST /api/profiles/{id}/{clone,randomize-fp,launch,stop}` · `POST /api/fingerprint/preview` · `GET/POST /api/profiles/{id}/cookies` |
| **Proxies** | `GET/POST /api/proxies` · `DELETE /api/proxies/{id}` · `POST /api/proxies/check` |
| **Cores** | `GET /api/cores` · `POST /api/cores/{check,install,activate}` · `GET /api/cores/tasks/{task_id}` · `DELETE /api/cores/{engine}/{version}` |
| **Window & Sync** | `GET /api/windows/monitors` · `POST /api/windows/arrange` · `GET /api/sync/status` · `POST /api/sync/{start,stop,navigate,reload,back,forward}` |
| **Backups** | `GET /api/backups` · `POST /api/backups/{create,restore}` · `DELETE /api/backups/{filename}` |
| **System & MCP** | `GET/PUT /api/settings` · `GET /api/mcp/config` · `GET /api/diagnostics` · `POST /mcp` |

---

## CLI Reference, Environment Variables & Portable Data Layout

### CLI Flags
```text
camoufox-manager [OPTIONS]

Options:
      --mcp                 Run pure MCP Stdio JSON-RPC 2.0 server (stdout strictly reserved for MCP)
      --headless            Run HTTP API, Web UI & HTTP MCP only (no desktop window; alias: --server-only)
  -p, --port <PORT>         Bind port on 127.0.0.1 (disables GUI auto-fallback; fails strictly if busy)
      --data-dir <PATH>     Override portable data directory (default: <app-root>/data)
      --no-auto-update      Skip background GitHub core update check on startup
  -h, --help                Print help
  -V, --version             Print version
```

### Environment Variables
| Variable | Purpose |
| :--- | :--- |
| `CAMOUFOX_DATA_DIR` | Override portable `data/` directory path (overridden by `--data-dir`). |
| `CAMOUFOX_GEOIP_PATH` | Direct path to a MaxMind `.mmdb` database for offline GeoIP lookups. |
| `GITHUB_TOKEN` | GitHub Personal Access Token (raises Releases API rate limit from 60 to 5,000 req/hr). |
| `RUST_LOG` | `tracing` log filter (default: `camoufox_manager=info,tower_http=info,warn`). |

### Portable `data/` Layout
```text
data/
├── manager.db          # SQLite WAL database (all stored paths are data/-relative)
├── auth.token          # 256-bit Bearer token (0600 on Unix)
├── profiles/<id>/      # Isolated browser user-data directories
├── cores/
│   ├── camoucat/<ver>/ # Managed Camoucat (Firefox) installations
│   └── chromium/<ver>/ # Managed fingerprint-chromium installations
├── backups/            # .zip / .cfbak archives & automatic pre-restore-*.db snapshots
├── geoip/              # Optional local MaxMind .mmdb database
└── logs/app.jsonl.*    # Daily rotating redacted JSON logs
```

---

## Engineering Quality, Testing & CI/CD

Every commit and pull request is validated on both **`ubuntu-latest`** and **`windows-latest`** via [`.github/workflows/release.yml`](.github/workflows/release.yml):

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings -D clippy::print_stdout
cargo test
```

* **Zero compiler / Clippy warnings** across all targets (`lib`, `bin`, `tests`).
* **149 offline unit & integration tests on Linux** (`148` lib + `1` bin; cross-platform Windows CI verified) covering:
  * SQLite migrations (`PRAGMA user_version`), foreign keys, `VACUUM INTO` hot snapshots, and atomic `Database::apply_full_restore_tx` rollback on mid-restore FK failure.
  * Local Proxy Relay HTTP CONNECT, HTTPS upstream TLS (`rustls` + `webpki-roots`), SOCKS5 RFC 1929 auth, live upstream hot-swap, `MAX_ACTIVE_CONNECTIONS=256`, pre-tunnel `tokio::select!` shutdown cancellation, anti-slowloris `timeout_at` deadlines, and special-character / bracketed IPv6 (`[::1]:8081:u:p@ss`) proxy parsing over mock loopback TCP servers.
  * Strict `validate_profile_fingerprint` (engine/OS coherence + `GeoLocation`/screen/`DPR`/`CPU`/`color_depth` bounds), `CAMOU_PREFS_*` `i32` bounds, UTF-8 boundary chunking (`<= 2048` bytes), per-profile Linux `FONTCONFIG_FILE`, plain Chromium `--accept-lang`, dual WebRTC switches, launch-time & core-activation **Smart UA Sync** (`DEFAULT_CHROMIUM_MAJOR = 150`, `MACOS_HW_CONCURRENCY_POOL >= 8`), automatic pre-launch GeoIP/timezone sync (`sync_proxy_geo_before_launch` + `auto_sync_geoip_on_launch`) & partial GeoIP/`webrtc:ipv4`/`ipv6` cleanup, and CLI flag-injection guards (both launch-time and persisted Chromium `extra_args`).
  * Argon2id + AES-256-GCM `.cfbak` roundtrip, AAD tamper detection, Zip Slip & chained-symlink tar traversal rejection, Merge `validate_safe_profile_id` + 5-field proxy matching, decompression zip-bomb caps (`16 MiB` metadata, `100k` entries, `4 GiB` extracted), strict Full Restore profile path containment, cache pruning, and host-core preservation.
  * Core installer concurrency lock (`409 Conflict`), `60s` streaming chunk read timeout, `.tmp`/corrupt `.download` cleanup, bounded `core_tasks` (64), deterministic semver discovery, HTTP `416` stale `.download` recovery, Stealth CDP (`Runtime.enable` block) & W3C WebDriver BiDi (`session.end` restart, immediate backlog cancellation, serialized lifecycle, live slave pruning & auto-stop via `on_profile_stopped`) sync transports.
  * Win32 Job Objects, race-safe exit watcher + diagnostics dead-relay cleanup, Camoucat Wayland `--name` + `MOZ_APP_REMOTINGNAME`, KDE KWin `MaximizeArea` grid projection, Win32 window candidate ranking & monitor enumeration, expanded IPv6 loopback Host/Origin + MCP `MAX_MCP_BATCH_SIZE=64` & JSON-RPC `-32700`/`-32600` validation, Windows verbatim path normalization, full-width proportional GUI tables / host-OS Create Profile default / inline proxy creation / ghost-selection pruning / visible-filtered bulk scoping / `bulk_busy` guards, and embedded Noto Sans TTF `cmap` glyph coverage across all `src/gui/*.rs`.
* **Tagged Release Automation:** Pushing a `v*` tag builds and publishes `camoufox-manager-linux-x86_64` and `camoufox-manager-windows-x86_64.exe` with verified PE version metadata and SHA-256 checksums.

---

## Documentation Index & License

* **[docs/README.vi.md](docs/README.vi.md)** — Full Vietnamese User Guide (Hướng dẫn Tiếng Việt).
* **[ARCHITECTURE.md](ARCHITECTURE.md)** — System diagrams, trait boundaries, launch/relay/backup/update lifecycles & SQLite ER schema.
* **[AGENTS.md](AGENTS.md)** — Repository map, architectural invariants & AI-maintainer guide.
* **[.agent/rules/rust-conventions.md](.agent/rules/rust-conventions.md)** — Mandatory Rust & `eframe`/`egui` coding standards.
* **[docs/PROTOCOL_NOTES.md](docs/PROTOCOL_NOTES.md)** — Wire formats for `CAMOU_CONFIG_*`/`CAMOU_PREFS_*`, Chromium flags, Stealth CDP, WebDriver BiDi, Smart UA Sync & cache filters.
* **[docs/TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md)** — Symptom → Root Cause → Diagnostic / Fix matrix.
* **Architecture Decision Records (ADRs):**
  * [ADR-0001: Built-In Local Proxy Relay](docs/adr/0001-local-proxy-relay.md)
  * [ADR-0002: Opt-In Debug Ports & `Runtime.enable`-Free Sync](docs/adr/0002-opt-in-debug-port.md)
  * [ADR-0003: Cross-OS Cookie Portability & Relative-Path Storage](docs/adr/0003-cross-os-cookie-portability.md)
  * [ADR-0004: Pure-Rust Native GUI & Wayland VSync Resilience](docs/adr/0004-native-gui-and-wayland-vsync.md)
  * [ADR-0005: Empirical Fingerprint Coherence & Leak-Prevention Invariants](docs/adr/0005-fingerprint-coherence-and-leak-prevention.md)
* **[CHANGELOG.md](CHANGELOG.md)** — Version history, migrations & QA hardening log.

### License

Released under the **[MIT License](LICENSE)**.
