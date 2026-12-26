# ADR-0003: Cross-OS Cookie Portability Bundle & Relative-Path Storage

* **Status:** Accepted
* **Date:** 2026-12-21
* **Applies to:** `src/backup.rs`, `src/db.rs`, `migrations/0001_init.sql`

## Context

Users run `camoufox-manager` across both **Linux (CachyOS/Arch/Ubuntu)** and **Windows (10/11)** and need to migrate or share profiles between machines without losing active sessions:
1. **Path Breakage:** Storing absolute host paths (e.g., `/home/goodwin/...` or `C:\Users\...`) in SQLite breaks profile loading whenever `data/` is moved to another directory or OS.
2. **Chromium OS-Bound Cookie Encryption:** Chromium encrypts `Default/Cookies` (and `Login Data`) using a key protected by the host operating system's secret store — **DPAPI** (`CryptProtectData` / App-Bound Encryption) on Windows vs **KWallet / GNOME Keyring / fallback secret** on Linux. Copying a Chromium `user_data_dir` raw from Linux to Windows (or vice versa) preserves settings and history, but Chromium silently fails to decrypt the cookies and logs the user out of every site.
3. **Unsafe Hot Backups & Weak Encryption:** Copying an open SQLite WAL database directly (`cp manager.db`) risks losing uncommitted `-wal` pages or corrupting the snapshot, and legacy ZipCrypto offers negligible security for session cookies and proxy credentials.

## Decision

1. **Strict Relative Paths in SQLite:** All persisted paths (`profiles.user_data_rel_path`, `core_versions.rel_path`, `backup_history.filename`) are stored relative to `data/` using `/` separators. Same-OS migration works by simply copying the `data/` folder.
2. **Cross-OS Portability Bundle (`cross_os_cookies: true`):**
   * Backup requires target profiles to be stopped and snapshots SQLite atomically via **`VACUUM INTO`**.
   * Writes a `manifest.json` recording `schema_version`, `source_os` (`linux` | `windows`), `created_at`, and included profiles.
   * When `cross_os_cookies` is enabled, exports per-profile decrypted `cookies/<profile_id>.json` inside the archive (while excluding bloated engine cache directories if `exclude_cache: true`).
   * On restore, if `manifest.source_os != current_os`, `camoufox-manager` uses the bundled `cookies/<profile_id>.json` files to re-inject cookies into the destination OS's native Chromium cookie store so logins survive Linux ↔ Windows migration.
3. **Strong Archive Encryption:** Optional password protection uses **Argon2id** key derivation + **AES-256-GCM** authenticated encryption (`.cfbak` with `CFBK01` header, never ZipCrypto).

## Consequences

* **Positive:** Zero-friction portable `data/` directory on same-OS moves; reliable session preservation on Linux ↔ Windows transfers; crash-safe SQLite backups; 70–90% smaller archives with cache filtering; strong authenticated encryption for sensitive profiles.
* **Negative / Trade-offs:** Cross-OS export/import requires profiles to be stopped (or briefly initialized via local cookie extraction/injection) and adds a per-profile `cookies/<profile_id>.json` conversion step when switching OSes.

## Do NOT Revert

* **Do NOT** store absolute filesystem paths in SQLite tables.
* **Do NOT** replace SQLite `VACUUM INTO` with raw file copying of `manager.db`.
* **Do NOT** downgrade backup encryption to ZipCrypto or omit `manifest.json` (`source_os`).
