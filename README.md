<p align="center">
  <img src="assets/icon-256.png" alt="Camoufox Manager Icon" width="112" height="112" />
</p>

<h1 align="center">Camoufox Manager</h1>

<p align="center">
  <strong>Trình quản lý Profile Antidetect Dual-Engine bằng Rust thuần — 1 file chạy duy nhất cho Windows &amp; Linux.</strong><br/>
  <em>Pure-Rust Single-Binary Dual-Engine Antidetect Profile Manager for Windows &amp; Linux.</em>
</p>

<p align="center">
  <img alt="Language: Rust" src="https://img.shields.io/badge/Rust-Pure%20Single%20Binary-orange?logo=rust" />
  <img alt="Platforms: Windows & Linux" src="https://img.shields.io/badge/Platforms-Windows%2010%2F11%20%7C%20Linux-blue" />
  <img alt="Engines: Camoucat & fingerprint-chromium" src="https://img.shields.io/badge/Engines-Camoucat%20(Firefox)%20%2B%20Chromium-6366f1" />
  <img alt="MCP Ready" src="https://img.shields.io/badge/AI%20MCP-Stdio%20%2B%20Streamable%20HTTP-10b981" />
  <img alt="License: MIT" src="https://img.shields.io/badge/License-MIT-slate" />
</p>

---

## Mục lục / Table of Contents

1. [Tổng quan & Tính năng nổi bật](#1-tổng-quan--tính-năng-nổi-bật--overview--key-features)
2. [Cài đặt & Khởi chạy nhanh (Windows & Linux)](#2-cài-đặt--khởi-chạy-nhanh--installation--quick-start)
3. [Hướng dẫn sử dụng ứng dụng (6 phân hệ chính)](#3-hướng-dẫn-sử-dụng-ứng-dụng--user-guide)
   * [3.1. Quản lý Profiles](#31-quản-lý-profiles)
   * [3.2. Quản lý Proxies & Local Proxy Relay](#32-quản-lý-proxies--local-proxy-relay)
   * [3.3. Sync & Xếp lưới cửa sổ (Window Tiler & Action Synchronizer)](#33-sync--xếp-lưới-cửa-sổ-window-tiler--action-synchronizer)
   * [3.4. Quản lý Browser Cores & Smart UA Sync](#34-quản-lý-browser-cores--smart-ua-sync)
   * [3.5. Backup, Restore & Chuyển máy (Linux ↔ Windows)](#35-backup-restore--chuyển-máy-linux--windows)
   * [3.6. MCP, REST API & Chẩn đoán hệ thống](#36-mcp-rest-api--chẩn-đoán-hệ-thống)
4. [Tùy chọn dòng lệnh (CLI) & Biến môi trường](#4-tùy-chọn-dòng-lệnh-cli--biến-môi-trường)
5. [Cấu trúc thư mục dữ liệu Portable (`data/`) & Bảo mật](#5-cấu-trúc-thư-mục-dữ-liệu-portable-data--bảo-mật)
6. [Xử lý sự cố nhanh](#6-xử-lý-sự-cố-nhanh--quick-troubleshooting)
7. [Tài liệu kỹ thuật & Phát triển](#7-tài-liệu-kỹ-thuật--phát-triển--developer-docs)

---

## 1. Tổng quan & Tính năng nổi bật / Overview & Key Features

**Camoufox Manager** được viết 100% bằng **Rust** (không cần Python, không cần Node.js, không dùng Electron/WebView2). Khi chạy, ứng dụng mở trực tiếp cửa sổ **Native Desktop GUI** mượt nhẹ, đồng thời cung cấp **Web Dashboard**, **Local REST API** và **MCP Server** trên `127.0.0.1` trong cùng một tệp thực thi duy nhất.

| Phân hệ | Khả năng cốt lõi |
| :--- | :--- |
| **Native Desktop GUI + Web UI** | Giao diện Dark Slate bằng `eframe`/`egui`, nhúng sẵn font tiếng Việt **Noto Sans** (không lỗi dấu hay ký tự vuông `□`), đi kèm Web UI tại `http://127.0.0.1:8765` (tự động chọn cổng dự phòng `8766..8785` nếu cổng `8765` đang bận ở chế độ GUI). |
| **Dual-Engine Antidetect** | Quản lý song song **Camoucat** (nhân Firefox/Camoufox với `CAMOU_CONFIG_1..N` / `CAMOU_PREFS_1..N` cắt khối an toàn ≤ 2048 bytes) và **`adryfish/fingerprint-chromium`** (Chrome với cờ C++ `--fingerprint*`), kèm bộ sinh Fingerprint khớp từng HĐH (`Windows` / `macOS` / `Linux`). |
| **Built-in Local Proxy Relay** | Tự khởi chạy relay loopback riêng `127.0.0.1:<port>` cho từng profile đang mở, xử lý xác thực `user:pass` cho HTTP CONNECT & SOCKS5 (RFC 1929) **không hiện popup đăng nhập**, **không lộ mật khẩu trong dòng lệnh/prefs**, hỗ trợ **đổi proxy nóng (Hot-Swap)** không cần tắt trình duyệt và chống rò rỉ DNS/WebRTC. |
| **Window Tiler & Action Synchronizer** | Xếp lưới cửa sổ đa màn hình (`Auto`, `2×2`, `3×2`, `4×2` hoặc tùy chỉnh cột/hàng/gap) trên **Windows (Win32)** và **Linux (Hyprland / KDE Plasma / Sway / X11)**. Đồng bộ thao tác **Master → Slaves** theo cơ chế **Opt-in Debug Port**, không bao giờ gọi `Runtime.enable` trên Chromium slave, dùng chuẩn W3C **WebDriver BiDi** cho Camoucat, kèm **Random Jitter** (độ trễ & lệch tọa độ ngẫu nhiên). |
| **Core Auto-Update & Smart UA Sync** | Tự động kiểm tra bản mới từ GitHub Releases (dùng `ETag` tiết kiệm quota, hỗ trợ `GITHUB_TOKEN`), tải tiếp nối (`HTTP Range`), kiểm tra **SHA-256**, giải nén và hoán đổi thư mục theo phiên bản (an toàn trên Windows). Khi kích hoạt nhân mới, **Smart UA Sync** chỉ cập nhật số phiên bản trình duyệt cho các profile `Auto` mà giữ nguyên WebGL, Canvas, màn hình, phần cứng. |
| **Backup & Restore Cross-OS** | Sao lưu SQLite an toàn bằng `VACUUM INTO` (chống hỏng DB khi bật WAL), lọc bỏ thư mục Cache giúp tệp nhẹ hơn **70–90%**, hỗ trợ mã hóa **Argon2id + AES-256-GCM (`.cfbak`)** và gói **Cross-OS Cookies** (`cookies/<profile_id>.json`) giúp chuyển phiên đăng nhập mượt giữa **Linux ↔ Windows**. |
| **AI-Ready (MCP Server & Diagnostics)** | Điều khiển trọn bộ tính năng trực tiếp từ **Antigravity, Claude Code, Codex** qua **Stdio (`--mcp`)** hoặc **Streamable HTTP (`/mcp`)**, kèm endpoint chẩn đoán `/api/diagnostics` tự động che mọi mật khẩu proxy & auth token. |

---

## 2. Cài đặt & Khởi chạy nhanh / Installation & Quick Start

### Trên Windows (10 / 11)

#### Cách 1: Dùng bản phát hành sẵn (Khuyên dùng)
1. Tải `camoufox-manager-windows-x86_64.exe` tại mục **[GitHub Releases](https://github.com/vanluanp1/camoufox-manager/releases)**.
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

---

### Trên Linux (CachyOS / Arch / Ubuntu / Debian)

#### 1. Build và chạy nhanh
```bash
git clone https://github.com/vanluanp1/camoufox-manager.git
cd camoufox-manager
./run.sh
```
> **Lưu ý trên Ubuntu / Debian:** Cài trước các thư viện đồ họa cần cho `eframe`/`winit`/`glow`:
> ```bash
> sudo apt-get update && sudo apt-get install -y \
>   libxkbcommon-dev libwayland-dev libgl1-mesa-dev libegl1-mesa-dev \
>   libx11-dev libxcursor-dev libxrandr-dev libxi-dev
> ```

#### 2. Cài shortcut & biểu tượng vào Menu ứng dụng (KDE Plasma / Start Menu)
```bash
./scripts/install-desktop.sh
```
Script sẽ cài biểu tượng `assets/icon-{64,256,512}.png` vào `~/.local/share/icons/hicolor/` và tạo `~/.local/share/applications/camoufox-manager.desktop` (có đủ `Exec=`, `TryExec=`, `Path=`, `StartupWMClass=camoufox-manager`) để ghim lên Taskbar/KRunner mà luôn nhận đúng thư mục `data/` của ứng dụng.

#### 3. Công cụ xếp cửa sổ tùy chọn trên Linux
| Môi trường Desktop (DE) | Công cụ cần có |
| :--- | :--- |
| **KDE Plasma (Wayland)** | `sudo pacman -S kdotool` |
| **Hyprland** | Có sẵn `hyprctl` |
| **Sway** | Có sẵn `swaymsg` |
| **X11 (XFCE / i3 / Openbox / ...)** | `sudo pacman -S wmctrl xdotool` (hoặc `apt install wmctrl xdotool`) |
| **GNOME Wayland** | Mutter chặn ứng dụng ngoài di chuyển cửa sổ (ứng dụng sẽ hiển thị cảnh báo rõ ràng). |

---

## 3. Hướng dẫn sử dụng ứng dụng / User Guide

Khi mở ứng dụng lần đầu, làm theo **3 bước khởi động nhanh**:
1. Vào tab **Browser Cores** → nhấn **Kiểm tra cập nhật** rồi **Cài đặt / Cập nhật** để tải nhân **Camoucat** và/hoặc **fingerprint-chromium** (nếu máy bạn đã có cache Camoucat hệ thống, ứng dụng sẽ tự nhận diện ngay khi khởi động).
2. *(Tùy chọn)* Vào tab **Proxies** → dán danh sách proxy và nhấn **+ Thêm Proxy**, sau đó bấm **Check tất cả** để lấy Exit IP, độ trễ và GeoIP/múi giờ.
3. Vào tab **Profiles** → nhấn **+ Tạo Profile** → chọn Engine, HĐH mục tiêu, Proxy → nhấn **Lưu** rồi bấm **Mở**.

> Bạn cũng có thể bấm nút **Mở Web UI** ở góc dưới thanh bên trái để quản lý song song qua trình duyệt tại `http://127.0.0.1:<port>`.

---

### 3.1. Quản lý Profiles
* **Tạo / Chỉnh sửa Profile:**
  * **Engine:** Chọn `Camoucat` (Firefox) hoặc `Chromium` (`fingerprint-chromium`).
  * **HĐH giả lập (`OS Target`):** `Windows`, `macOS`, hoặc `Linux`. Khi đổi HĐH, ứng dụng tự đồng bộ lại bộ Fingerprint khớp nền tảng (User-Agent, `navigator.platform`, WebGL, danh sách font, kích thước màn hình).
  * **Chính sách nhân (`Core Policy`):**
    * `Auto`: Tự dùng nhân Active mới nhất và tự cập nhật số phiên bản UA khi nâng cấp nhân (**Smart UA Sync**).
    * `Pin`: Cố định vào một phiên bản nhân cụ thể, không bao giờ tự thay đổi UA hay nhân.
  * **Randomize Fingerprint:** Tạo bộ định danh mới bất kỳ lúc nào hoặc chỉnh tay JSON cấu hình nâng cao.
  * **Chế độ Debug (`enable_debug`):** Mặc định **TẮT** để đảm bảo profile chạy sạch không mở cổng debug (ADR-0002). Chỉ bật khi cần dùng cho **Action Synchronizer** hoặc tự động hóa.
* **Thao tác nhanh & hàng loạt:**
  * Tìm kiếm theo tên, ghi chú, thẻ (`#tag`), nhóm, proxy; lọc theo Engine & Nhóm.
  * Tích chọn nhiều profile để **Mở / Đóng / Gán Proxy / Gán Nhóm / Xóa** hàng loạt.
  * Nút **Cookie** trên mỗi dòng cho phép **Export / Import Cookies JSON** (hỗ trợ cả mảng `[...]` và `{ "cookies": [...] }`).
  * Thanh **Xếp lưới nhanh (`Auto`, `2×2`, `3×2`, `4×2`)** sắp xếp ngay toàn bộ cửa sổ đang chạy.
* **Đóng trình duyệt an toàn:** Khi bấm **Đóng**, ứng dụng gửi tín hiệu đóng êm (`WM_CLOSE` trên Windows / `SIGTERM` trên Linux) để trình duyệt kịp ghi cookie & SQLite WAL trước khi thu hồi toàn bộ tiến trình con bằng **Win32 Job Object** (Windows) hoặc **Process Group** (Linux), tránh hoàn toàn tiến trình rác (zombie).

---

### 3.2. Quản lý Proxies & Local Proxy Relay
* **Định dạng nhập hỗ trợ (đơn lẻ hoặc dán nhiều dòng, tự bỏ dòng trống, bỏ comment `#` và tự lọc trùng):**
  ```text
  103.120.10.5:8080
  103.120.10.5:8080:myuser:mypass
  myuser:mypass@103.120.10.5:8080
  http://myuser:mypass@proxy.example.com:8080
  https://proxy.example.com:443
  socks5://myuser:mypass@45.77.12.34:1080
  socks5h://[::1]:1080
  ```
* **Kiểm tra Proxy & GeoIP tự động:** Bấm **Check tất cả** hoặc **Check đã chọn** để kiểm tra đồng thời tới 16 proxy, ghi nhận trạng thái (`Live` / `Dead`), độ trễ (ms), Exit IP, quốc gia/thành phố/múi giờ (dùng file `.mmdb` cục bộ nếu có). Với các profile đang dừng gắn proxy Live, ứng dụng tự đồng bộ múi giờ & tọa độ GeoIP vào Fingerprint.
* **Cơ chế Local Proxy Relay & Đổi Proxy nóng (Hot-Swap):**
  * Trình duyệt chỉ kết nối tới `127.0.0.1:<ephemeral_port>` không cần mật khẩu; mọi xác thực upstream do `camoufox-manager` xử lý trong bộ nhớ.
  * Khi bạn đổi hoặc gỡ proxy của một profile **đang chạy**, relay tự chuyển hướng kết nối mới ngay lập tức mà **không cần khởi động lại trình duyệt**.

---

### 3.3. Sync & Xếp lưới cửa sổ (Window Tiler & Action Synchronizer)
* **Tự sắp xếp cửa sổ (Window Tiler):**
  * Chọn màn hình đích (hỗ trợ đa màn hình), chọn bố cục nhanh (`Auto`, `2×2`, `3×2`, `4×2`) hoặc nhập số cột, số hàng, khoảng cách `Gap (px)`.
  * Chọn danh sách profile đang chạy (để trống = xếp tất cả) rồi bấm **Xếp lưới ngay**.
* **Đồng bộ thao tác (Action Synchronizer):**
  1. Mở rộng mục **Mở nhanh profile với Debug Port (Opt-in)** để khởi chạy các profile cần đồng bộ với cờ debug cục bộ.
  2. Chọn 1 **Master** (cửa sổ bạn thao tác trực tiếp) và tích chọn 1 hoặc nhiều **Slaves**.
  3. Chỉnh **Random Jitter** (mặc định `Min 50ms`, `Max 250ms`, `Click ±3px`) để mỗi cửa sổ Slave nhận thao tác với độ trễ và lệch pixel ngẫu nhiên tự nhiên.
  4. Nhấn **Bắt đầu Sync**. Bạn có thể dùng thêm thanh **Broadcast nhanh** (`Mở URL`, `Tải lại`, `Quay lại`, `Tiến tới`) gửi lệnh đồng loạt tới toàn bộ Slaves.

---

### 3.4. Quản lý Browser Cores & Smart UA Sync
* Bấm **Kiểm tra cập nhật (Check Updates)** để truy vấn bản phát hành mới nhất của `daijro/camoucat` và `adryfish/fingerprint-chromium` từ GitHub (có cache `ETag` tránh hết quota).
* Bấm **Cài đặt / Cập nhật** (để trống ô phiên bản để lấy bản mới nhất, hoặc nhập rõ tag phiên bản). Thanh tiến trình hiển thị trực tiếp các bước: *Tải xuống → Xác thực SHA-256 → Giải nén → Kích hoạt*.
* Tích chọn **Smart UA Sync** khi kích hoạt một phiên bản để đồng bộ phiên bản trình duyệt cho toàn bộ profile `Core Policy = Auto` (profile `Pin` được giữ nguyên).
* Có thể giữ song song nhiều phiên bản để rollback tức thì; phiên bản đang kích hoạt hoặc đang có profile chạy sẽ được bảo vệ khỏi thao tác xóa nhầm.

---

### 3.5. Backup, Restore & Chuyển máy (Linux ↔ Windows)
* **Tạo bản sao lưu (Create Backup):**
  * Đóng tất cả profile cần sao lưu trước khi chạy.
  * Chọn chế độ **Full Backup** (toàn bộ DB SQLite bằng `VACUUM INTO` + toàn bộ profile + proxy + cài đặt) hoặc **Profiles đã chọn** (`Selected`).
  * Khuyên bật **Bỏ qua Cache** (giảm 70–90% dung lượng, vẫn giữ nguyên cookies, đăng nhập, LocalStorage, IndexedDB, extensions, bookmarks).
  * Bật **Xuất Cross-OS Cookies** nếu dự định chuyển sang hệ điều hành khác.
  * Nhập **Mật khẩu mã hóa** để xuất tệp `.cfbak` (mã hóa **Argon2id + AES-256-GCM**); để trống sẽ xuất tệp `.zip`.
* **Khôi phục (Restore):**
  * Chỉ cần chép tệp `.zip` / `.cfbak` vào thư mục `data/backups/`, ứng dụng tự nhận diện ngay khi bấm **Làm mới**.
  * **`Merge` (An toàn mặc định):** Gộp thêm profile/proxy từ bản backup, tự sinh UUID mới nếu trùng ID để **không bao giờ ghi đè** profile đang có.
  * **`Full`:** Tự tạo bản dự phòng `pre-restore-*.db` trước khi khôi phục toàn bộ DB & profile, đồng thời tự bảo toàn/quét lại các Browser Core có sẵn trên máy đích.

| Tình huống di chuyển | Cách làm khuyên dùng |
| :--- | :--- |
| **Cùng HĐH** (Windows ↔ Windows hoặc Linux ↔ Linux) | Đóng hết profile rồi copy nguyên thư mục `data/`. Toàn bộ đường dẫn trong SQLite đều là đường dẫn tương đối. |
| **Khác HĐH** (Linux ↔ Windows) | Tạo Backup có tích **Cross-OS Cookies** (do Chromium mã hóa `Default/Cookies` theo DPAPI của Windows khác với Keyring của Linux), rồi chép file backup sang `data/backups/` của máy đích và chọn **Khôi phục**. |

---

### 3.6. MCP, REST API & Chẩn đoán hệ thống

Tab **MCP, API & Diagnostics** cung cấp sẵn nút copy cấu hình cho **Antigravity, Claude Code, Codex**:

#### Kết nối AI Agent qua MCP — Stdio Mode (Khuyên dùng cho Agent local)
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

#### Kết nối AI Agent qua MCP — Streamable HTTP Mode
Lấy Bearer Token từ giao diện tab MCP hoặc đọc trực tiếp tại `data/auth.token`:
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

#### Các nhóm công cụ MCP hỗ trợ (18 tools)
* **Profiles:** `list_profiles`, `create_profile`, `update_profile`, `delete_profile` *(yêu cầu `confirm: true`)*, `launch_profile`, `stop_profile`
* **Window & Sync:** `arrange_windows`, `start_sync`, `stop_sync`, `sync_navigate`
* **Proxies:** `list_proxies`, `add_proxy`, `check_proxy`
* **Cores:** `core_status`, `update_core`
* **Backup & Diagnostics:** `create_backup`, `restore_backup` *(yêu cầu `confirm: true`)*, `get_diagnostics`

#### Cài đặt hệ thống & Chẩn đoán
* Chỉnh các giá trị mặc định cho Auto-Update Core, Auto-Backup định kỳ (và số bản giữ lại), Bind Port, lưới cửa sổ mặc định và Random Jitter mặc định.
* Bấm **Copy Diagnostics cho AI** để sao chép ảnh chụp JSON gồm OS/DE, các nhân đang kích hoạt, profile đang chạy, relay đang hoạt động và 100 dòng nhật ký mới nhất đã tự che mọi bí mật.

---

## 4. Tùy chọn dòng lệnh (CLI) & Biến môi trường

### Tham số CLI
| Tham số | Mô tả |
| :--- | :--- |
| *(mặc định, không cờ)* | Mở **Native Desktop GUI** + chạy nền Local API, Web UI & HTTP `/mcp` (tự fallback cổng nếu `8765` bận). |
| `--headless` / `--server-only` | Chỉ chạy Local HTTP Server (Web UI + REST API + `/mcp`), không mở cửa sổ Desktop. |
| `--mcp` | Chạy chế độ **MCP Stdio** JSON-RPC 2.0 thuần (`stdout` sạch hoàn toàn, log chỉ ghi ra `stderr` & tệp). |
| `--port <PORT>` / `-p <PORT>` | Chỉ định cố định cổng lắng nghe trên `127.0.0.1` (báo lỗi nếu cổng bận). |
| `--data-dir <PATH>` | Tùy chỉnh thư mục dữ liệu portable (mặc định là `./data` neo theo vị trí file thực thi). |
| `--no-auto-update` | Bỏ qua bước kiểm tra bản cập nhật Browser Core lúc khởi động. |

### Biến môi trường tùy chọn
| Biến môi trường | Tác dụng |
| :--- | :--- |
| `CAMOUFOX_DATA_DIR` | Ghi đè đường dẫn thư mục `data/` (ưu tiên sau `--data-dir`). |
| `CAMOUFOX_GEOIP_PATH` | Đường dẫn trực tiếp tới tệp MaxMind `.mmdb` cho tra cứu GeoIP offline. |
| `GITHUB_TOKEN` | Personal Access Token GitHub giúp nâng hạn mức kiểm tra/tải Core từ 60 lên 5.000 lượt/giờ. |
| `RUST_LOG` | Tùy chỉnh mức log `tracing` (mặc định `camoufox_manager=info,tower_http=info,warn`). |

---

## 5. Cấu trúc thư mục dữ liệu Portable (`data/`) & Bảo mật

```text
data/
├── manager.db          # SQLite (WAL mode) — chỉ lưu đường dẫn tương đối
├── auth.token          # Bearer Token ngẫu nhiên 256-bit (0600 trên Linux)
├── profiles/<id>/      # Dữ liệu tách biệt từng profile trình duyệt
├── cores/
│   ├── camoucat/<ver>/ # Các phiên bản nhân Camoucat đã cài
│   └── chromium/<ver>/ # Các phiên bản nhân fingerprint-chromium đã cài
├── backups/            # Kho lưu trữ .zip / .cfbak & pre-restore-*.db
├── geoip/              # Đặt tệp .mmdb tại đây để tra cứu GeoIP offline
└── logs/app.jsonl.*    # Nhật ký JSON xoay vòng hàng ngày (đã redact secret)
```

**Mô hình bảo mật cục bộ:**
* Mọi cổng lắng nghe (Web API, Proxy Relay, Debug Port Opt-in) chỉ bind trên loopback **`127.0.0.1`**.
* Middleware kiểm tra tiêu đề **`Host`** và **`Origin`** chống tấn công DNS Rebinding / CSRF từ trang web ngoài.
* Mọi endpoint `/api/*` và `/mcp` đều yêu cầu `Authorization: Bearer <token>` khớp `data/auth.token`.
* Thao tác phá hủy qua MCP (`delete_profile`, `restore_backup`) bắt buộc truyền tường minh `confirm: true`.
* Toàn bộ log và `/api/diagnostics` tự động che mật khẩu proxy (`user:pass@`), header `Authorization`, và auth token.

---

## 6. Xử lý sự cố nhanh / Quick Troubleshooting

| Triệu chứng | Cách xử lý nhanh |
| :--- | :--- |
| **Không mở được profile vì thiếu Browser Core** | Vào tab **Browser Cores** → nhấn **Kiểm tra cập nhật** → **Cài đặt / Cập nhật** nhân `Camoucat` hoặc `Chromium`. |
| **Kiểm tra cập nhật báo HTTP `403 API rate limit exceeded`** | GitHub giới hạn 60 req/giờ cho IP chưa đăng nhập. Đặt biến môi trường `GITHUB_TOKEN` rồi mở lại app. |
| **Profile không xuất hiện trong danh sách Sync** | Launch thường không mở debug port (chống lộ dấu vết). Dùng mục **Mở nhanh profile với Debug Port (Opt-in)** trong tab **Sync & Tiler**. |
| **Mất đăng nhập Chromium sau khi copy tay `data/` giữa Linux ↔ Windows** | Dùng **Backup & Restore** có tích chọn **Cross-OS Cookies** hoặc Export/Import **Cookies JSON** trên từng profile. |
| **Xếp cửa sổ trên Linux không hoạt động** | Cài `kdotool` (KDE Wayland) hoặc `wmctrl` + `xdotool` (X11). GNOME Wayland không cho ứng dụng ngoài di chuyển cửa sổ. |
| **Cần gửi lỗi cho AI hoặc người bảo trì kiểm tra** | Vào tab **MCP, API & Diagnostics** → nhấn **Copy Diagnostics cho AI** (hoặc đọc `data/logs/app.jsonl.*`). |

Xem đầy đủ bảng chẩn đoán chuyên sâu tại [docs/TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md).

---

## 7. Tài liệu kỹ thuật & Phát triển / Developer Docs

* **[ARCHITECTURE.md](ARCHITECTURE.md):** Sơ đồ hệ thống, ranh giới trait (`BrowserEngine`, `WindowTiler`, `SyncTransport`, `ProxyRelay`), vòng đời Launch / Proxy / Backup / Core Update & SQLite schema.
* **[AGENTS.md](AGENTS.md):** Bản đồ mã nguồn, các bất biến kiến trúc bắt buộc và hướng dẫn bảo trì dành cho AI Agent.
* **[.agent/rules/rust-conventions.md](.agent/rules/rust-conventions.md):** Quy chuẩn code Rust & `eframe`/`egui` (cấm `println!`, `thiserror`, async safety, kiểm tra glyph Noto Sans).
* **[docs/PROTOCOL_NOTES.md](docs/PROTOCOL_NOTES.md):** Chi tiết `CAMOU_CONFIG_*`/`CAMOU_PREFS_*`, cờ `fingerprint-chromium`, CDP không `Runtime.enable`, W3C WebDriver BiDi, Smart UA Sync và danh sách loại trừ Cache.
* **[docs/TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md):** Playbook xử lý sự cố theo triệu chứng → nguyên nhân → lệnh khắc phục.
* **Architecture Decision Records (ADRs):**
  * [ADR-0001: Local Proxy Relay](docs/adr/0001-local-proxy-relay.md)
  * [ADR-0002: Opt-In Debug Port & No `Runtime.enable`](docs/adr/0002-opt-in-debug-port.md)
  * [ADR-0003: Cross-OS Cookie Portability](docs/adr/0003-cross-os-cookie-portability.md)
  * [ADR-0004: Native GUI & Wayland VSync](docs/adr/0004-native-gui-and-wayland-vsync.md)
* **[CHANGELOG.md](CHANGELOG.md):** Nhật ký phiên bản, DB migrations và tương thích nhân trình duyệt.

### Quality Gate cho Contributor
```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings -D clippy::print_stdout
cargo test
```

---

## Giấy phép / License

Phát hành theo giấy phép **MIT License**.
