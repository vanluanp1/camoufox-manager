<p align="center">
  <img src="../assets/icon-256.png" alt="Camoufox Manager Icon" width="112" height="112" />
</p>

<h1 align="center">Camoufox Manager (Hướng dẫn Tiếng Việt)</h1>

<p align="center">
  <strong>Trình quản lý Profile Trình duyệt Độc lập Dual-Engine bằng Rust thuần — 1 file chạy duy nhất cho Windows &amp; Linux.</strong><br/>
  <a href="../README.md">English Documentation (README.md)</a> · <a href="../ARCHITECTURE.md">Architecture</a> · <a href="TROUBLESHOOTING.md">Troubleshooting</a> · <a href="../CHANGELOG.md">Changelog</a>
</p>

---

## Mục lục

1. [Tổng quan & Tính năng nổi bật](#1-tổng-quan--tính-năng-nổi-bật)
2. [Cài đặt & Khởi chạy nhanh (Windows & Linux)](#2-cài-đặt--khởi-chạy-nhanh)
3. [Hướng dẫn sử dụng ứng dụng (6 phân hệ chính)](#3-hướng-dẫn-sử-dụng-ứng-dụng)
   * [3.1. Quản lý Profiles](#31-quản-lý-profiles)
   * [3.2. Quản lý Proxies & Local Proxy Relay](#32-quản-lý-proxies--local-proxy-relay)
   * [3.3. Sync & Xếp lưới cửa sổ (Window Tiler & Action Synchronizer)](#33-sync--xếp-lưới-cửa-sổ-window-tiler--action-synchronizer)
   * [3.4. Quản lý Browser Cores & Smart UA Sync](#34-quản-lý-browser-cores--smart-ua-sync)
   * [3.5. Backup, Restore & Chuyển máy (Linux ↔ Windows)](#35-backup-restore--chuyển-máy-linux--windows)
   * [3.6. MCP, REST API & Chẩn đoán hệ thống](#36-mcp-rest-api--chẩn-đoán-hệ-thống)
4. [Tùy chọn dòng lệnh (CLI) & Biến môi trường](#4-tùy-chọn-dòng-lệnh-cli--biến-môi-trường)
5. [Cấu trúc thư mục dữ liệu Portable (`data/`) & Bảo mật](#5-cấu-trúc-thư-mục-dữ-liệu-portable-data--bảo-mật)
6. [Xử lý sự cố nhanh](#6-xử-lý-sự-cố-nhanh)
7. [Tài liệu kỹ thuật & Phát triển](#7-tài-liệu-kỹ-thuật--phát-triển)

---

## 1. Tổng quan & Tính năng nổi bật

**Camoufox Manager** được viết 100% bằng **Rust** (không cần Python, không cần Node.js, không dùng Electron/WebView2). Khi chạy, ứng dụng mở trực tiếp cửa sổ **Native Desktop GUI** mượt nhẹ, đồng thời cung cấp **Web Dashboard**, **Local REST API** và **MCP Server** trên `127.0.0.1` trong cùng một tệp thực thi duy nhất.

<p align="center">
  <img src="screenshots/desktop-profiles.png" alt="Camoufox Manager — Quản lý Profiles" width="100%" />
  <br/>
  <em>Giao diện Native Desktop GUI bằng Rust thuần (Dark Slate) — Quản lý Profiles Dual-Engine, Proxy Relay &amp; Xếp lưới nhanh</em>
</p>

<table>
  <tr>
    <td width="50%" align="center">
      <img src="screenshots/desktop-sync-tiler.png" alt="Sync & Xếp lưới cửa sổ" width="100%" />
      <br/>
      <em>Tự sắp xếp cửa sổ đa màn hình (Window Tiler) &amp; Đồng bộ thao tác kèm Random Jitter</em>
    </td>
    <td width="50%" align="center">
      <img src="screenshots/desktop-mcp-diag.png" alt="MCP, API & Diagnostics" width="100%" />
      <br/>
      <em>Cấu hình MCP Server (Stdio &amp; Streamable HTTP) cho AI Agent &amp; Cài đặt hệ thống</em>
    </td>
  </tr>
</table>

| Phân hệ | Khả năng cốt lõi |
| :--- | :--- |
| **Native Desktop GUI + Web UI** | Giao diện Dark Slate tối giản phong cách Linear/Dolphin bằng `eframe`/`egui` (bảng Profiles & Proxies rộng 100% theo tỷ lệ, pill màu dịu không viền dày, nút hành động ghost gọn gàng), nhúng sẵn font tiếng Việt **Noto Sans** (không lỗi dấu hay ký tự vuông `□`), đi kèm Web UI tại `http://127.0.0.1:8765` (tự động chọn cổng dự phòng `8766..8785` nếu cổng `8765` đang bận ở chế độ GUI). |
| **Dual-Engine Isolation** | Quản lý song song **Camoucat** (nhân Firefox/Camoufox với `CAMOU_CONFIG_1..N` / `CAMOU_PREFS_1..N` cắt khối ≤ 2048 bytes, cô lập font HĐH bằng `FONTCONFIG_FILE` riêng trên Linux, đồng bộ `Intl` & `webrtc:ipv4`/`ipv6`) và **`adryfish/fingerprint-chromium`** (cờ C++ `--fingerprint*` + `--fingerprint-memory`, `--accept-lang` chuẩn BCP-47, cờ kép WebRTC cho Chromium 132–150+ và biến `LANG`/`LC_ALL` trên Linux), tự động đồng bộ UA/Client Hints và GeoIP/Timezone proxy ngay trước khi mở, đã kiểm thử **149 unit & integration tests** offline trên Linux (`148` lib + `1` bin). |
| **Built-in Local Proxy Relay** | Tự khởi chạy relay loopback riêng `127.0.0.1:<port>` cho từng profile đang mở, xử lý xác thực `user:pass` cho HTTP CONNECT & SOCKS5 (RFC 1929) **không hiện popup đăng nhập**, **không lộ mật khẩu trong dòng lệnh/prefs**, hỗ trợ **đổi proxy nóng (Hot-Swap)** không cần tắt trình duyệt và chống rò rỉ DNS/WebRTC. |
| **Window Tiler & Action Synchronizer** | Xếp lưới cửa sổ đa màn hình (`Auto`, `2×2`, `3×2`, `4×2` hoặc tùy chỉnh cột/hàng/gap) trên **Windows (Win32)** và **Linux (Hyprland / KDE Plasma / Sway / X11)**. Đồng bộ thao tác **Master → Slaves** theo cơ chế **Opt-in Debug Port**, không bao giờ gọi `Runtime.enable` trên Chromium slave, dùng chuẩn W3C **WebDriver BiDi** cho Camoucat, kèm **Random Jitter**. |
| **Core Auto-Update & Smart UA Sync** | Tự động kiểm tra bản mới từ GitHub Releases (dùng `ETag` tiết kiệm quota, hỗ trợ `GITHUB_TOKEN`), tải tiếp nối (`HTTP Range`), kiểm tra **SHA-256**, giải nén và hoán đổi thư mục theo phiên bản (an toàn trên Windows). Khi kích hoạt nhân mới, **Smart UA Sync** chỉ cập nhật số phiên bản trình duyệt cho các profile `Auto` mà giữ nguyên phần cứng. |
| **Backup & Restore Cross-OS** | Sao lưu SQLite an toàn bằng `VACUUM INTO` (chống hỏng DB khi bật WAL), lọc bỏ thư mục Cache giúp tệp nhẹ hơn **70–90%**, hỗ trợ mã hóa **Argon2id + AES-256-GCM (`.cfbak`)** và gói **Cross-OS Cookies** (`cookies/<profile_id>.json`) giúp chuyển phiên đăng nhập mượt giữa **Linux ↔ Windows**. |
| **AI-Ready (MCP Server & Diagnostics)** | Điều khiển trọn bộ tính năng trực tiếp từ **Antigravity, Claude Code, Codex** qua **Stdio (`--mcp`)** hoặc **Streamable HTTP (`/mcp`)**, kèm endpoint chẩn đoán `/api/diagnostics` tự động che mọi mật khẩu proxy & auth token. |

---

## 2. Cài đặt & Khởi chạy nhanh

### Trên Windows (10 / 11)

#### Cách 1: Dùng bản phát hành sẵn (Khuyên dùng)
1. Tải `camoufox-manager-windows-x86_64.exe` tại mục **[GitHub Releases (mới nhất)](https://github.com/vanluanp1/camoufox-manager/releases/latest)**.
2. Đặt file vào một thư mục riêng (ví dụ `D:\camoufox-manager\`) để dữ liệu được lưu gọn cùng chỗ.
3. **Nhấp đúp trực tiếp** để mở cửa sổ **Native Desktop GUI**, hoặc chạy bằng PowerShell:
   ```powershell
   .\camoufox-manager-windows-x86_64.exe
   # Hoặc chạy chế độ chỉ server (không mở cửa sổ Desktop):
   .\camoufox-manager-windows-x86_64.exe --headless
   ```
4. Mọi dữ liệu (`manager.db`, `profiles/`, `cores/`, `backups/`, `logs/`) tự tạo gọn trong thư mục `data\` cùng cấp với file `.exe`.

#### Cách 2: Tự build từ mã nguồn trên Windows
* **Với Rust + Visual Studio Build Tools (MSVC — chuẩn CI):**
  ```powershell
  git clone https://github.com/vanluanp1/camoufox-manager.git
  cd camoufox-manager
  cargo build --release
  .\target\release\camoufox-manager.exe
  ```
* **Với Rust GNU toolchain (`stable-x86_64-pc-windows-gnu`) + `w64devkit` (không cần cài Visual Studio):**
  ```powershell
  $env:PATH = "$env:USERPROFILE\.cargo\bin;C:\path\to\w64devkit\bin;$env:PATH"
  $env:RUSTFLAGS = "-C link-self-contained=yes"
  cargo build --release
  .\target\release\camoufox-manager.exe
  ```

### Trên Linux (CachyOS / Arch / Ubuntu / Debian / Fedora)

#### Cách 1: Dùng bản phát hành sẵn (Khuyên dùng)
1. Tải `camoufox-manager-linux-x86_64` và `camoufox-manager-linux-x86_64.sha256` tại mục **[GitHub Releases (mới nhất)](https://github.com/vanluanp1/camoufox-manager/releases/latest)**.
2. Đặt cả hai tệp vào một thư mục portable riêng (ví dụ `~/Applications/camoufox-manager/`) để thư mục `data/` luôn nằm gọn cùng cấp với binary, kiểm tra checksum và khởi chạy:
   ```bash
   mkdir -p ~/Applications/camoufox-manager
   cd ~/Applications/camoufox-manager
   sha256sum -c camoufox-manager-linux-x86_64.sha256
   chmod +x camoufox-manager-linux-x86_64

   # Mặc định: mở cửa sổ Native Desktop GUI (+ Local API / Web UI nền tại 127.0.0.1:8765)
   ./camoufox-manager-linux-x86_64

   # Chế độ chỉ chạy server (không cần màn hình — dùng tốt trên VPS/SSH Linux):
   ./camoufox-manager-linux-x86_64 --headless

   # Chế độ MCP Stdio thuần (JSON-RPC 2.0 trên stdout):
   ./camoufox-manager-linux-x86_64 --mcp
   ```
3. *(Tùy chọn)* Tạo shortcut & biểu tượng trong Menu ứng dụng cho bản binary tải sẵn (chạy từ thư mục repo):
   ```bash
   ./scripts/install-desktop.sh ~/Applications/camoufox-manager/camoufox-manager-linux-x86_64
   ```

#### Cách 2: Tự build từ mã nguồn trên Linux
Cài Rust (`rustup`) và các thư viện đồ họa cần cho `eframe`/`winit`/`glow`:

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

Clone mã nguồn và chạy qua `./run.sh` (mọi thông báo của launcher chỉ ghi ra `stderr`, giữ `stdout` sạch tuyệt đối cho `--mcp`):
```bash
git clone https://github.com/vanluanp1/camoufox-manager.git
cd camoufox-manager
./run.sh                    # Tự build release lần đầu & mở Native Desktop GUI
./run.sh --headless         # Chế độ chỉ server (Web UI + REST API + HTTP MCP)
./run.sh --mcp              # Chế độ MCP Stdio thuần
./run.sh --rebuild          # Build lại bản release sau khi git pull
./run.sh --dev              # Build & chạy bản debug (target/debug/camoufox-manager)
```

#### Tích hợp Menu Desktop, Wayland/X11 & Tự nhận diện Cache trên Linux
* **Shortcut KDE Plasma / FreeDesktop:** Chạy `./scripts/install-desktop.sh` (hoặc truyền đường dẫn binary tùy chỉnh `./scripts/install-desktop.sh /path/to/camoufox-manager`). Script sẽ cài bộ icon vào `~/.local/share/icons/hicolor/` và tạo `~/.local/share/applications/camoufox-manager.desktop` (`Exec=`, `TryExec=`, `Path=`, `StartupWMClass=camoufox-manager`). Để gỡ shortcut, chỉ cần xóa `~/.local/share/applications/camoufox-manager.desktop` và `~/.local/share/icons/hicolor/*/apps/camoufox-manager.png`.
* **Tự nhận diện Cache sẵn có:** Khi khởi động, bản Linux tự động quét và nhận diện nhân Camoucat cài sẵn tại `~/.cache/camoucat/` và cơ sở dữ liệu GeoIP tại `~/.cache/camoucore/geoip/*.mmdb` (có thể ghi đè bằng biến `CAMOUFOX_GEOIP_PATH`).
* **Wayland, X11 & Server không màn hình:** Native GUI tự động bật `vsync: false` khi chạy trên Wayland (`WAYLAND_DISPLAY`) để tránh lỗi treo `(Not Responding)` của Mesa `eglSwapBuffers` trên KDE Plasma ([ADR-0004](adr/0004-native-gui-and-wayland-vsync.md)). Nếu gặp sự cố hiển thị trên compositor đặc thù hoặc driver NVIDIA, có thể ép chạy qua XWayland/X11 bằng `WINIT_UNIX_BACKEND=x11 ./camoufox-manager-linux-x86_64`. Trên server Linux / SSH không có giao diện đồ họa, dùng cờ `--headless` hoặc `--mcp`.

#### Công cụ xếp cửa sổ tùy chọn trên Linux
| Môi trường Desktop (DE) | Công cụ cần có |
| :--- | :--- |
| **KDE Plasma (Wayland)** | `kdotool` / KWin scripting — Arch/CachyOS: `sudo pacman -S kdotool` (hoặc AUR `paru -S kdotool`); Ubuntu/Fedora/distro khác: `cargo install kdotool` |
| **Hyprland** | Có sẵn `hyprctl` |
| **Sway** | Có sẵn `swaymsg` |
| **X11 (XFCE / i3 / Openbox / ...)** | `wmctrl` & `xdotool` (`pacman -S wmctrl xdotool` / `apt install wmctrl xdotool` / `dnf install wmctrl xdotool`) |
| **GNOME Wayland** | Mutter chặn ứng dụng ngoài di chuyển cửa sổ (ứng dụng sẽ hiển thị cảnh báo rõ ràng). |

---

## 3. Hướng dẫn sử dụng ứng dụng

Khi mở ứng dụng lần đầu, làm theo **3 bước khởi động nhanh**:
1. Vào tab **Browser Cores** → nhấn **Kiểm tra cập nhật** rồi **Cài đặt / Cập nhật** để tải nhân **Camoucat** và/hoặc **fingerprint-chromium**.
2. *(Tùy chọn)* Vào tab **Proxies** → dán danh sách proxy và nhấn **+ Thêm Proxy**, sau đó bấm **Check tất cả** để lấy Exit IP, độ trễ và GeoIP/múi giờ.
3. Vào tab **Profiles** → nhấn **+ Tạo Profile** → chọn Engine, HĐH mục tiêu, Proxy → nhấn **Lưu** rồi bấm **Mở**.

---

### 3.1. Quản lý Profiles
* **Engine:** Chọn `Camoucat` (Firefox) hoặc `Chromium` (`fingerprint-chromium`).
* **Tự động nhận diện HĐH nền (`OS Target`):** Khi tạo profile mới, ứng dụng tự chọn mặc định theo HĐH đang chạy (`Linux` trên Linux, `Windows` trên Windows, `macOS` trên macOS) và vẫn cho phép đổi tự do — tự đồng bộ User-Agent, `navigator.platform`, WebGL, font, độ phân giải.
* **Chọn / Nhập Proxy 3 chế độ ngay trong modal:** Chuyển nhanh giữa **`Direct`**, **`Từ kho Proxy (N)`**, hoặc **`+ Nhập Proxy mới`** (dán trực tiếp `host:port:user:pass` / `socks5://...` để vừa thêm vào kho vừa gán ngay cho profile); phần **Fingerprint JSON** được thu gọn mặc định cho gọn gàng.
* **Chính sách nhân (`Core Policy`):** `Auto` (theo bản Active mới nhất + Smart UA Sync) hoặc `Pin` (cố định phiên bản).
* **Chế độ Debug (`enable_debug`):** Mặc định **TẮT** (ADR-0002), chỉ bật khi cần cho **Action Synchronizer** hoặc tự động hóa.
* **Thao tác hàng loạt & Cookies:** Hỗ trợ Mở / Đóng / Gán Proxy / Gán Nhóm / Xóa hàng loạt, Import/Export Cookies JSON và thanh Xếp lưới nhanh (`Auto`, `2×2`, `3×2`, `4×2`).
* **Đóng trình duyệt an toàn:** Gửi tín hiệu đóng êm (`WM_CLOSE` trên Windows / `SIGTERM` trên Linux) trước khi thu hồi trọn vẹn cây tiến trình bằng Win32 Job Object / Unix Process Group.

### 3.2. Quản lý Proxies & Local Proxy Relay
* Hỗ trợ nhập đơn lẻ hoặc dán nhiều dòng (`host:port`, `host:port:user:pass`, `user:pass@host:port`, `http://...`, `https://...`, `socks5://...`, IPv6 `[::1]:1080`), tự bỏ dòng trống/comment `#` và lọc trùng.
* Kiểm tra đồng thời tới 16 proxy, tự đồng bộ múi giờ, ngôn ngữ, tọa độ GeoIP & `webrtc:ipv4`/`ipv6` sang các profile đang dừng.
* **Tự động Check GeoIP & đồng bộ Timezone trước khi mở profile:** Với proxy mới chưa kiểm tra (`Unchecked`) hoặc thiếu múi giờ/Exit IP, ứng dụng luôn tự check nhanh (timeout `6s`, không treo khi proxy lỗi) và đồng bộ `timezone`, `locale`, `Accept-Language`, `geolocation`, `webrtc:ipv4`/`ipv6` ngay trước khi mở trình duyệt. Bật thêm tùy chọn **Tự check lại GeoIP/Timezone proxy mỗi lần mở** (`auto_sync_geoip_on_launch` trong Cài đặt chung, mặc định tắt) nếu dùng proxy xoay/residential.
* Đổi hoặc gỡ proxy của profile **đang chạy** sẽ hot-swap trực tiếp trên Local Proxy Relay mà không cần khởi động lại trình duyệt.

### 3.3. Sync & Xếp lưới cửa sổ (Window Tiler & Action Synchronizer)
* **Window Tiler:** Chọn màn hình đích, bố cục lưới (`Auto`, `2×2`, `3×2`, `4×2` hoặc tùy chỉnh cột/hàng/gap) và danh sách profile rồi nhấn **Xếp lưới ngay**.
* **Action Synchronizer:** Mở nhanh các profile ở chế độ Debug Opt-in, chọn 1 **Master** + nhiều **Slaves**, cấu hình **Random Jitter** (`Min/Max ms`, `Click ±px`) rồi bấm **Bắt đầu Sync**. Hỗ trợ Broadcast nhanh `URL`, `Reload`, `Back`, `Forward`.

### 3.4. Quản lý Browser Cores & Smart UA Sync
* Kiểm tra và cài đặt trực tiếp từ GitHub Releases với `ETag`, tải tiếp nối `HTTP Range`, xác thực **SHA-256** và hoán đổi thư mục theo phiên bản.
* Giữ song song nhiều phiên bản để rollback tức thì; bảo vệ phiên bản đang kích hoạt hoặc đang có profile chạy khỏi xóa nhầm.

### 3.5. Backup, Restore & Chuyển máy (Linux ↔ Windows)
* **Tạo Backup:** `Full` (kèm `VACUUM INTO` DB snapshot) hoặc `Selected`; hỗ trợ **Bỏ qua Cache** (nhẹ hơn 70–90%), **Cross-OS Cookies** (`cookies/<profile_id>.json`) và mã hóa **Argon2id + AES-256-GCM (`.cfbak`)**.
* **Khôi phục:** Chế độ `Merge` (không ghi đè profile cũ) hoặc `Full` (tự tạo `pre-restore-*.db` và bảo toàn các Browser Core cục bộ của máy đích).

### 3.6. MCP, REST API & Chẩn đoán hệ thống
* Sao chép nhanh cấu hình JSON cho **Antigravity / Claude Code / Codex** ở cả 2 chế độ **Stdio (`--mcp`)** và **Streamable HTTP (`/mcp`)**.
* Quản lý Global Settings và nút **Copy Diagnostics cho AI** (đã tự che mật khẩu proxy và Bearer token).

---

## 4. Tùy chọn dòng lệnh (CLI) & Biến môi trường

* **CLI:** *(mặc định mở GUI)* · `--headless` / `--server-only` · `--mcp` · `--port <PORT>` · `--data-dir <PATH>` · `--no-auto-update`
* **Env:** `CAMOUFOX_DATA_DIR` · `CAMOUFOX_GEOIP_PATH` · `GITHUB_TOKEN` · `RUST_LOG`

---

## 5. Cấu trúc thư mục dữ liệu Portable (`data/`) & Bảo mật

Mọi dữ liệu runtime nằm gọn trong `data/` (`manager.db`, `auth.token`, `profiles/`, `cores/`, `backups/`, `geoip/`, `logs/app.jsonl.*`) bằng đường dẫn tương đối. Server chỉ lắng nghe `127.0.0.1`, kiểm tra `Host`/`Origin`, yêu cầu Bearer token, bắt buộc `confirm: true` cho thao tác phá hủy qua MCP và che toàn bộ bí mật trong log.

---

## 6. Xử lý sự cố nhanh

Xem bảng chẩn đoán đầy đủ tại [docs/TROUBLESHOOTING.md](TROUBLESHOOTING.md).

---

## 7. Tài liệu kỹ thuật & Phát triển

* [README.md (English)](../README.md) · [ARCHITECTURE.md](../ARCHITECTURE.md) · [AGENTS.md](../AGENTS.md) · [Rust Conventions](../.agent/rules/rust-conventions.md)
* [PROTOCOL_NOTES.md](PROTOCOL_NOTES.md) · [TROUBLESHOOTING.md](TROUBLESHOOTING.md) · [CHANGELOG.md](../CHANGELOG.md)
* ADRs: [0001](adr/0001-local-proxy-relay.md) · [0002](adr/0002-opt-in-debug-port.md) · [0003](adr/0003-cross-os-cookie-portability.md) · [0004](adr/0004-native-gui-and-wayland-vsync.md) · [0005](adr/0005-fingerprint-coherence-and-leak-prevention.md)
