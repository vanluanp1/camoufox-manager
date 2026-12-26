# camoufox-manager

**Trình quản lý Profile Antidetect Dual-Engine bằng Rust thuần — 1 file chạy duy nhất cho Linux & Windows.**
**Pure-Rust Single-Binary Dual-Engine Antidetect Profile Manager for Linux & Windows.**

* **Native Desktop GUI (Pure Rust `eframe`/`egui`):** Mở trực tiếp thành ứng dụng desktop độc lập trên Linux & Windows với giao diện Dark Mode, font tiếng Việt Noto Sans nhúng sẵn, icon khiên cáo tùy chỉnh (và vẫn hỗ trợ Web Dashboard tại `http://127.0.0.1:8765` hoặc `--headless`).
* **Dual-Engine:** Chạy song song **Camoucat** (Camoufox / Firefox) và **`adryfish/fingerprint-chromium`** (Chrome) — không cần Python hay Node.js.
* **Built-in Local Proxy Relay:** Tự xử lý proxy có `user:pass` (HTTP CONNECT & SOCKS5 RFC 1929), đổi proxy nóng không cần tắt trình duyệt, chống rò rỉ DNS & WebRTC.
* **Window Tiler & Opt-In Action Synchronizer:** Xếp lưới cửa sổ đa màn hình (Windows Win32 Job Object + Linux Hyprland / KDE Plasma / Sway / X11) và đồng bộ thao tác an toàn (không bật debug port mặc định, không gọi `Runtime.enable`, có Random Jitter).
* **Cross-OS Backup & Core Auto-Update:** Sao lưu SQLite `VACUUM INTO`, lọc cache nhẹ hơn 70–90%, mã hóa AES-256-GCM + Argon2id (`.cfbak`), xuất `cookies/<profile_id>.json` chuyển đổi mượt Linux ↔ Windows, tự động cập nhật nhân kèm Smart UA Sync.
* **AI-Ready (MCP Server + Self-Diagnostics):** Điều khiển trực tiếp từ Antigravity / Claude Code / Codex qua Stdio (`--mcp`) hoặc Streamable HTTP (`/mcp`), kèm `GET /api/diagnostics` và bộ tài liệu chuẩn hóa cho AI bảo trì.

---

## Quick Start — Linux (CachyOS / Arch / Ubuntu)

### 1. Chạy nhanh Native Desktop App / Build & Run
```bash
git clone <repo-url> camoufox-manager
cd camoufox-manager
./run.sh
```
Ứng dụng sẽ mở thẳng cửa sổ **Native Desktop GUI** (đồng thời chạy Local API + Web Dashboard nền tại `http://127.0.0.1:8765`). Nếu cổng `8765` đang bận ở chế độ GUI mặc định (không truyền `--port`), app tự động fallback sang `8766..8785` (hoặc `:0`) kèm thông báo toast để cửa sổ luôn mở mượt.

Các chế độ CLI / CLI Modes:
```bash
./run.sh                                 # Mặc định: mở Native Desktop GUI (+ Local API nền)
./run.sh --headless --port 8765          # Chế độ Server-only (chỉ chạy Web UI + REST API + HTTP MCP, không mở cửa sổ)
./run.sh --mcp                           # Chế độ MCP Stdio (JSON-RPC 2.0 sạch hoàn toàn trên stdout)
./run.sh --rebuild                       # Biên dịch lại bản release sau khi cập nhật mã nguồn
./run.sh --data-dir ./data               # Tùy chỉnh thư mục dữ liệu portable
```

### 2. Cài shortcut & Icon vào Menu ứng dụng Linux (CachyOS / KDE Plasma)
```bash
./scripts/install-desktop.sh
```
Script sẽ cài bộ icon `assets/icon-{64,256,512}.png` vào `~/.local/share/icons/hicolor/` và tạo shortcut `~/.local/share/applications/camoufox-manager.desktop` (gồm đầy đủ `Exec=`, `TryExec=`, `Path=`, `StartupWMClass=camoufox-manager`) để mở **Camoufox Manager** trực tiếp từ Start Menu / KRunner / Pin lên Taskbar KDE mà luôn trỏ đúng thư mục `data/` của repo (không tạo nhầm `~/data/`).

> **Lưu ý build từ nguồn trên Ubuntu/Debian:** Cài thư viện đồ họa cho `eframe`/`winit`/`glow`:
> `sudo apt-get install -y libxkbcommon-dev libwayland-dev libgl1-mesa-dev libegl1-mesa-dev libx11-dev libxcursor-dev libxrandr-dev libxi-dev`

### 3. Công cụ xếp cửa sổ tùy chọn trên Linux / Optional Window Tiling Helpers
Cài công cụ tương ứng với Desktop Environment của bạn (ví dụ trên CachyOS / Arch):
* **KDE Plasma (Wayland):** `sudo pacman -S kdotool`
* **Hyprland:** có sẵn `hyprctl`
* **Sway:** có sẵn `swaymsg`
* **X11 (XFCE / i3 / Openbox...):** `sudo pacman -S wmctrl xdotool`
* **GNOME Wayland:** Mutter không cho app ngoài di chuyển cửa sổ (Dashboard sẽ hiện cảnh báo rõ ràng).

---

## Quick Start — Windows (10 / 11)

### Cách 1: Dùng file phát hành sẵn (Prebuilt Binary)
1. Tải `camoufox-manager-windows-x86_64.exe` từ mục **GitHub Releases** (đã nhúng sẵn icon ứng dụng qua `build.rs`/`winresource`).
2. Đặt vào một thư mục riêng (ví dụ `D:\camoufox-manager\`) và nhấp đúp mở trực tiếp — cửa sổ **Native Desktop GUI** sẽ hiện ra ngay (hoặc chạy với `--headless` nếu muốn dùng qua trình duyệt tại `http://127.0.0.1:8765`).
   ```powershell
   .\camoufox-manager-windows-x86_64.exe
   # Hoặc chế độ server-only:
   .\camoufox-manager-windows-x86_64.exe --headless
   ```
3. Mọi dữ liệu sẽ tự tạo gọn trong thư mục `data\` cùng cấp.

### Cách 2: Tự build từ mã nguồn (Requires Rust stable + MSVC)
```powershell
cargo build --release
.\target\release\camoufox-manager.exe
```

---

## Kết nối AI Agent qua MCP / Connecting AI Agents (MCP)

Dashboard có sẵn tab **MCP, API & Diagnostics** với nút copy JSON cấu hình cho **Antigravity, Claude Code, Codex**.

### Stdio Mode (Khuyên dùng cho Agent chạy local)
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

### Streamable HTTP Mode (Kết nối vào Server đang chạy)
Token xác thực được tự sinh tại `data/auth.token`:
```json
{
  "mcpServers": {
    "camoufox-manager": {
      "url": "http://127.0.0.1:8765/mcp",
      "headers": {
        "Authorization": "Bearer <TOKEN_FROM_data/auth.token>"
      }
    }
  }
}
```

> **Bảo mật / Security:** Server chỉ bind `127.0.0.1`, kiểm tra `Host`/`Origin` chống DNS Rebinding, yêu cầu Bearer Token cho mọi REST/MCP HTTP call, và bắt buộc `confirm: true` cho thao tác phá hủy (`delete_profile`, `restore_backup`).

---

## Di chuyển dữ liệu (Portable & Cross-OS Linux ↔ Windows)

* **Cùng HĐH (Linux ↔ Linux hoặc Windows ↔ Windows):** Dừng tất cả profile rồi copy nguyên thư mục `data/`. Mọi đường dẫn trong `data/manager.db` đều là đường dẫn tương đối.
* **Khác HĐH (Linux ↔ Windows):** Dùng tính năng **Backup & Restore** và tích chọn **`Cross-OS Cookies Bundle`** để đóng gói kèm `cookies/<profile_id>.json` đã giải mã (vượt giới hạn mã hóa DPAPI của Windows vs Keyring của Linux).

---

## Tài liệu kỹ thuật & Phát triển / Developer & AI Maintainer Docs

* **[AGENTS.md](AGENTS.md):** Bản đồ nhanh, lệnh lint/test bắt buộc và các bất biến kiến trúc cho AI Agent.
* **[ARCHITECTURE.md](ARCHITECTURE.md):** Sơ đồ hệ thống, trait boundaries, vòng đời Launch / Proxy Relay / Backup / Auto-Update / DB Schema.
* **[.agent/rules/rust-conventions.md](.agent/rules/rust-conventions.md):** Quy chuẩn code Rust bắt buộc (cấm `println!`, `thiserror`, async safety, secret redaction).
* **[docs/PROTOCOL_NOTES.md](docs/PROTOCOL_NOTES.md):** Chi tiết `CAMOU_CONFIG_*`/`CAMOU_PREFS_*`, flags `fingerprint-chromium`, BiDi/CDP, Smart UA Sync, danh sách loại trừ Cache.
* **[docs/TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md):** Bảng xử lý sự cố Triệu chứng → Nguyên nhân → Lệnh kiểm tra / Khắc phục.
* **ADRs:** [0001 Local Proxy Relay](docs/adr/0001-local-proxy-relay.md) · [0002 Opt-in Debug Port](docs/adr/0002-opt-in-debug-port.md) · [0003 Cross-OS Cookie Portability](docs/adr/0003-cross-os-cookie-portability.md) · [0004 Native GUI & Wayland VSync](docs/adr/0004-native-gui-and-wayland-vsync.md)
* **[CHANGELOG.md](CHANGELOG.md):** Nhật ký phiên bản, DB migrations và tương thích nhân trình duyệt.

### Quality Gate cho Contributor
```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings -D clippy::print_stdout
cargo test
```
