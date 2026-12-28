use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Cursor, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use argon2::{Algorithm, Argon2, Params, Version};
use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use rand::rngs::OsRng;
use rand::RngCore;
use rusqlite::{params, Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;
use walkdir::WalkDir;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::config::{AppPaths, AppState};
use crate::db::{Database, FullRestorePlan};
use crate::error::{AppError, AppResult};
use crate::models::{
    now_rfc3339, BackupInfo, BackupManifest, BackupMode, CookieItem, CreateBackupReq, EngineType,
    OsTarget, Profile, Proxy, RestoreBackupReq, RestoreMode,
};

/// Current backup archive manifest schema version.
pub const BACKUP_SCHEMA_VERSION: u32 = 1;

/// Magic header prefix for Argon2id + AES-256-GCM encrypted `.cfbak` archives.
pub const CFBAK_MAGIC: &[u8; 6] = b"CFBK01";

const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;
const CFBAK_HEADER_LEN: usize = CFBAK_MAGIC.len() + SALT_LEN + NONCE_LEN;
const GCM_TAG_LEN: usize = 16;

// OWASP interactive Argon2id parameters: 19 MiB RAM, 2 iterations, 1 lane, 32-byte AES-256 key.
const ARGON2_MEMORY_KIB: u32 = 19 * 1024;
const ARGON2_ITERATIONS: u32 = 2;
const ARGON2_PARALLELISM: u32 = 1;
const AES256_KEY_LEN: usize = 32;

/// Maximum number of entries permitted in a single backup ZIP archive.
pub const MAX_BACKUP_ARCHIVE_ENTRIES: usize = 100_000;

/// Maximum decompressed byte size for JSON metadata entries (`manifest.json`, `profiles_export.json`, `cookies/*.json`).
pub const MAX_BACKUP_METADATA_BYTES: u64 = 16 * 1024 * 1024;

/// Maximum cumulative decompressed bytes allowed across a single restore operation (zip-bomb defense).
pub const MAX_BACKUP_EXTRACTED_BYTES: u64 = 4 * 1024 * 1024 * 1024;

const PORTABLE_CHROMIUM_COOKIES_FILE: &str = "camou_cookies_portable.json";
const AUTO_BACKUP_PREFIX: &str = "auto-backup-";
const LAST_AUTO_BACKUP_SETTING_KEY: &str = "last_auto_backup_at";
const AUTO_BACKUP_INTERVAL_SECS: i64 = 24 * 60 * 60;
const AUTO_BACKUP_POLL_SECS: u64 = 3600;

/// Serializable bundle written to `profiles_export.json` inside backup archives.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfilesExportBundle {
    pub profiles: Vec<Profile>,
    pub proxies: Vec<Proxy>,
}

/// Chromium cache directory names excluded when `exclude_cache == true`.
const CHROMIUM_CACHE_DIR_NAMES: &[&str] = &[
    "Cache",
    "Code Cache",
    "GPUCache",
    "GrShaderCache",
    "ShaderCache",
    "DawnCache",
    "DawnGraphiteCache",
    "DawnWebGPUCache",
    "GraphiteDawnCache",
    "Crashpad",
    "BrowserMetrics",
    "component_crx_cache",
    "extensions_crx_cache",
    "OptimizationGuidePredictionModels",
    "Safe Browsing",
];

/// Chromium multi-segment cache subpaths excluded when `exclude_cache == true`.
const CHROMIUM_CACHE_SUBPATHS: &[&str] =
    &["Service Worker/CacheStorage", "Service Worker/ScriptCache"];

/// Camoucat (Firefox) cache directory names excluded when `exclude_cache == true`.
const CAMOUCAT_CACHE_DIR_NAMES: &[&str] = &[
    "cache2",
    "startupCache",
    "shader-cache",
    "OfflineCache",
    "thumbnails",
    "jumpListCache",
    "safebrowsing",
    "crashes",
    "minidumps",
];

/// Camoucat multi-segment cache subpaths excluded when `exclude_cache == true`.
const CAMOUCAT_CACHE_SUBPATHS: &[&str] = &["datareporting/archived"];

/// Transient lock and socket filenames ALWAYS skipped when archiving profile directories.
const LOCK_AND_SOCKET_FILES: &[&str] = &[
    "SingletonLock",
    "SingletonSocket",
    "SingletonCookie",
    "LOCK",
    "lock",
    ".parentlock",
    "parent.lock",
];

// ============================================================================
// Encryption (.cfbak: CFBK01 + Argon2id + AES-256-GCM)
// ============================================================================

/// Derive a 256-bit key from `password` and 16-byte `salt` using Argon2id.
fn derive_argon2id_key(password: &str, salt: &[u8; SALT_LEN]) -> AppResult<[u8; AES256_KEY_LEN]> {
    let params = Params::new(
        ARGON2_MEMORY_KIB,
        ARGON2_ITERATIONS,
        ARGON2_PARALLELISM,
        Some(AES256_KEY_LEN),
    )
    .map_err(|err| AppError::Internal(format!("argon2id parameter error: {err}")))?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut key = [0u8; AES256_KEY_LEN];
    argon2
        .hash_password_into(password.as_bytes(), salt, &mut key)
        .map_err(|err| AppError::Internal(format!("argon2id key derivation failed: {err}")))?;
    Ok(key)
}

/// Encrypt a ZIP payload into the authenticated `.cfbak` binary format:
/// `b"CFBK01" (6 B) || salt (16 B) || nonce (12 B) || AES-256-GCM(ciphertext + 16 B tag)`.
/// The 34-byte header is bound as AEAD associated data so header tampering is rejected.
pub fn encrypt_cfbak(plaintext: &[u8], password: &str) -> AppResult<Vec<u8>> {
    if password.is_empty() {
        return Err(AppError::BadRequest(
            "encryption password must not be empty".to_string(),
        ));
    }

    let mut salt = [0u8; SALT_LEN];
    let mut nonce_bytes = [0u8; NONCE_LEN];
    OsRng.fill_bytes(&mut salt);
    OsRng.fill_bytes(&mut nonce_bytes);

    let key_bytes = derive_argon2id_key(password, &salt)?;
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key_bytes));

    let mut header = Vec::with_capacity(CFBAK_HEADER_LEN);
    header.extend_from_slice(CFBAK_MAGIC);
    header.extend_from_slice(&salt);
    header.extend_from_slice(&nonce_bytes);

    let nonce = Nonce::from_slice(&nonce_bytes);
    let ciphertext = cipher
        .encrypt(
            nonce,
            Payload {
                msg: plaintext,
                aad: &header,
            },
        )
        .map_err(|_| AppError::Internal("AES-256-GCM encryption failed".to_string()))?;

    let mut out = Vec::with_capacity(header.len() + ciphertext.len());
    out.extend_from_slice(&header);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

/// Decrypt and authenticate a `.cfbak` archive payload.
/// Returns `AppError::Unauthorized` on wrong password, invalid header, or tampered ciphertext.
pub fn decrypt_cfbak(framed: &[u8], password: &str) -> AppResult<Vec<u8>> {
    if password.is_empty() {
        return Err(AppError::Unauthorized(
            "backup password is required to decrypt .cfbak archive".to_string(),
        ));
    }

    if framed.len() < CFBAK_HEADER_LEN + GCM_TAG_LEN || &framed[..CFBAK_MAGIC.len()] != CFBAK_MAGIC
    {
        return Err(AppError::Unauthorized(
            "invalid or corrupted encrypted backup header".to_string(),
        ));
    }

    let mut salt = [0u8; SALT_LEN];
    salt.copy_from_slice(&framed[CFBAK_MAGIC.len()..CFBAK_MAGIC.len() + SALT_LEN]);

    let nonce_start = CFBAK_MAGIC.len() + SALT_LEN;
    let nonce_bytes = &framed[nonce_start..CFBAK_HEADER_LEN];
    let header = &framed[..CFBAK_HEADER_LEN];
    let ciphertext = &framed[CFBAK_HEADER_LEN..];

    let key_bytes = derive_argon2id_key(password, &salt)?;
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key_bytes));
    let nonce = Nonce::from_slice(nonce_bytes);

    cipher
        .decrypt(
            nonce,
            Payload {
                msg: ciphertext,
                aad: header,
            },
        )
        .map_err(|_| {
            AppError::Unauthorized(
                "failed to decrypt backup: wrong password or corrupted archive".to_string(),
            )
        })
}

// ============================================================================
// Path Validation & Cache Filtering
// ============================================================================

/// Strictly validate a backup archive filename (prevents path traversal and arbitrary file access).
pub fn validate_backup_filename(filename: &str) -> AppResult<&str> {
    let trimmed = filename.trim();
    if trimmed.is_empty() {
        return Err(AppError::BadRequest(
            "backup filename must not be empty".to_string(),
        ));
    }
    if trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('\0')
        || trimmed.contains("..")
    {
        return Err(AppError::BadRequest(format!(
            "invalid backup filename (path traversal forbidden): {trimmed}"
        )));
    }

    let mut comps = Path::new(trimmed).components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(_)), None) => {}
        _ => {
            return Err(AppError::BadRequest(format!(
                "backup filename must be a plain filename: {trimmed}"
            )));
        }
    }

    let lower = trimmed.to_ascii_lowercase();
    if !lower.ends_with(".zip") && !lower.ends_with(".cfbak") {
        return Err(AppError::BadRequest(format!(
            "backup filename must end with .zip or .cfbak: {trimmed}"
        )));
    }

    Ok(trimmed)
}

/// Strictly validate a ZIP entry path against Zip Slip attacks on both Linux and Windows.
pub fn validate_zip_entry_path(entry_name: &str) -> AppResult<PathBuf> {
    if entry_name.is_empty()
        || entry_name.contains('\0')
        || entry_name.contains('\\')
        || entry_name.starts_with('/')
    {
        return Err(AppError::BadRequest(format!(
            "unsafe zip entry path rejected: {entry_name}"
        )));
    }

    // Reject Windows drive prefixes (e.g. "C:foo" or "C:/foo") even when running on Linux.
    let bytes = entry_name.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(AppError::BadRequest(format!(
            "unsafe drive prefix in zip entry rejected: {entry_name}"
        )));
    }

    let mut clean = PathBuf::new();
    for segment in entry_name.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return Err(AppError::BadRequest(format!(
                "zip slip path traversal rejected: {entry_name}"
            )));
        }
        clean.push(segment);
    }

    // Double-check normalized Path components.
    for comp in clean.components() {
        match comp {
            Component::Normal(_) => {}
            _ => {
                return Err(AppError::BadRequest(format!(
                    "unsafe zip entry component rejected: {entry_name}"
                )));
            }
        }
    }

    if clean.as_os_str().is_empty() {
        return Err(AppError::BadRequest(format!(
            "empty zip entry path rejected: {entry_name}"
        )));
    }

    Ok(clean)
}

/// Decide whether a path relative to a profile's `user_data_dir` must be skipped during backup.
/// Always skips transient lock/socket files; additionally skips engine cache dirs when `exclude_cache` is true.
pub fn should_skip_profile_entry(engine: EngineType, rel_path: &Path, exclude_cache: bool) -> bool {
    let mut parts: Vec<String> = Vec::new();
    for comp in rel_path.components() {
        if let Component::Normal(os_str) = comp {
            parts.push(os_str.to_string_lossy().into_owned());
        }
    }
    if parts.is_empty() {
        return false;
    }

    if let Some(file_name) = parts.last() {
        if LOCK_AND_SOCKET_FILES.iter().any(|lock| lock == file_name) {
            return true;
        }
    }

    if !exclude_cache {
        return false;
    }

    let normalized = parts.join("/");
    let (dir_names, subpaths) = match engine {
        EngineType::Chromium => (CHROMIUM_CACHE_DIR_NAMES, CHROMIUM_CACHE_SUBPATHS),
        EngineType::Camoucat => (CAMOUCAT_CACHE_DIR_NAMES, CAMOUCAT_CACHE_SUBPATHS),
    };

    for part in &parts {
        if dir_names.iter().any(|cache_dir| cache_dir == part) {
            return true;
        }
    }

    for sub in subpaths {
        if normalized == *sub
            || normalized.starts_with(&format!("{sub}/"))
            || normalized.contains(&format!("/{sub}/"))
            || normalized.ends_with(&format!("/{sub}"))
        {
            return true;
        }
    }

    false
}

fn rel_path_to_forward_slash(rel: &Path) -> String {
    rel.components()
        .filter_map(|c| match c {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn sha256_file_hex(path: &Path) -> AppResult<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn is_cfbak_file(path: &Path) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut magic = [0u8; CFBAK_MAGIC.len()];
    file.read_exact(&mut magic).is_ok() && &magic == CFBAK_MAGIC
}

// ============================================================================
// Backup Listing & Deletion
// ============================================================================

/// List backups by scanning `paths.backups_dir` and merging with `backup_history` DB records.
/// Unregistered `.zip` / `.cfbak` archives placed manually into `data/backups/` are also surfaced
/// so cross-OS archive transfers work out of the box.
pub async fn list_backups(state: &AppState) -> AppResult<Vec<BackupInfo>> {
    let db = state.db.clone();
    let paths = state.paths.clone();

    tokio::task::spawn_blocking(move || list_backups_blocking(&db, &paths))
        .await
        .map_err(|err| AppError::Internal(format!("list_backups task panicked: {err}")))?
}

fn list_backups_blocking(db: &Database, paths: &AppPaths) -> AppResult<Vec<BackupInfo>> {
    paths.ensure_dirs()?;

    let db_records = db.list_backups()?;
    let mut by_filename: HashMap<String, BackupInfo> = HashMap::new();
    for rec in db_records {
        by_filename.insert(rec.filename.clone(), rec);
    }

    let mut result: Vec<BackupInfo> = Vec::new();
    let entries = fs::read_dir(&paths.backups_dir)?;

    for entry_res in entries {
        let entry = match entry_res {
            Ok(e) => e,
            Err(err) => {
                tracing::warn!(error = %err, "failed reading entry in backups directory");
                continue;
            }
        };
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(filename) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        // Skip internal temp files and pre-restore SQLite safety snapshots.
        if filename.starts_with('.') || validate_backup_filename(filename).is_err() {
            continue;
        }

        let meta = match fs::metadata(&path) {
            Ok(m) => m,
            Err(err) => {
                tracing::warn!(file = %filename, error = %err, "skipping unreadable backup file");
                continue;
            }
        };
        let actual_size = meta.len();

        if let Some(mut rec) = by_filename.remove(filename) {
            rec.size_bytes = actual_size;
            result.push(rec);
        } else {
            let discovered = inspect_untracked_backup_file(&path, filename, actual_size);
            result.push(discovered);
        }
    }

    result.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| b.filename.cmp(&a.filename))
    });
    Ok(result)
}

fn inspect_untracked_backup_file(path: &Path, filename: &str, size_bytes: u64) -> BackupInfo {
    let encrypted = is_cfbak_file(path) || filename.to_ascii_lowercase().ends_with(".cfbak");
    let sha256 = sha256_file_hex(path).unwrap_or_default();
    let fallback_created = fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .map(|t| chrono::DateTime::<Utc>::from(t).to_rfc3339())
        .unwrap_or_else(now_rfc3339);

    if !encrypted {
        if let Ok(file) = File::open(path) {
            if let Ok(mut archive) = ZipArchive::new(file) {
                if archive.len() <= MAX_BACKUP_ARCHIVE_ENTRIES {
                    if let Ok(mut manifest_entry) = archive.by_name("manifest.json") {
                        if let Ok(buf) = read_entry_string_capped(
                            &mut manifest_entry,
                            "manifest.json",
                            MAX_BACKUP_METADATA_BYTES,
                        ) {
                            if let Ok(manifest) = serde_json::from_str::<BackupManifest>(&buf) {
                                return BackupInfo {
                                    id: format!("disk-{filename}"),
                                    filename: filename.to_string(),
                                    mode: manifest.mode,
                                    profile_count: manifest.profile_ids.len(),
                                    size_bytes,
                                    encrypted: false,
                                    exclude_cache: manifest.exclude_cache,
                                    cross_os_cookies: manifest.cross_os_cookies,
                                    source_os: manifest.source_os.as_str().to_string(),
                                    sha256,
                                    notes: "discovered on disk".to_string(),
                                    created_at: manifest.created_at,
                                };
                            }
                        }
                    }
                }
            }
        }
    }

    BackupInfo {
        id: format!("disk-{filename}"),
        filename: filename.to_string(),
        mode: BackupMode::Full,
        profile_count: 0,
        size_bytes,
        encrypted,
        exclude_cache: true,
        cross_os_cookies: false,
        source_os: "unknown".to_string(),
        sha256,
        notes: "discovered on disk".to_string(),
        created_at: fallback_created,
    }
}

/// Delete a backup archive from disk and `backup_history` after strictly validating `filename`.
pub async fn delete_backup(state: &AppState, filename: &str) -> AppResult<bool> {
    let validated = validate_backup_filename(filename)?.to_string();
    let db = state.db.clone();
    let paths = state.paths.clone();

    tokio::task::spawn_blocking(move || {
        let target = paths.backups_dir.join(&validated);
        let mut removed = false;
        if target.exists() {
            fs::remove_file(&target)?;
            removed = true;
        }
        let db_removed = db.delete_backup_record(&validated)?;
        Ok(removed || db_removed)
    })
    .await
    .map_err(|err| AppError::Internal(format!("delete_backup task panicked: {err}")))?
}

// ============================================================================
// Backup Creation
// ============================================================================

/// Create a consistent `.zip` or Argon2id+AES-256-GCM `.cfbak` backup archive.
/// Refuses to proceed if target profiles (or any profile in `BackupMode::Full`) are running.
pub async fn create_backup(state: &AppState, req: &CreateBackupReq) -> AppResult<BackupInfo> {
    create_backup_with_prefix(state, req, "backup").await
}

async fn create_backup_with_prefix(
    state: &AppState,
    req: &CreateBackupReq,
    filename_prefix: &str,
) -> AppResult<BackupInfo> {
    let running = state.running_profile_diags().await;

    match req.mode {
        BackupMode::Full => {
            if !running.is_empty() {
                let ids: Vec<String> = running.into_iter().map(|r| r.profile_id).collect();
                return Err(AppError::Conflict(format!(
                    "cannot create full backup while profiles are running: {}",
                    ids.join(", ")
                )));
            }
        }
        BackupMode::Selected => {
            if req.profile_ids.is_empty() {
                return Err(AppError::BadRequest(
                    "profile_ids must not be empty when backup mode is 'selected'".to_string(),
                ));
            }
            let target_set: HashSet<&str> = req.profile_ids.iter().map(String::as_str).collect();
            let active_targets: Vec<String> = running
                .into_iter()
                .filter(|r| target_set.contains(r.profile_id.as_str()))
                .map(|r| r.profile_id)
                .collect();
            if !active_targets.is_empty() {
                return Err(AppError::Conflict(format!(
                    "cannot backup running profiles: {}",
                    active_targets.join(", ")
                )));
            }
        }
    }

    let db = state.db.clone();
    let paths = state.paths.clone();
    let req_owned = req.clone();
    let prefix = filename_prefix.to_string();

    tokio::task::spawn_blocking(move || create_backup_blocking(&db, &paths, &req_owned, &prefix))
        .await
        .map_err(|err| AppError::Internal(format!("create_backup task panicked: {err}")))?
}

fn create_backup_blocking(
    db: &Database,
    paths: &AppPaths,
    req: &CreateBackupReq,
    filename_prefix: &str,
) -> AppResult<BackupInfo> {
    paths.ensure_dirs()?;

    let profiles: Vec<Profile> = match req.mode {
        BackupMode::Full => db.list_profiles(None)?,
        BackupMode::Selected => {
            let mut seen = HashSet::new();
            let mut out = Vec::with_capacity(req.profile_ids.len());
            for id in &req.profile_ids {
                if seen.insert(id.as_str()) {
                    out.push(db.get_profile_required(id)?);
                }
            }
            out
        }
    };

    let proxies: Vec<Proxy> = match req.mode {
        BackupMode::Full => db.list_proxies()?,
        BackupMode::Selected => {
            let mut proxy_ids = HashSet::new();
            for p in &profiles {
                if let Some(pid) = &p.proxy_id {
                    proxy_ids.insert(pid.clone());
                }
            }
            let mut out = Vec::with_capacity(proxy_ids.len());
            for pid in proxy_ids {
                if let Some(proxy) = db.get_proxy(&pid)? {
                    out.push(proxy);
                }
            }
            out
        }
    };

    let password = req
        .password
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty());
    let encrypted = password.is_some();

    let backup_id = Uuid::new_v4().to_string();
    let short_id = &backup_id[..8];
    let ts_slug = Utc::now().format("%Y%m%d-%H%M%S");
    let created_at = now_rfc3339();
    let ext = if encrypted { "cfbak" } else { "zip" };
    let filename = if filename_prefix == AUTO_BACKUP_PREFIX.trim_end_matches('-') {
        format!("{AUTO_BACKUP_PREFIX}{ts_slug}-{short_id}.{ext}")
    } else {
        format!(
            "{filename_prefix}-{}-{ts_slug}-{short_id}.{ext}",
            req.mode.as_str()
        )
    };

    let final_path = paths.backups_dir.join(&filename);
    let tmp_zip_path = paths.backups_dir.join(format!(".tmp-{backup_id}.zip"));
    let tmp_db_path = paths.backups_dir.join(format!(".tmp-db-{backup_id}.db"));

    let build_res = (|| -> AppResult<()> {
        let zip_file = File::create(&tmp_zip_path)?;
        let mut zip = ZipWriter::new(zip_file);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        // 1. Hot-backup SQLite DB via VACUUM INTO for Full backups (WAL-safe).
        if req.mode == BackupMode::Full {
            db.vacuum_into(&tmp_db_path)?;
            zip.start_file("db/manager.db", options)
                .map_err(AppError::internal)?;
            let mut db_reader = File::open(&tmp_db_path)?;
            std::io::copy(&mut db_reader, &mut zip)?;
            let _ = fs::remove_file(&tmp_db_path);
        }

        // 2. Write portable profiles + proxies metadata JSON (enables Merge restore on all archives).
        let export_bundle = ProfilesExportBundle {
            profiles: profiles.clone(),
            proxies,
        };
        let export_json = serde_json::to_vec_pretty(&export_bundle)?;
        zip.start_file("profiles_export.json", options)
            .map_err(AppError::internal)?;
        zip.write_all(&export_json)?;

        // 3. Archive each profile's user_data_dir and optional cross-OS cookies.
        let mut cookie_warnings: HashMap<String, String> = HashMap::new();
        for profile in &profiles {
            let profile_dir = paths.resolve_rel(&profile.user_data_rel_path)?;
            if profile_dir.is_dir() {
                archive_profile_directory(
                    &mut zip,
                    options,
                    profile,
                    &profile_dir,
                    req.exclude_cache,
                )?;
            }

            if req.cross_os_cookies {
                let (cookies, warning) = extract_cookies_offline(profile, &profile_dir)?;
                let cookie_json = serde_json::to_vec_pretty(&cookies)?;
                zip.start_file(format!("cookies/{}.json", profile.id), options)
                    .map_err(AppError::internal)?;
                zip.write_all(&cookie_json)?;

                if let Some(msg) = warning {
                    tracing::warn!(profile_id = %profile.id, warning = %msg, "cross-OS cookie export warning");
                    cookie_warnings.insert(profile.id.clone(), msg);
                }
            }
        }

        if !cookie_warnings.is_empty() {
            let warn_json = serde_json::to_vec_pretty(&cookie_warnings)?;
            zip.start_file("cookies/export_warnings.json", options)
                .map_err(AppError::internal)?;
            zip.write_all(&warn_json)?;
        }

        // 4. Write manifest.json.
        let manifest = BackupManifest {
            schema_version: BACKUP_SCHEMA_VERSION,
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            source_os: OsTarget::current_host(),
            mode: req.mode,
            exclude_cache: req.exclude_cache,
            cross_os_cookies: req.cross_os_cookies,
            profile_ids: profiles.iter().map(|p| p.id.clone()).collect(),
            db_included: req.mode == BackupMode::Full,
            created_at: created_at.clone(),
        };
        let manifest_json = serde_json::to_vec_pretty(&manifest)?;
        zip.start_file("manifest.json", options)
            .map_err(AppError::internal)?;
        zip.write_all(&manifest_json)?;

        let mut inner_file = zip.finish().map_err(AppError::internal)?;
        inner_file.flush()?;
        drop(inner_file);

        // 5. Finalize: either encrypt into `.cfbak` (Argon2id + AES-256-GCM) or move `.zip`.
        if let Some(pass) = password {
            let zip_bytes = fs::read(&tmp_zip_path)?;
            let encrypted_bytes = encrypt_cfbak(&zip_bytes, pass)?;
            let tmp_enc_path = paths.backups_dir.join(format!(".tmp-{backup_id}.cfbak"));
            fs::write(&tmp_enc_path, &encrypted_bytes)?;
            fs::rename(&tmp_enc_path, &final_path)?;
            let _ = fs::remove_file(&tmp_zip_path);
        } else {
            fs::rename(&tmp_zip_path, &final_path)?;
        }

        Ok(())
    })();

    if let Err(err) = build_res {
        let _ = fs::remove_file(&tmp_zip_path);
        let _ = fs::remove_file(&tmp_db_path);
        return Err(err);
    }

    let size_bytes = fs::metadata(&final_path)?.len();
    let sha256 = sha256_file_hex(&final_path)?;

    let info = BackupInfo {
        id: backup_id,
        filename,
        mode: req.mode,
        profile_count: profiles.len(),
        size_bytes,
        encrypted,
        exclude_cache: req.exclude_cache,
        cross_os_cookies: req.cross_os_cookies,
        source_os: OsTarget::current_host().as_str().to_string(),
        sha256,
        notes: req.notes.clone().unwrap_or_default(),
        created_at,
    };

    db.insert_backup(&info)?;
    tracing::info!(
        filename = %info.filename,
        mode = %info.mode,
        profiles = info.profile_count,
        encrypted = info.encrypted,
        size_bytes = info.size_bytes,
        "backup archive created"
    );
    Ok(info)
}

fn archive_profile_directory(
    zip: &mut ZipWriter<File>,
    options: SimpleFileOptions,
    profile: &Profile,
    profile_dir: &Path,
    exclude_cache: bool,
) -> AppResult<()> {
    let engine = profile.engine;
    let walker = WalkDir::new(profile_dir)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            let Ok(rel) = entry.path().strip_prefix(profile_dir) else {
                return false;
            };
            if rel.as_os_str().is_empty() {
                return true;
            }
            !should_skip_profile_entry(engine, rel, exclude_cache)
        });

    for entry_res in walker {
        let entry = match entry_res {
            Ok(e) => e,
            Err(err) => {
                tracing::warn!(profile_id = %profile.id, error = %err, "skipping unreadable profile file");
                continue;
            }
        };

        let file_type = entry.file_type();
        // Skip directories, symlinks (e.g. Chromium SingletonLock), sockets, and FIFOs.
        if !file_type.is_file() {
            continue;
        }

        let Ok(rel) = entry.path().strip_prefix(profile_dir) else {
            continue;
        };
        let rel_forward = rel_path_to_forward_slash(rel);
        if rel_forward.is_empty() {
            continue;
        }

        let archive_path = format!("profiles/{}/{rel_forward}", profile.id);
        zip.start_file(&archive_path, options)
            .map_err(AppError::internal)?;
        let mut src = File::open(entry.path())?;
        std::io::copy(&mut src, zip)?;
    }

    Ok(())
}

// ============================================================================
// Backup Restore
// ============================================================================

/// Restore profiles and/or full database state from a `.zip` or `.cfbak` archive.
/// Requires `req.confirm == true`, validates every archive entry against Zip Slip,
/// creates a pre-restore SQLite safety snapshot in `RestoreMode::Full`, and handles
/// cross-OS cookie import when `source_os != current_os`.
pub async fn restore_backup(
    state: &AppState,
    req: &RestoreBackupReq,
) -> AppResult<serde_json::Value> {
    if !req.confirm {
        return Err(AppError::BadRequest(
            "restore is a destructive/mutating operation and requires confirm: true".to_string(),
        ));
    }

    let validated_filename = validate_backup_filename(&req.filename)?.to_string();

    if req.mode == RestoreMode::Full {
        let running = state.running_profile_diags().await;
        if !running.is_empty() {
            let ids: Vec<String> = running.into_iter().map(|r| r.profile_id).collect();
            return Err(AppError::Conflict(format!(
                "cannot perform full restore while profiles are running: {}",
                ids.join(", ")
            )));
        }
    }

    let state_clone = state.clone();
    let mode = req.mode;
    let password = req.password.clone();

    tokio::task::spawn_blocking(move || {
        let value = restore_backup_blocking(
            &state_clone.db,
            &state_clone.paths,
            &validated_filename,
            mode,
            password.as_deref(),
        )?;
        if mode == RestoreMode::Full {
            if let Err(err) = crate::core_manager::discover_installed_cores(&state_clone) {
                tracing::warn!(
                    error = %err,
                    "failed to re-discover host browser cores after full restore"
                );
            }
        }
        Ok(value)
    })
    .await
    .map_err(|err| AppError::Internal(format!("restore_backup task panicked: {err}")))?
}

fn restore_backup_blocking(
    db: &Database,
    paths: &AppPaths,
    filename: &str,
    mode: RestoreMode,
    password: Option<&str>,
) -> AppResult<serde_json::Value> {
    paths.ensure_dirs()?;

    let archive_path = paths.backups_dir.join(filename);
    if !archive_path.is_file() {
        return Err(AppError::NotFound(format!("backup archive {filename}")));
    }

    let raw_bytes = fs::read(&archive_path)?;
    let is_encrypted =
        raw_bytes.starts_with(CFBAK_MAGIC) || filename.to_ascii_lowercase().ends_with(".cfbak");

    let zip_bytes = if is_encrypted {
        let pass = password
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .ok_or_else(|| {
                AppError::Unauthorized(
                    "password is required to decrypt .cfbak backup archive".to_string(),
                )
            })?;
        decrypt_cfbak(&raw_bytes, pass)?
    } else {
        raw_bytes
    };

    let mut archive = ZipArchive::new(Cursor::new(zip_bytes))
        .map_err(|err| AppError::BadRequest(format!("invalid zip archive: {err}")))?;

    if archive.len() > MAX_BACKUP_ARCHIVE_ENTRIES {
        return Err(AppError::BadRequest(format!(
            "backup archive exceeds maximum entry count ({} > {MAX_BACKUP_ARCHIVE_ENTRIES})",
            archive.len()
        )));
    }

    // Validate EVERY entry upfront against Zip Slip before writing a single byte to disk.
    for idx in 0..archive.len() {
        let entry = archive
            .by_index(idx)
            .map_err(|err| AppError::BadRequest(format!("corrupted zip entry {idx}: {err}")))?;
        let name = entry.name();
        if entry.enclosed_name().is_none() {
            return Err(AppError::BadRequest(format!(
                "zip slip path rejected by zip verifier: {name}"
            )));
        }
        validate_zip_entry_path(name)?;
    }

    // Parse & validate manifest.json with bounded decompression (zip-bomb defense).
    let manifest: BackupManifest = {
        let mut entry = archive.by_name("manifest.json").map_err(|_| {
            AppError::BadRequest("backup archive is missing manifest.json".to_string())
        })?;
        let text =
            read_entry_string_capped(&mut entry, "manifest.json", MAX_BACKUP_METADATA_BYTES)?;
        serde_json::from_str(&text)
            .map_err(|err| AppError::BadRequest(format!("invalid manifest.json: {err}")))?
    };

    if manifest.schema_version == 0 || manifest.schema_version > BACKUP_SCHEMA_VERSION {
        return Err(AppError::BadRequest(format!(
            "incompatible backup schema_version {} (supported: 1..={BACKUP_SCHEMA_VERSION})",
            manifest.schema_version
        )));
    }

    let current_os = OsTarget::current_host();
    let cross_os_migration = manifest.source_os != current_os;

    match mode {
        RestoreMode::Full => restore_full_blocking(
            db,
            paths,
            filename,
            &mut archive,
            &manifest,
            current_os,
            cross_os_migration,
        ),
        RestoreMode::Merge => restore_merge_blocking(
            db,
            paths,
            filename,
            &mut archive,
            &manifest,
            current_os,
            cross_os_migration,
        ),
    }
}

fn restore_full_blocking(
    db: &Database,
    paths: &AppPaths,
    filename: &str,
    archive: &mut ZipArchive<Cursor<Vec<u8>>>,
    manifest: &BackupManifest,
    current_os: OsTarget,
    cross_os_migration: bool,
) -> AppResult<serde_json::Value> {
    if !manifest.db_included {
        return Err(AppError::BadRequest(
            "archive does not include a full database snapshot; use restore mode 'merge'"
                .to_string(),
        ));
    }

    let mut extracted_bytes: u64 = 0;

    // Extract db/manager.db into a temp file first and verify it opens & migrates cleanly.
    let tmp_db_path = paths
        .backups_dir
        .join(format!(".restore-db-{}.db", Uuid::new_v4()));
    let extract_db_res = (|| -> AppResult<()> {
        let mut entry = archive.by_name("db/manager.db").map_err(|_| {
            AppError::BadRequest("full backup archive is missing db/manager.db".to_string())
        })?;
        let mut out = File::create(&tmp_db_path)?;
        copy_entry_capped(
            &mut entry,
            &mut out,
            "db/manager.db",
            &mut extracted_bytes,
            MAX_BACKUP_EXTRACTED_BYTES,
        )?;
        out.flush()?;
        Ok(())
    })();
    if let Err(err) = extract_db_res {
        remove_sqlite_temp_files(&tmp_db_path);
        return Err(err);
    }

    // Open extracted DB (validates schema & runs migrations on snapshot).
    let restored_data = (|| -> AppResult<_> {
        let src_db = Database::open(&tmp_db_path)?;
        let src_profiles = src_db.list_profiles(None)?;
        let src_proxies = src_db.list_proxies()?;
        let src_cores = src_db.list_core_versions(None)?;
        let src_backups = src_db.list_backups()?;
        let src_settings = src_db.list_all_settings()?;
        drop(src_db);
        Ok((
            src_profiles,
            src_proxies,
            src_cores,
            src_backups,
            src_settings,
        ))
    })();
    remove_sqlite_temp_files(&tmp_db_path);
    let (src_profiles, src_proxies, src_cores, src_backups, src_settings) = restored_data?;

    // Validate all restored profiles upfront before touching live DB or profile directories.
    for profile in &src_profiles {
        validate_safe_profile_id(&profile.id)?;
        resolve_profile_dir_strict(paths, &profile.user_data_rel_path)?;
    }

    // Create automatic pre-restore safety snapshot of the live manager.db via VACUUM INTO.
    let safety_filename = format!("pre-restore-{}.db", Utc::now().format("%Y%m%d-%H%M%S"));
    let safety_path = paths.backups_dir.join(&safety_filename);
    db.vacuum_into(&safety_path)?;
    tracing::info!(snapshot = %safety_filename, "created pre-restore SQLite safety snapshot");

    // Extract profile directories into staged paths first, then swap into place.
    let mut staged_dirs: Vec<(PathBuf, PathBuf)> = Vec::new();
    let stage_res = (|| -> AppResult<()> {
        for profile in &src_profiles {
            let dest_dir = resolve_profile_dir_strict(paths, &profile.user_data_rel_path)?;
            let stage_dir = paths
                .profiles_dir
                .join(format!(".restore-stage-{}", Uuid::new_v4()));
            fs::create_dir_all(&stage_dir)?;
            staged_dirs.push((stage_dir.clone(), dest_dir));
            extract_profile_subtree(
                archive,
                &profile.id,
                &stage_dir,
                &mut extracted_bytes,
                MAX_BACKUP_EXTRACTED_BYTES,
            )?;
        }
        Ok(())
    })();
    if let Err(err) = stage_res {
        for (stage_dir, _) in &staged_dirs {
            let _ = fs::remove_dir_all(stage_dir);
        }
        return Err(err);
    }

    // Synchronize live Database handle atomically inside a single SQLite transaction
    // so any mid-restore FK/constraint failure rolls back completely without wiping live data.
    let db_sync_res = (|| -> AppResult<()> {
        let mut active_by_engine: HashMap<EngineType, String> = HashMap::new();
        let mut delete_cores: Vec<(EngineType, String)> = Vec::new();
        for core in db.list_core_versions(None)? {
            if core_binary_exists_on_host(paths, &core) {
                if core.is_active {
                    active_by_engine.insert(core.engine, core.version.clone());
                }
            } else {
                delete_cores.push((core.engine, core.version));
            }
        }

        let mut upsert_cores = Vec::new();
        let mut activate_cores: Vec<(EngineType, String)> = Vec::new();
        for core in &src_cores {
            if core_binary_exists_on_host(paths, core) {
                upsert_cores.push(core.clone());
                if core.is_active && !active_by_engine.contains_key(&core.engine) {
                    activate_cores.push((core.engine, core.version.clone()));
                    active_by_engine.insert(core.engine, core.version.clone());
                }
            } else {
                tracing::info!(
                    engine = %core.engine,
                    version = %core.version,
                    rel_path = %core.rel_path,
                    "skipping backed-up core_version absent on current host"
                );
            }
        }

        let upsert_settings: Vec<(String, String)> = src_settings
            .into_iter()
            .filter(|(key, _)| !(cross_os_migration && is_host_core_cache_setting_key(key)))
            .collect();

        let delete_settings: Vec<String> = if cross_os_migration {
            [
                "core_remote_camoucat",
                "core_remote_chromium",
                "core_etag_camoucat",
                "core_etag_chromium",
                "core_last_checked_at",
            ]
            .into_iter()
            .map(ToString::to_string)
            .collect()
        } else {
            Vec::new()
        };

        let plan = FullRestorePlan {
            proxies: src_proxies.clone(),
            profiles: src_profiles.clone(),
            delete_cores,
            upsert_cores,
            activate_cores,
            upsert_settings,
            delete_settings,
            insert_missing_backups: src_backups,
        };

        db.apply_full_restore_tx(&plan)?;
        db.migrate()?;
        Ok(())
    })();
    if let Err(err) = db_sync_res {
        for (stage_dir, _) in &staged_dirs {
            let _ = fs::remove_dir_all(stage_dir);
        }
        return Err(err);
    }

    // Commit staged profile directories to their final paths.
    for (stage_dir, dest_dir) in staged_dirs {
        if dest_dir.exists() {
            fs::remove_dir_all(&dest_dir)?;
        }
        if let Some(parent) = dest_dir.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::rename(&stage_dir, &dest_dir)?;
    }

    // Apply cross-OS cookies if source OS differs from host OS and bundle includes cookies.
    let mut cookies_imported = 0usize;
    let mut warnings: Vec<String> = Vec::new();
    let mut profile_id_map: HashMap<String, String> = HashMap::new();

    for profile in &src_profiles {
        profile_id_map.insert(profile.id.clone(), profile.id.clone());
        if cross_os_migration && manifest.cross_os_cookies {
            if let Some(cookies) = read_archive_cookies(archive, &profile.id)? {
                let dest_dir = paths.resolve_rel(&profile.user_data_rel_path)?;
                match import_cookies_offline(profile, &dest_dir, &cookies) {
                    Ok(count) => cookies_imported += count,
                    Err(err) => warnings.push(format!(
                        "failed to import cross-OS cookies for profile {}: {err}",
                        profile.id
                    )),
                }
            }
        }
    }

    tracing::info!(
        filename = %filename,
        profiles = src_profiles.len(),
        proxies = src_proxies.len(),
        cross_os = cross_os_migration,
        cookies_imported,
        "full backup restore completed"
    );

    Ok(serde_json::json!({
        "status": "restored",
        "filename": filename,
        "mode": "full",
        "source_os": manifest.source_os.as_str(),
        "current_os": current_os.as_str(),
        "cross_os_migration": cross_os_migration,
        "restored_profiles": src_profiles.len(),
        "restored_proxies": src_proxies.len(),
        "profile_id_map": profile_id_map,
        "cookies_imported": cookies_imported,
        "pre_restore_snapshot": safety_filename,
        "warnings": warnings,
    }))
}

fn restore_merge_blocking(
    db: &Database,
    paths: &AppPaths,
    filename: &str,
    archive: &mut ZipArchive<Cursor<Vec<u8>>>,
    manifest: &BackupManifest,
    current_os: OsTarget,
    cross_os_migration: bool,
) -> AppResult<serde_json::Value> {
    let mut extracted_bytes: u64 = 0;
    let bundle = load_export_bundle_from_archive(archive, paths, &mut extracted_bytes)?;

    // Validate every profile ID in the bundle upfront before mutating DB or filesystem.
    for profile in &bundle.profiles {
        validate_safe_profile_id(&profile.id)?;
    }

    // Plan new IDs and stage all profile directory extractions BEFORE touching live DB or profile dirs.
    struct PlannedMergeProfile {
        old_id: String,
        profile: Profile,
        stage_dir: PathBuf,
        dest_dir: PathBuf,
    }

    let mut planned_profiles: Vec<PlannedMergeProfile> = Vec::with_capacity(bundle.profiles.len());
    let mut claimed_ids: HashSet<String> = HashSet::new();
    let stage_res = (|| -> AppResult<()> {
        for mut profile in bundle.profiles {
            let old_id = profile.id.clone();
            let existing_in_db = db.get_profile(&old_id)?.is_some();
            let candidate_rel = format!("profiles/{old_id}");
            let candidate_dir = resolve_profile_dir_strict(paths, &candidate_rel)?;
            let new_id =
                if existing_in_db || candidate_dir.exists() || claimed_ids.contains(&old_id) {
                    Uuid::new_v4().to_string()
                } else {
                    old_id.clone()
                };
            claimed_ids.insert(new_id.clone());

            profile.id = new_id.clone();
            profile.user_data_rel_path = format!("profiles/{new_id}");
            profile.updated_at = now_rfc3339();

            let dest_dir = resolve_profile_dir_strict(paths, &profile.user_data_rel_path)?;
            let stage_dir = paths
                .profiles_dir
                .join(format!(".restore-stage-{}", Uuid::new_v4()));
            fs::create_dir_all(&stage_dir)?;
            planned_profiles.push(PlannedMergeProfile {
                old_id: old_id.clone(),
                profile,
                stage_dir: stage_dir.clone(),
                dest_dir,
            });
            extract_profile_subtree(
                archive,
                &old_id,
                &stage_dir,
                &mut extracted_bytes,
                MAX_BACKUP_EXTRACTED_BYTES,
            )?;
        }
        Ok(())
    })();
    if let Err(err) = stage_res {
        for item in &planned_profiles {
            let _ = fs::remove_dir_all(&item.stage_dir);
        }
        return Err(err);
    }

    // Merge proxies without overwriting existing records. Reuse an existing proxy ID ONLY when
    // protocol, host, port, username, and password all match identically.
    let mut proxy_id_map: HashMap<String, String> = HashMap::new();
    let mut restored_proxies = 0usize;

    let proxy_res = (|| -> AppResult<()> {
        for mut proxy in bundle.proxies {
            let old_id = proxy.id.clone();
            match db.get_proxy(&old_id)? {
                Some(existing)
                    if existing.protocol == proxy.protocol
                        && existing.host == proxy.host
                        && existing.port == proxy.port
                        && existing.username == proxy.username
                        && existing.password == proxy.password =>
                {
                    proxy_id_map.insert(old_id, existing.id);
                }
                Some(_) => {
                    let new_id = Uuid::new_v4().to_string();
                    proxy.id = new_id.clone();
                    proxy.updated_at = now_rfc3339();
                    db.create_proxy(&proxy)?;
                    proxy_id_map.insert(old_id, new_id);
                    restored_proxies += 1;
                }
                None => {
                    db.create_proxy(&proxy)?;
                    proxy_id_map.insert(old_id.clone(), old_id);
                    restored_proxies += 1;
                }
            }
        }
        Ok(())
    })();
    if let Err(err) = proxy_res {
        for item in &planned_profiles {
            let _ = fs::remove_dir_all(&item.stage_dir);
        }
        return Err(err);
    }

    // Commit staged profiles to DB and move staged directories into place.
    let mut profile_id_map: HashMap<String, String> = HashMap::new();
    let mut restored_profiles = 0usize;
    let mut cookies_imported = 0usize;
    let mut warnings: Vec<String> = Vec::new();

    for idx in 0..planned_profiles.len() {
        let mut profile = planned_profiles[idx].profile.clone();
        let old_id = planned_profiles[idx].old_id.clone();
        let stage_dir = planned_profiles[idx].stage_dir.clone();
        let dest_dir = planned_profiles[idx].dest_dir.clone();

        profile.proxy_id = profile
            .proxy_id
            .as_ref()
            .and_then(|pid| proxy_id_map.get(pid).cloned());

        if let Err(err) = db.create_profile(&profile) {
            for rem in &planned_profiles[idx..] {
                let _ = fs::remove_dir_all(&rem.stage_dir);
            }
            return Err(err);
        }

        if let Some(parent) = dest_dir.parent() {
            fs::create_dir_all(parent)?;
        }
        if let Err(err) = fs::rename(&stage_dir, &dest_dir) {
            let _ = db.delete_profile(&profile.id);
            for rem in &planned_profiles[idx..] {
                let _ = fs::remove_dir_all(&rem.stage_dir);
            }
            return Err(err.into());
        }

        profile_id_map.insert(old_id.clone(), profile.id.clone());
        restored_profiles += 1;

        if cross_os_migration && manifest.cross_os_cookies {
            if let Some(cookies) = read_archive_cookies(archive, &old_id)? {
                match import_cookies_offline(&profile, &dest_dir, &cookies) {
                    Ok(count) => cookies_imported += count,
                    Err(err) => warnings.push(format!(
                        "failed to import cross-OS cookies for profile {}: {err}",
                        profile.id
                    )),
                }
            }
        }
    }

    tracing::info!(
        filename = %filename,
        profiles = restored_profiles,
        proxies = restored_proxies,
        cross_os = cross_os_migration,
        cookies_imported,
        "merge backup restore completed"
    );

    Ok(serde_json::json!({
        "status": "restored",
        "filename": filename,
        "mode": "merge",
        "source_os": manifest.source_os.as_str(),
        "current_os": current_os.as_str(),
        "cross_os_migration": cross_os_migration,
        "restored_profiles": restored_profiles,
        "restored_proxies": restored_proxies,
        "profile_id_map": profile_id_map,
        "cookies_imported": cookies_imported,
        "pre_restore_snapshot": serde_json::Value::Null,
        "warnings": warnings,
    }))
}

fn load_export_bundle_from_archive(
    archive: &mut ZipArchive<Cursor<Vec<u8>>>,
    paths: &AppPaths,
    extracted_bytes: &mut u64,
) -> AppResult<ProfilesExportBundle> {
    if let Ok(mut entry) = archive.by_name("profiles_export.json") {
        let text = read_entry_string_capped(
            &mut entry,
            "profiles_export.json",
            MAX_BACKUP_METADATA_BYTES,
        )?;
        let bundle: ProfilesExportBundle = serde_json::from_str(&text)
            .map_err(|err| AppError::BadRequest(format!("invalid profiles_export.json: {err}")))?;
        return Ok(bundle);
    }

    // Fallback: extract db/manager.db into a temp file and read profiles/proxies from it.
    let tmp_db_path = paths
        .backups_dir
        .join(format!(".merge-db-{}.db", Uuid::new_v4()));
    let res = (|| -> AppResult<ProfilesExportBundle> {
        let mut entry = archive.by_name("db/manager.db").map_err(|_| {
            AppError::BadRequest(
                "backup archive contains neither profiles_export.json nor db/manager.db"
                    .to_string(),
            )
        })?;
        let mut out = File::create(&tmp_db_path)?;
        copy_entry_capped(
            &mut entry,
            &mut out,
            "db/manager.db",
            extracted_bytes,
            MAX_BACKUP_EXTRACTED_BYTES,
        )?;
        out.flush()?;
        let src_db = Database::open(&tmp_db_path)?;
        let bundle = ProfilesExportBundle {
            profiles: src_db.list_profiles(None)?,
            proxies: src_db.list_proxies()?,
        };
        drop(src_db);
        Ok(bundle)
    })();
    remove_sqlite_temp_files(&tmp_db_path);
    res
}

fn extract_profile_subtree(
    archive: &mut ZipArchive<Cursor<Vec<u8>>>,
    source_profile_id: &str,
    dest_dir: &Path,
    extracted_bytes: &mut u64,
    max_total_bytes: u64,
) -> AppResult<()> {
    let prefix = format!("profiles/{source_profile_id}/");
    for idx in 0..archive.len() {
        let mut entry = archive
            .by_index(idx)
            .map_err(|err| AppError::BadRequest(format!("zip read error: {err}")))?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().to_string();
        let Some(sub_str) = name.strip_prefix(&prefix) else {
            continue;
        };
        if sub_str.is_empty() {
            continue;
        }
        let clean_sub = validate_zip_entry_path(sub_str)?;
        let out_path = dest_dir.join(&clean_sub);
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out_file = File::create(&out_path)?;
        copy_entry_capped(
            &mut entry,
            &mut out_file,
            &name,
            extracted_bytes,
            max_total_bytes,
        )?;
    }
    Ok(())
}

fn read_archive_cookies(
    archive: &mut ZipArchive<Cursor<Vec<u8>>>,
    source_profile_id: &str,
) -> AppResult<Option<Vec<CookieItem>>> {
    let entry_name = format!("cookies/{source_profile_id}.json");
    let Ok(mut entry) = archive.by_name(&entry_name) else {
        return Ok(None);
    };
    let text = read_entry_string_capped(&mut entry, &entry_name, MAX_BACKUP_METADATA_BYTES)?;
    let cookies: Vec<CookieItem> = serde_json::from_str(&text)
        .map_err(|err| AppError::BadRequest(format!("invalid {entry_name}: {err}")))?;
    Ok(Some(cookies))
}

fn read_entry_string_capped<R: Read>(
    reader: R,
    entry_name: &str,
    max_bytes: u64,
) -> AppResult<String> {
    let mut limited = reader.take(max_bytes.saturating_add(1));
    let mut buf = Vec::new();
    limited.read_to_end(&mut buf)?;
    if (buf.len() as u64) > max_bytes {
        return Err(AppError::BadRequest(format!(
            "backup metadata entry '{entry_name}' exceeds maximum allowed size ({max_bytes} bytes)"
        )));
    }
    String::from_utf8(buf).map_err(|err| {
        AppError::BadRequest(format!(
            "backup metadata entry '{entry_name}' is not valid UTF-8: {err}"
        ))
    })
}

fn copy_entry_capped<R: Read, W: Write>(
    reader: R,
    writer: &mut W,
    entry_name: &str,
    extracted_total: &mut u64,
    max_total_bytes: u64,
) -> AppResult<u64> {
    let remaining = max_total_bytes.saturating_sub(*extracted_total);
    let mut limited = reader.take(remaining.saturating_add(1));
    let copied = std::io::copy(&mut limited, writer)?;
    if copied > remaining {
        return Err(AppError::BadRequest(format!(
            "backup extraction aborted at '{entry_name}': total extracted size exceeds maximum limit ({max_total_bytes} bytes)"
        )));
    }
    *extracted_total = extracted_total.saturating_add(copied);
    Ok(copied)
}

fn validate_safe_profile_id(profile_id: &str) -> AppResult<()> {
    let trimmed = profile_id.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('\0')
        || trimmed.contains("..")
    {
        return Err(AppError::BadRequest(format!(
            "unsafe profile id in backup archive rejected: {profile_id}"
        )));
    }
    let mut comps = Path::new(trimmed).components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(_)), None) => Ok(()),
        _ => Err(AppError::BadRequest(format!(
            "profile id must be a single path segment: {profile_id}"
        ))),
    }
}

/// Resolve a backup profile's `user_data_rel_path` strictly as a direct child of `data/profiles/`
/// so a crafted archive can never overwrite `data/cores/`, `data/backups/`, or `data/manager.db`.
fn resolve_profile_dir_strict(paths: &AppPaths, rel: &str) -> AppResult<PathBuf> {
    let resolved = paths.resolve_rel(rel)?;
    if resolved.parent() != Some(paths.profiles_dir.as_path()) {
        return Err(AppError::BadRequest(format!(
            "profile user_data_rel_path must reside strictly inside profiles/<id>: {rel}"
        )));
    }
    Ok(resolved)
}

fn is_host_core_cache_setting_key(key: &str) -> bool {
    matches!(
        key,
        "core_remote_camoucat"
            | "core_remote_chromium"
            | "core_etag_camoucat"
            | "core_etag_chromium"
            | "core_last_checked_at"
    )
}

fn core_binary_exists_on_host(paths: &AppPaths, core: &crate::models::CoreVersion) -> bool {
    let Ok(core_dir) = crate::core_manager::resolve_core_dir(paths, core) else {
        return false;
    };
    crate::engine::engine_for(core.engine)
        .binary_path(&core_dir)
        .is_file()
}

fn remove_sqlite_temp_files(db_path: &Path) {
    let _ = fs::remove_file(db_path);
    for suffix in ["-wal", "-shm"] {
        let mut os_path = db_path.as_os_str().to_os_string();
        os_path.push(suffix);
        let _ = fs::remove_file(PathBuf::from(os_path));
    }
}

// ============================================================================
// Cross-OS Cookie Export & Import
// ============================================================================

/// Export readable cookies for a profile.
/// - Camoucat: reads `cookies.sqlite` (`moz_cookies`) via `rusqlite` (using a read-only copy if running).
/// - Chromium: prefers live CDP `Network.getAllCookies` when running with opt-in `debug_port`,
///   otherwise loads `<profile_dir>/camou_cookies_portable.json` merged with any unencrypted
///   SQLite rows in `Default/Cookies` (with warning logged for OS-encrypted DPAPI/Keyring rows).
pub async fn export_profile_cookies(
    state: &AppState,
    profile_id: &str,
) -> AppResult<Vec<CookieItem>> {
    let profile = state.db.get_profile_required(profile_id)?;
    let profile_dir = state.paths.resolve_rel(&profile.user_data_rel_path)?;

    let running_debug_port = {
        let running = state.running_profile_diags().await;
        running
            .into_iter()
            .find(|r| r.profile_id == profile_id)
            .map(|r| r.debug_port)
    };
    let is_running = running_debug_port.is_some();

    // If Chromium is running with opt-in debug port, extract live decrypted cookies via CDP
    // without calling Runtime.enable.
    if profile.engine == EngineType::Chromium {
        if let Some(Some(debug_port)) = running_debug_port {
            match cdp_get_all_cookies(debug_port).await {
                Ok(cookies) => {
                    let dir_clone = profile_dir.clone();
                    let cookies_clone = cookies.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        write_portable_chromium_cookies(&dir_clone, &cookies_clone)
                    })
                    .await;
                    return Ok(cookies);
                }
                Err(err) => {
                    tracing::warn!(
                        profile_id = %profile_id,
                        error = %err,
                        "CDP live cookie export failed; falling back to offline portable store"
                    );
                }
            }
        }
    }

    tokio::task::spawn_blocking(move || {
        let (cookies, warning) = if is_running && profile.engine == EngineType::Camoucat {
            extract_camoucat_cookies_snapshot(&profile_dir)?
        } else {
            extract_cookies_offline(&profile, &profile_dir)?
        };
        if let Some(msg) = warning {
            tracing::warn!(profile_id = %profile.id, warning = %msg, "cookie export note");
        }
        Ok(cookies)
    })
    .await
    .map_err(|err| AppError::Internal(format!("export_profile_cookies task panicked: {err}")))?
}

/// Import portable cookies into a profile.
/// - Camoucat: writes into `cookies.sqlite` (`moz_cookies`) via `rusqlite` (profile must be stopped).
/// - Chromium: writes `<profile_dir>/camou_cookies_portable.json`, AND if the profile is currently
///   running with opt-in `debug_port`, injects cookies live into Chromium via CDP `Network.setCookies`
///   so Chromium persists them encrypted under the host OS's native keyring/DPAPI.
pub async fn import_profile_cookies(
    state: &AppState,
    profile_id: &str,
    cookies: &[CookieItem],
) -> AppResult<usize> {
    let profile = state.db.get_profile_required(profile_id)?;
    let profile_dir = state.paths.resolve_rel(&profile.user_data_rel_path)?;

    let running_entry = {
        let running = state.running_profile_diags().await;
        running.into_iter().find(|r| r.profile_id == profile_id)
    };

    if profile.engine == EngineType::Camoucat && running_entry.is_some() {
        return Err(AppError::Conflict(format!(
            "stop Camoucat profile {profile_id} before importing cookies into cookies.sqlite"
        )));
    }

    let cookies_owned = cookies.to_vec();
    let dir_clone = profile_dir.clone();
    let profile_clone = profile.clone();

    let count = tokio::task::spawn_blocking(move || {
        import_cookies_offline(&profile_clone, &dir_clone, &cookies_owned)
    })
    .await
    .map_err(|err| AppError::Internal(format!("import_profile_cookies task panicked: {err}")))??;

    // For running Chromium with opt-in debug port, inject directly into live cookie store via CDP.
    if profile.engine == EngineType::Chromium {
        if let Some(running) = running_entry {
            if let Some(debug_port) = running.debug_port {
                cdp_set_cookies(debug_port, cookies).await?;
            } else {
                tracing::info!(
                    profile_id = %profile_id,
                    "Chromium profile is running without debug_port; cookies staged in {PORTABLE_CHROMIUM_COOKIES_FILE}"
                );
            }
        }
    }

    Ok(count)
}

fn extract_cookies_offline(
    profile: &Profile,
    profile_dir: &Path,
) -> AppResult<(Vec<CookieItem>, Option<String>)> {
    match profile.engine {
        EngineType::Camoucat => {
            let cookies = read_camoucat_cookies_sqlite(&profile_dir.join("cookies.sqlite"))?;
            Ok((cookies, None))
        }
        EngineType::Chromium => read_chromium_cookies_offline(profile_dir),
    }
}

fn extract_camoucat_cookies_snapshot(
    profile_dir: &Path,
) -> AppResult<(Vec<CookieItem>, Option<String>)> {
    let src_db = profile_dir.join("cookies.sqlite");
    if !src_db.is_file() {
        return Ok((Vec::new(), None));
    }
    let tmp_dir = std::env::temp_dir().join(format!("camou-cookies-snap-{}", Uuid::new_v4()));
    fs::create_dir_all(&tmp_dir)?;
    let dst_db = tmp_dir.join("cookies.sqlite");
    let copy_res = (|| -> AppResult<Vec<CookieItem>> {
        fs::copy(&src_db, &dst_db)?;
        for suffix in ["-wal", "-shm"] {
            let sidecar = profile_dir.join(format!("cookies.sqlite{suffix}"));
            if sidecar.is_file() {
                let _ = fs::copy(&sidecar, tmp_dir.join(format!("cookies.sqlite{suffix}")));
            }
        }
        read_camoucat_cookies_sqlite(&dst_db)
    })();
    let _ = fs::remove_dir_all(&tmp_dir);
    Ok((copy_res?, None))
}

fn import_cookies_offline(
    profile: &Profile,
    profile_dir: &Path,
    cookies: &[CookieItem],
) -> AppResult<usize> {
    fs::create_dir_all(profile_dir)?;
    match profile.engine {
        EngineType::Camoucat => {
            write_camoucat_cookies_sqlite(&profile_dir.join("cookies.sqlite"), cookies)
        }
        EngineType::Chromium => write_portable_chromium_cookies(profile_dir, cookies),
    }
}

fn read_camoucat_cookies_sqlite(db_path: &Path) -> AppResult<Vec<CookieItem>> {
    if !db_path.is_file() {
        return Ok(Vec::new());
    }

    let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let table_exists: bool = conn
        .query_row(
            "SELECT COUNT(1) FROM sqlite_master WHERE type = 'table' AND name = 'moz_cookies'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap_or(0)
        > 0;
    if !table_exists {
        return Ok(Vec::new());
    }

    let columns = sqlite_table_columns(&conn, "moz_cookies")?;
    let has_samesite = columns.contains("samesite");

    let sql = if has_samesite {
        "SELECT name, value, host, path, isSecure, isHttpOnly, sameSite, expiry FROM moz_cookies"
    } else {
        "SELECT name, value, host, path, isSecure, isHttpOnly, 0, expiry FROM moz_cookies"
    };

    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], |row| {
        let name: String = row.get::<_, Option<String>>(0)?.unwrap_or_default();
        let value: String = row.get::<_, Option<String>>(1)?.unwrap_or_default();
        let domain: String = row.get::<_, Option<String>>(2)?.unwrap_or_default();
        let path: String = row
            .get::<_, Option<String>>(3)?
            .unwrap_or_else(|| "/".to_string());
        let secure: bool = row.get::<_, Option<i64>>(4)?.unwrap_or(0) != 0;
        let http_only: bool = row.get::<_, Option<i64>>(5)?.unwrap_or(0) != 0;
        let same_site_raw: i64 = row.get::<_, Option<i64>>(6)?.unwrap_or(0);
        let expiry_raw: Option<i64> = row.get(7)?;

        // Firefox 115+ stores expiry in milliseconds; older versions used seconds.
        // Normalize CookieItem.expires to Unix seconds.
        let expires = expiry_raw.and_then(|v| {
            if v <= 0 {
                None
            } else if v > 100_000_000_000 {
                Some(v / 1000)
            } else {
                Some(v)
            }
        });

        let same_site = match same_site_raw {
            1 => Some("Lax".to_string()),
            2 => Some("Strict".to_string()),
            _ => Some("None".to_string()),
        };

        Ok(CookieItem {
            name,
            value,
            domain,
            path,
            secure,
            http_only,
            same_site,
            expires,
        })
    })?;

    let mut cookies = Vec::new();
    for row in rows {
        cookies.push(row?);
    }
    Ok(cookies)
}

fn write_camoucat_cookies_sqlite(db_path: &Path, cookies: &[CookieItem]) -> AppResult<usize> {
    if let Some(parent) = db_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let mut conn = Connection::open(db_path)?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS moz_cookies (
            id INTEGER PRIMARY KEY,
            originAttributes TEXT NOT NULL DEFAULT '',
            name TEXT,
            value TEXT,
            host TEXT,
            path TEXT,
            expiry INTEGER,
            lastAccessed INTEGER,
            creationTime INTEGER,
            isSecure INTEGER,
            isHttpOnly INTEGER,
            inBrowserElement INTEGER DEFAULT 0,
            sameSite INTEGER DEFAULT 0,
            schemeMap INTEGER DEFAULT 0,
            isPartitionedAttributeSet INTEGER DEFAULT 0,
            CONSTRAINT moz_uniqueid UNIQUE (name, host, path, originAttributes)
        );",
    )?;

    let columns = sqlite_table_columns(&conn, "moz_cookies")?;
    let has_samesite = columns.contains("samesite");
    let has_origin_attrs = columns.contains("originattributes");

    let now_micros = Utc::now().timestamp_micros();
    let tx = conn.transaction()?;
    let mut imported = 0usize;

    for cookie in cookies {
        if cookie.name.is_empty() || cookie.domain.is_empty() {
            continue;
        }
        let path = if cookie.path.is_empty() {
            "/"
        } else {
            cookie.path.as_str()
        };
        // Store expiry in milliseconds (Firefox 115+/159 format), default +1 year if unset.
        let expiry_ms = cookie
            .expires
            .map(|secs| secs.saturating_mul(1000))
            .unwrap_or_else(|| (Utc::now().timestamp() + 365 * 86_400).saturating_mul(1000));
        let same_site_int: i64 = match cookie
            .same_site
            .as_deref()
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("lax") => 1,
            Some("strict") => 2,
            _ => 0,
        };

        if has_origin_attrs && has_samesite {
            tx.execute(
                "INSERT OR REPLACE INTO moz_cookies (
                    originAttributes, name, value, host, path, expiry,
                    lastAccessed, creationTime, isSecure, isHttpOnly, sameSite
                ) VALUES ('', ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    cookie.name,
                    cookie.value,
                    cookie.domain,
                    path,
                    expiry_ms,
                    now_micros,
                    now_micros,
                    i64::from(cookie.secure),
                    i64::from(cookie.http_only),
                    same_site_int,
                ],
            )?;
        } else {
            tx.execute(
                "INSERT OR REPLACE INTO moz_cookies (
                    name, value, host, path, expiry,
                    lastAccessed, creationTime, isSecure, isHttpOnly
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    cookie.name,
                    cookie.value,
                    cookie.domain,
                    path,
                    expiry_ms,
                    now_micros,
                    now_micros,
                    i64::from(cookie.secure),
                    i64::from(cookie.http_only),
                ],
            )?;
        }
        imported += 1;
    }

    tx.commit()?;
    Ok(imported)
}

fn sqlite_table_columns(conn: &Connection, table: &str) -> AppResult<HashSet<String>> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
    let mut cols = HashSet::new();
    for row in rows {
        cols.insert(row?.to_ascii_lowercase());
    }
    Ok(cols)
}

fn read_chromium_cookies_offline(
    profile_dir: &Path,
) -> AppResult<(Vec<CookieItem>, Option<String>)> {
    let mut merged: Vec<CookieItem> = Vec::new();
    let mut seen: HashSet<(String, String, String)> = HashSet::new();

    // 1. Read portable JSON cookie cache if present.
    let portable_path = profile_dir.join(PORTABLE_CHROMIUM_COOKIES_FILE);
    if portable_path.is_file() {
        let raw = fs::read_to_string(&portable_path)?;
        let portable_cookies: Vec<CookieItem> = serde_json::from_str(&raw)?;
        for c in portable_cookies {
            let key = (c.domain.clone(), c.path.clone(), c.name.clone());
            if seen.insert(key) {
                merged.push(c);
            }
        }
    }

    // 2. Inspect Chromium SQLite cookie database (Default/Network/Cookies on newer Chromium, Default/Cookies on Linux/older).
    let sqlite_candidates = [
        profile_dir.join("Default").join("Network").join("Cookies"),
        profile_dir.join("Default").join("Cookies"),
    ];
    let mut encrypted_unreadable_count = 0usize;

    for db_path in sqlite_candidates {
        if !db_path.is_file() {
            continue;
        }
        if let Ok((plain_cookies, encrypted_count)) = read_chromium_sqlite_unencrypted(&db_path) {
            encrypted_unreadable_count += encrypted_count;
            for c in plain_cookies {
                let key = (c.domain.clone(), c.path.clone(), c.name.clone());
                if seen.insert(key) {
                    merged.push(c);
                }
            }
        }
    }

    let warning = if encrypted_unreadable_count > 0 {
        Some(format!(
            "{encrypted_unreadable_count} Chromium cookies are encrypted by the host OS keyring/DPAPI and cannot be decrypted offline; launch profile with enable_debug: true to export live decrypted cookies into {PORTABLE_CHROMIUM_COOKIES_FILE}"
        ))
    } else {
        None
    };

    Ok((merged, warning))
}

fn read_chromium_sqlite_unencrypted(db_path: &Path) -> AppResult<(Vec<CookieItem>, usize)> {
    let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let table_exists: bool = conn
        .query_row(
            "SELECT COUNT(1) FROM sqlite_master WHERE type = 'table' AND name = 'cookies'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap_or(0)
        > 0;
    if !table_exists {
        return Ok((Vec::new(), 0));
    }

    let mut stmt = conn.prepare(
        "SELECT name, value, host_key, path, is_secure, is_httponly, samesite, expires_utc, encrypted_value
         FROM cookies",
    )?;

    let mut cookies = Vec::new();
    let mut encrypted_count = 0usize;

    let rows = stmt.query_map([], |row| {
        let name: String = row.get::<_, Option<String>>(0)?.unwrap_or_default();
        let value: String = row.get::<_, Option<String>>(1)?.unwrap_or_default();
        let domain: String = row.get::<_, Option<String>>(2)?.unwrap_or_default();
        let path: String = row
            .get::<_, Option<String>>(3)?
            .unwrap_or_else(|| "/".to_string());
        let secure: bool = row.get::<_, Option<i64>>(4)?.unwrap_or(0) != 0;
        let http_only: bool = row.get::<_, Option<i64>>(5)?.unwrap_or(0) != 0;
        let same_site_i: i64 = row.get::<_, Option<i64>>(6)?.unwrap_or(-1);
        let expires_utc: i64 = row.get::<_, Option<i64>>(7)?.unwrap_or(0);
        let encrypted_blob: Vec<u8> = row.get::<_, Option<Vec<u8>>>(8)?.unwrap_or_default();

        Ok((
            name,
            value,
            domain,
            path,
            secure,
            http_only,
            same_site_i,
            expires_utc,
            encrypted_blob,
        ))
    })?;

    // Chromium expires_utc is microseconds since 1601-01-01 UTC.
    const CHROMIUM_EPOCH_OFFSET_SECS: i64 = 11_644_473_600;

    for row in rows {
        let (name, value, domain, path, secure, http_only, same_site_i, expires_utc, enc_blob) =
            row?;
        if value.is_empty() && !enc_blob.is_empty() {
            encrypted_count += 1;
            continue;
        }
        let expires = if expires_utc > 0 {
            let unix_secs = (expires_utc / 1_000_000) - CHROMIUM_EPOCH_OFFSET_SECS;
            (unix_secs > 0).then_some(unix_secs)
        } else {
            None
        };
        let same_site = match same_site_i {
            0 => Some("None".to_string()),
            1 => Some("Lax".to_string()),
            2 => Some("Strict".to_string()),
            _ => None,
        };
        cookies.push(CookieItem {
            name,
            value,
            domain,
            path,
            secure,
            http_only,
            same_site,
            expires,
        });
    }

    Ok((cookies, encrypted_count))
}

fn write_portable_chromium_cookies(profile_dir: &Path, cookies: &[CookieItem]) -> AppResult<usize> {
    fs::create_dir_all(profile_dir)?;
    let portable_path = profile_dir.join(PORTABLE_CHROMIUM_COOKIES_FILE);

    // Upsert by (domain, path, name) so importing domain-specific cookies preserves existing ones.
    let mut existing: Vec<CookieItem> = if portable_path.is_file() {
        let raw = fs::read_to_string(&portable_path)?;
        serde_json::from_str(&raw).unwrap_or_default()
    } else {
        Vec::new()
    };

    let mut index_by_key: HashMap<(String, String, String), usize> = HashMap::new();
    for (idx, item) in existing.iter().enumerate() {
        index_by_key.insert(
            (item.domain.clone(), item.path.clone(), item.name.clone()),
            idx,
        );
    }

    let mut imported = 0usize;
    for cookie in cookies {
        if cookie.name.is_empty() || cookie.domain.is_empty() {
            continue;
        }
        let mut normalized = cookie.clone();
        if normalized.path.is_empty() {
            normalized.path = "/".to_string();
        }
        let key = (
            normalized.domain.clone(),
            normalized.path.clone(),
            normalized.name.clone(),
        );
        if let Some(&idx) = index_by_key.get(&key) {
            existing[idx] = normalized;
        } else {
            let idx = existing.len();
            existing.push(normalized);
            index_by_key.insert(key, idx);
        }
        imported += 1;
    }

    let json = serde_json::to_vec_pretty(&existing)?;
    fs::write(&portable_path, json)?;
    Ok(imported)
}

// ============================================================================
// Live Chromium CDP Cookie Helpers (NO Runtime.enable)
// ============================================================================

async fn discover_cdp_cookie_ws(debug_port: u16) -> AppResult<String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()?;
    let url = format!("http://127.0.0.1:{debug_port}/json/list");
    let targets: Vec<serde_json::Value> = client.get(&url).send().await?.json().await?;
    for target in &targets {
        if target.get("type").and_then(|v| v.as_str()) == Some("page") {
            if let Some(ws) = target.get("webSocketDebuggerUrl").and_then(|v| v.as_str()) {
                return Ok(ws.to_string());
            }
        }
    }
    for target in &targets {
        if let Some(ws) = target.get("webSocketDebuggerUrl").and_then(|v| v.as_str()) {
            return Ok(ws.to_string());
        }
    }
    Err(AppError::Internal(format!(
        "no CDP WebSocket target found on port {debug_port}"
    )))
}

async fn cdp_cookie_rpc(
    debug_port: u16,
    method: &str,
    params: serde_json::Value,
) -> AppResult<serde_json::Value> {
    let ws_url = discover_cdp_cookie_ws(debug_port).await?;
    let (mut ws, _) = tokio::time::timeout(
        Duration::from_secs(5),
        tokio_tungstenite::connect_async(&ws_url),
    )
    .await
    .map_err(|_| {
        AppError::Internal("timed out connecting to CDP for cookie operation".to_string())
    })?
    .map_err(|err| AppError::Internal(format!("CDP WebSocket connect failed: {err}")))?;

    let req = serde_json::json!({
        "id": 1,
        "method": method,
        "params": params,
    });
    ws.send(Message::Text(req.to_string().into()))
        .await
        .map_err(|err| AppError::Internal(format!("CDP send failed: {err}")))?;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(AppError::Internal("CDP cookie RPC timed out".to_string()));
        }
        let frame = tokio::time::timeout(remaining, ws.next())
            .await
            .map_err(|_| AppError::Internal("CDP cookie RPC timed out".to_string()))?;
        let Some(msg_res) = frame else {
            return Err(AppError::Internal(
                "CDP WebSocket closed prematurely".to_string(),
            ));
        };
        let msg = msg_res.map_err(|err| AppError::Internal(format!("CDP read failed: {err}")))?;
        if let Message::Text(text) = msg {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(text.as_str()) {
                if val.get("id").and_then(|v| v.as_u64()) == Some(1) {
                    let _ = ws.close(None).await;
                    if let Some(err_obj) = val.get("error") {
                        return Err(AppError::Internal(format!("CDP error: {err_obj}")));
                    }
                    return Ok(val
                        .get("result")
                        .cloned()
                        .unwrap_or(serde_json::Value::Null));
                }
            }
        }
    }
}

async fn cdp_get_all_cookies(debug_port: u16) -> AppResult<Vec<CookieItem>> {
    let result = cdp_cookie_rpc(debug_port, "Network.getAllCookies", serde_json::json!({})).await?;
    let arr = result
        .get("cookies")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let name = item
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let value = item
            .get("value")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let domain = item
            .get("domain")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let path = item
            .get("path")
            .and_then(|v| v.as_str())
            .unwrap_or("/")
            .to_string();
        let secure = item
            .get("secure")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let http_only = item
            .get("httpOnly")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let same_site = item
            .get("sameSite")
            .and_then(|v| v.as_str())
            .map(ToString::to_string);
        let expires = item.get("expires").and_then(|v| v.as_f64()).and_then(|f| {
            if f > 0.0 {
                Some(f as i64)
            } else {
                None
            }
        });

        out.push(CookieItem {
            name,
            value,
            domain,
            path,
            secure,
            http_only,
            same_site,
            expires,
        });
    }
    Ok(out)
}

async fn cdp_set_cookies(debug_port: u16, cookies: &[CookieItem]) -> AppResult<()> {
    let payload: Vec<serde_json::Value> = cookies
        .iter()
        .filter(|c| !c.name.is_empty() && !c.domain.is_empty())
        .map(|c| {
            let mut obj = serde_json::Map::new();
            obj.insert("name".into(), serde_json::Value::String(c.name.clone()));
            obj.insert("value".into(), serde_json::Value::String(c.value.clone()));
            obj.insert("domain".into(), serde_json::Value::String(c.domain.clone()));
            obj.insert(
                "path".into(),
                serde_json::Value::String(if c.path.is_empty() {
                    "/".to_string()
                } else {
                    c.path.clone()
                }),
            );
            obj.insert("secure".into(), serde_json::Value::Bool(c.secure));
            obj.insert("httpOnly".into(), serde_json::Value::Bool(c.http_only));
            if let Some(ss) = &c.same_site {
                obj.insert("sameSite".into(), serde_json::Value::String(ss.clone()));
            }
            if let Some(exp) = c.expires {
                obj.insert("expires".into(), serde_json::json!(exp));
            }
            serde_json::Value::Object(obj)
        })
        .collect();

    if payload.is_empty() {
        return Ok(());
    }

    let _ = cdp_cookie_rpc(
        debug_port,
        "Network.setCookies",
        serde_json::json!({ "cookies": payload }),
    )
    .await?;
    Ok(())
}

// ============================================================================
// Auto-Backup Pruning & Background Scheduler
// ============================================================================

/// Prune old automatic backup archives (`auto-backup-*.zip` / `.cfbak`) in `paths.backups_dir`,
/// retaining the newest `keep` files and never touching manual backups.
pub fn prune_old_auto_backups(paths: &AppPaths, keep: usize) -> AppResult<usize> {
    if !paths.backups_dir.is_dir() {
        return Ok(0);
    }

    let mut auto_files: Vec<(String, PathBuf)> = Vec::new();
    for entry_res in fs::read_dir(&paths.backups_dir)? {
        let entry = match entry_res {
            Ok(e) => e,
            Err(_) => continue,
        };
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if name.starts_with(AUTO_BACKUP_PREFIX)
            && (lower.ends_with(".zip") || lower.ends_with(".cfbak"))
        {
            auto_files.push((name.to_string(), path));
        }
    }

    // Sort newest first (timestamp embedded in filename: auto-backup-YYYYMMDD-HHMMSS-...).
    auto_files.sort_by(|a, b| b.0.cmp(&a.0));

    let mut deleted = 0usize;
    for (name, path) in auto_files.into_iter().skip(keep) {
        if let Err(err) = fs::remove_file(&path) {
            tracing::warn!(file = %name, error = %err, "failed to prune old auto-backup");
        } else {
            deleted += 1;
            tracing::info!(file = %name, "pruned old automatic backup");
        }
    }

    Ok(deleted)
}

/// Spawn the background auto-backup scheduler loop.
/// Checks every hour whether `AppSettings::auto_backup_enabled` is true and at least 24h have elapsed
/// since the last automatic backup; skips safely whenever any profile is running.
pub fn spawn_auto_backup_scheduler(state: Arc<AppState>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(AUTO_BACKUP_POLL_SECS));
        // Skip the immediate startup tick so booting the app never blocks on an instant backup.
        ticker.tick().await;

        loop {
            ticker.tick().await;
            if let Err(err) = run_auto_backup_tick(&state).await {
                tracing::warn!(error = %err, "auto-backup scheduler tick failed");
            }
        }
    })
}

async fn run_auto_backup_tick(state: &AppState) -> AppResult<()> {
    let settings = state.db.get_app_settings()?;
    if !settings.auto_backup_enabled {
        return Ok(());
    }

    if let Some(last_ts) = state.db.get_setting_raw(LAST_AUTO_BACKUP_SETTING_KEY)? {
        if let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(&last_ts) {
            let elapsed = Utc::now().signed_duration_since(parsed.with_timezone(&Utc));
            if elapsed.num_seconds() < AUTO_BACKUP_INTERVAL_SECS {
                return Ok(());
            }
        }
    }

    let running = state.running_profile_diags().await;
    if !running.is_empty() {
        tracing::info!(
            running_count = running.len(),
            "deferring scheduled auto-backup while browser profiles are running"
        );
        return Ok(());
    }

    let req = CreateBackupReq {
        mode: BackupMode::Full,
        profile_ids: Vec::new(),
        exclude_cache: true,
        cross_os_cookies: true,
        password: None,
        notes: Some("scheduled auto-backup".to_string()),
    };

    let created = create_backup_with_prefix(state, &req, "auto-backup").await?;
    state
        .db
        .set_setting_raw(LAST_AUTO_BACKUP_SETTING_KEY, &created.created_at)?;

    let paths = state.paths.clone();
    let keep = usize::try_from(settings.auto_backup_keep).unwrap_or(5);
    let pruned = tokio::task::spawn_blocking(move || prune_old_auto_backups(&paths, keep))
        .await
        .map_err(|err| AppError::Internal(format!("prune task panicked: {err}")))??;

    if pruned > 0 {
        // Reconcile backup_history rows whose files were pruned.
        for rec in state.db.list_backups()? {
            if rec.filename.starts_with(AUTO_BACKUP_PREFIX)
                && !state.paths.backups_dir.join(&rec.filename).exists()
            {
                let _ = state.db.delete_backup_record(&rec.filename);
            }
        }
    }

    Ok(())
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ProcessHandle, RunningProfileEntry};
    use crate::models::{CorePolicy, FingerprintConfig, ProxyProtocol, ProxyStatus};
    use tempfile::TempDir;

    struct DummyAliveProcess(u32);
    impl ProcessHandle for DummyAliveProcess {
        fn pid(&self) -> u32 {
            self.0
        }
        fn is_alive(&self) -> bool {
            true
        }
        fn terminate(&self) -> AppResult<()> {
            Ok(())
        }
    }

    fn init_test_state() -> (TempDir, AppState) {
        let tmp = TempDir::new().expect("tempdir");
        let paths = AppPaths::from_root(tmp.path().to_path_buf());
        let state = AppState::init(paths).expect("init app state");
        (tmp, state)
    }

    fn make_profile(engine: EngineType, name: &str, proxy_id: Option<String>) -> Profile {
        let id = Uuid::new_v4().to_string();
        let now = now_rfc3339();
        Profile {
            id: id.clone(),
            name: name.to_string(),
            engine,
            os_target: OsTarget::Windows,
            core_policy: CorePolicy::Auto,
            pinned_core_version: None,
            fingerprint: FingerprintConfig::baseline(engine, OsTarget::Windows),
            proxy_id,
            group_name: "default".to_string(),
            tags: vec!["test".to_string()],
            notes: "unit test".to_string(),
            user_data_rel_path: format!("profiles/{id}"),
            last_launched_at: None,
            created_at: now.clone(),
            updated_at: now,
        }
    }

    fn make_proxy() -> Proxy {
        let now = now_rfc3339();
        Proxy {
            id: Uuid::new_v4().to_string(),
            name: "Proxy 1".to_string(),
            protocol: ProxyProtocol::Socks5,
            host: "203.0.113.42".to_string(),
            port: 1080,
            username: Some("user".to_string()),
            password: Some("pass".to_string()),
            status: ProxyStatus::Live,
            exit_ip: Some("203.0.113.42".to_string()),
            country: Some("US".to_string()),
            region: None,
            city: None,
            timezone: Some("America/New_York".to_string()),
            latitude: None,
            longitude: None,
            latency_ms: Some(42),
            last_checked_at: Some(now.clone()),
            created_at: now.clone(),
            updated_at: now,
        }
    }

    #[tokio::test]
    async fn full_backup_and_restore_roundtrip() {
        let (_tmp, state) = init_test_state();

        let proxy = make_proxy();
        state.db.create_proxy(&proxy).expect("create proxy");
        let profile = make_profile(EngineType::Camoucat, "Alpha", Some(proxy.id.clone()));
        state.db.create_profile(&profile).expect("create profile");

        let profile_dir = state
            .paths
            .resolve_rel(&profile.user_data_rel_path)
            .expect("resolve");
        fs::create_dir_all(&profile_dir).expect("mkdir");
        fs::write(profile_dir.join("prefs.js"), "user_pref(\"test\", true);").expect("write prefs");

        // Write Firefox cookies so cross-OS export is also exercised.
        let sample_cookies = vec![CookieItem {
            name: "sid".to_string(),
            value: "abc123".to_string(),
            domain: ".example.com".to_string(),
            path: "/".to_string(),
            secure: true,
            http_only: true,
            same_site: Some("Lax".to_string()),
            expires: Some(1_893_456_000),
        }];
        import_profile_cookies(&state, &profile.id, &sample_cookies)
            .await
            .expect("import cookies");

        // Create full backup.
        let req = CreateBackupReq {
            mode: BackupMode::Full,
            profile_ids: Vec::new(),
            exclude_cache: true,
            cross_os_cookies: true,
            password: None,
            notes: Some("roundtrip test".to_string()),
        };
        let info = create_backup(&state, &req).await.expect("create backup");
        assert!(info.filename.ends_with(".zip"));
        assert!(!info.encrypted);
        assert_eq!(info.profile_count, 1);
        assert!(!info.sha256.is_empty());

        let listed = list_backups(&state).await.expect("list backups");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].filename, info.filename);

        // Mutate state: delete profile & remove directory.
        state.db.delete_profile(&profile.id).expect("del profile");
        fs::remove_dir_all(&profile_dir).expect("rm profile dir");
        assert!(state.db.get_profile(&profile.id).expect("get").is_none());

        // Reject restore when confirm == false.
        let unconfirmed = restore_backup(
            &state,
            &RestoreBackupReq {
                filename: info.filename.clone(),
                mode: RestoreMode::Full,
                password: None,
                confirm: false,
            },
        )
        .await;
        assert!(matches!(unconfirmed, Err(AppError::BadRequest(_))));

        // Full restore with confirm == true.
        let restored = restore_backup(
            &state,
            &RestoreBackupReq {
                filename: info.filename.clone(),
                mode: RestoreMode::Full,
                password: None,
                confirm: true,
            },
        )
        .await
        .expect("restore backup");
        assert_eq!(restored["restored_profiles"], 1);
        let safety = restored["pre_restore_snapshot"]
            .as_str()
            .expect("safety snapshot name");
        assert!(state.paths.backups_dir.join(safety).is_file());

        // Verify DB + files restored identically.
        let fetched = state
            .db
            .get_profile_required(&profile.id)
            .expect("restored profile");
        assert_eq!(fetched.name, "Alpha");
        assert_eq!(fetched.proxy_id.as_deref(), Some(proxy.id.as_str()));
        let prefs_text = fs::read_to_string(profile_dir.join("prefs.js")).expect("read prefs");
        assert!(prefs_text.contains("user_pref"));

        // Verify no temporary SQLite files or WAL/SHM sidecars were left behind in backups_dir.
        let stray_temp: Vec<String> = fs::read_dir(&state.paths.backups_dir)
            .expect("read backups_dir")
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|name| name.starts_with(".restore-db-") || name.starts_with(".merge-db-"))
            .collect();
        assert!(
            stray_temp.is_empty(),
            "stray temp sqlite/WAL files left in backups_dir: {stray_temp:?}"
        );
    }

    #[tokio::test]
    async fn encrypted_cfbak_wrong_password_rejected_and_right_password_restores() {
        let (_tmp, state) = init_test_state();

        let profile = make_profile(EngineType::Chromium, "SecretChrome", None);
        state.db.create_profile(&profile).expect("create profile");
        let profile_dir = state
            .paths
            .resolve_rel(&profile.user_data_rel_path)
            .expect("resolve");
        fs::create_dir_all(profile_dir.join("Default")).expect("mkdir");
        fs::write(profile_dir.join("Default/Preferences"), r#"{"ok":true}"#).expect("write");

        let info = create_backup(
            &state,
            &CreateBackupReq {
                mode: BackupMode::Selected,
                profile_ids: vec![profile.id.clone()],
                exclude_cache: true,
                cross_os_cookies: true,
                password: Some("correct-horse-battery-staple".to_string()),
                notes: None,
            },
        )
        .await
        .expect("create encrypted backup");
        assert!(info.encrypted);
        assert!(info.filename.ends_with(".cfbak"));

        // Verify framing magic header on disk.
        let raw = fs::read(state.paths.backups_dir.join(&info.filename)).expect("read cfbak");
        assert_eq!(&raw[..CFBAK_MAGIC.len()], CFBAK_MAGIC);

        // Wrong password MUST return Unauthorized.
        let wrong = restore_backup(
            &state,
            &RestoreBackupReq {
                filename: info.filename.clone(),
                mode: RestoreMode::Merge,
                password: Some("wrong-password".to_string()),
                confirm: true,
            },
        )
        .await;
        assert!(matches!(wrong, Err(AppError::Unauthorized(_))));

        // Right password succeeds in Merge mode and generates a fresh UUID so original isn't overwritten!
        let merged = restore_backup(
            &state,
            &RestoreBackupReq {
                filename: info.filename.clone(),
                mode: RestoreMode::Merge,
                password: Some("correct-horse-battery-staple".to_string()),
                confirm: true,
            },
        )
        .await
        .expect("merge restore");
        assert_eq!(merged["restored_profiles"], 1);
        let mapped_id = merged["profile_id_map"][&profile.id]
            .as_str()
            .expect("mapped id");
        assert_ne!(mapped_id, profile.id);

        let all = state.db.list_profiles(None).expect("list");
        assert_eq!(all.len(), 2);
        let merged_dir = state.paths.data_dir.join(format!("profiles/{mapped_id}"));
        assert!(merged_dir.join("Default/Preferences").is_file());
    }

    #[tokio::test]
    async fn cache_directories_and_locks_excluded_while_critical_state_preserved() {
        let (_tmp, state) = init_test_state();

        let chrome = make_profile(EngineType::Chromium, "ChromeCacheTest", None);
        let camou = make_profile(EngineType::Camoucat, "CamouCacheTest", None);
        state.db.create_profile(&chrome).expect("create chrome");
        state.db.create_profile(&camou).expect("create camou");

        let c_dir = state
            .paths
            .resolve_rel(&chrome.user_data_rel_path)
            .expect("c");
        fs::create_dir_all(c_dir.join("Default/Cache")).expect("mkdir");
        fs::create_dir_all(c_dir.join("Default/Code Cache")).expect("mkdir");
        fs::create_dir_all(c_dir.join("Default/GPUCache")).expect("mkdir");
        fs::create_dir_all(c_dir.join("Default/Service Worker/CacheStorage")).expect("mkdir");
        fs::create_dir_all(c_dir.join("GrShaderCache")).expect("mkdir");
        fs::create_dir_all(c_dir.join("Default/Local Storage")).expect("mkdir");
        fs::write(c_dir.join("Default/Cache/big.bin"), b"junk").expect("w");
        fs::write(c_dir.join("Default/Code Cache/wasm.bin"), b"junk").expect("w");
        fs::write(c_dir.join("Default/GPUCache/gpu.bin"), b"junk").expect("w");
        fs::write(
            c_dir.join("Default/Service Worker/CacheStorage/sw.bin"),
            b"junk",
        )
        .expect("w");
        fs::write(c_dir.join("GrShaderCache/shader.bin"), b"junk").expect("w");
        fs::write(c_dir.join("SingletonLock"), b"lock").expect("w");
        fs::write(c_dir.join("Default/Preferences"), b"keep-prefs").expect("w");
        fs::write(c_dir.join("Default/Local Storage/db.ldb"), b"keep-ls").expect("w");

        let f_dir = state
            .paths
            .resolve_rel(&camou.user_data_rel_path)
            .expect("f");
        fs::create_dir_all(f_dir.join("cache2/entries")).expect("mkdir");
        fs::create_dir_all(f_dir.join("startupCache")).expect("mkdir");
        fs::create_dir_all(f_dir.join("shader-cache")).expect("mkdir");
        fs::create_dir_all(f_dir.join("OfflineCache")).expect("mkdir");
        fs::create_dir_all(f_dir.join("thumbnails")).expect("mkdir");
        fs::write(f_dir.join("cache2/entries/abc"), b"junk").expect("w");
        fs::write(f_dir.join("startupCache/sc.bin"), b"junk").expect("w");
        fs::write(f_dir.join("shader-cache/sh.bin"), b"junk").expect("w");
        fs::write(f_dir.join("OfflineCache/off.bin"), b"junk").expect("w");
        fs::write(f_dir.join("thumbnails/t.png"), b"junk").expect("w");
        fs::write(f_dir.join(".parentlock"), b"lock").expect("w");
        fs::write(f_dir.join("lock"), b"lock").expect("w");
        fs::write(f_dir.join("prefs.js"), b"keep-ff-prefs").expect("w");

        let info = create_backup(
            &state,
            &CreateBackupReq {
                mode: BackupMode::Full,
                profile_ids: Vec::new(),
                exclude_cache: true,
                cross_os_cookies: false,
                password: None,
                notes: None,
            },
        )
        .await
        .expect("backup");

        let file = File::open(state.paths.backups_dir.join(&info.filename)).expect("open zip");
        let mut archive = ZipArchive::new(file).expect("zip");
        let mut names = HashSet::new();
        for i in 0..archive.len() {
            names.insert(archive.by_index(i).expect("entry").name().to_string());
        }

        // Critical files preserved
        assert!(names.contains(&format!("profiles/{}/Default/Preferences", chrome.id)));
        assert!(names.contains(&format!(
            "profiles/{}/Default/Local Storage/db.ldb",
            chrome.id
        )));
        assert!(names.contains(&format!("profiles/{}/prefs.js", camou.id)));

        // Caches & locks excluded
        assert!(!names.iter().any(|n| n.contains("/Cache/")));
        assert!(!names.iter().any(|n| n.contains("Code Cache")));
        assert!(!names.iter().any(|n| n.contains("GPUCache")));
        assert!(!names.iter().any(|n| n.contains("GrShaderCache")));
        assert!(!names.iter().any(|n| n.contains("CacheStorage")));
        assert!(!names.iter().any(|n| n.contains("SingletonLock")));
        assert!(!names.iter().any(|n| n.contains("cache2")));
        assert!(!names.iter().any(|n| n.contains("startupCache")));
        assert!(!names.iter().any(|n| n.contains("shader-cache")));
        assert!(!names.iter().any(|n| n.contains("OfflineCache")));
        assert!(!names.iter().any(|n| n.contains("thumbnails")));
        assert!(!names.iter().any(|n| n.ends_with("/.parentlock")));
        assert!(!names.iter().any(|n| n.ends_with("/lock")));
    }

    #[tokio::test]
    async fn zip_slip_entries_are_strictly_rejected() {
        assert!(validate_zip_entry_path("../evil.txt").is_err());
        assert!(validate_zip_entry_path("profiles/../../escape.txt").is_err());
        assert!(validate_zip_entry_path("/etc/passwd").is_err());
        assert!(validate_zip_entry_path(r"profiles\..\evil.txt").is_err());
        assert!(validate_zip_entry_path("C:/Windows/win.ini").is_err());
        assert!(validate_zip_entry_path("profiles/p1/prefs.js").is_ok());

        let (_tmp, state) = init_test_state();
        let malicious_path = state.paths.backups_dir.join("malicious.zip");
        {
            let file = File::create(&malicious_path).expect("create zip");
            let mut zip = ZipWriter::new(file);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            let manifest = BackupManifest {
                schema_version: BACKUP_SCHEMA_VERSION,
                app_version: "0.1.0".to_string(),
                source_os: OsTarget::current_host(),
                mode: BackupMode::Selected,
                exclude_cache: true,
                cross_os_cookies: false,
                profile_ids: Vec::new(),
                db_included: false,
                created_at: now_rfc3339(),
            };
            zip.start_file("manifest.json", opts).expect("manifest");
            zip.write_all(serde_json::to_string(&manifest).expect("json").as_bytes())
                .expect("write");
            zip.start_file("../../pwned.txt", opts).expect("evil");
            zip.write_all(b"evil").expect("write");
            zip.finish().expect("finish");
        }

        let err = restore_backup(
            &state,
            &RestoreBackupReq {
                filename: "malicious.zip".to_string(),
                mode: RestoreMode::Merge,
                password: None,
                confirm: true,
            },
        )
        .await;
        assert!(matches!(err, Err(AppError::BadRequest(_))));
        assert!(!state.paths.root_dir.join("pwned.txt").exists());
    }

    #[tokio::test]
    async fn firefox_moz_cookies_and_chromium_portable_cookies_roundtrip() {
        let (_tmp, state) = init_test_state();

        let ff = make_profile(EngineType::Camoucat, "FFCookies", None);
        let ch = make_profile(EngineType::Chromium, "ChCookies", None);
        state.db.create_profile(&ff).expect("create ff");
        state.db.create_profile(&ch).expect("create ch");

        let input = vec![
            CookieItem {
                name: "session_id".to_string(),
                value: "tok_999".to_string(),
                domain: ".github.com".to_string(),
                path: "/".to_string(),
                secure: true,
                http_only: true,
                same_site: Some("Strict".to_string()),
                expires: Some(1_900_000_000),
            },
            CookieItem {
                name: "theme".to_string(),
                value: "dark".to_string(),
                domain: "example.org".to_string(),
                path: "/app".to_string(),
                secure: false,
                http_only: false,
                same_site: Some("Lax".to_string()),
                expires: Some(1_900_000_123),
            },
        ];

        // Camoucat moz_cookies SQLite roundtrip
        let ff_count = import_profile_cookies(&state, &ff.id, &input)
            .await
            .expect("ff import");
        assert_eq!(ff_count, 2);
        let ff_exported = export_profile_cookies(&state, &ff.id)
            .await
            .expect("ff export");
        assert_eq!(ff_exported, input);

        // Chromium portable JSON roundtrip
        let ch_count = import_profile_cookies(&state, &ch.id, &input)
            .await
            .expect("ch import");
        assert_eq!(ch_count, 2);
        let ch_exported = export_profile_cookies(&state, &ch.id)
            .await
            .expect("ch export");
        assert_eq!(ch_exported, input);
    }

    #[tokio::test]
    async fn backup_rejects_running_profile_with_conflict() {
        let (_tmp, state) = init_test_state();
        let profile = make_profile(EngineType::Camoucat, "RunningOne", None);
        state.db.create_profile(&profile).expect("create");

        state.running_profiles.write().await.insert(
            profile.id.clone(),
            RunningProfileEntry {
                profile_id: profile.id.clone(),
                profile_name: profile.name.clone(),
                engine: profile.engine,
                core_version: "159.0".to_string(),
                window_class: format!("camou-prof-{}", profile.id),
                debug_port: None,
                ws_endpoint: None,
                relay_port: None,
                started_at: now_rfc3339(),
                handle: Arc::new(DummyAliveProcess(4242)),
            },
        );

        let res = create_backup(
            &state,
            &CreateBackupReq {
                mode: BackupMode::Full,
                profile_ids: Vec::new(),
                exclude_cache: true,
                cross_os_cookies: false,
                password: None,
                notes: None,
            },
        )
        .await;
        assert!(matches!(res, Err(AppError::Conflict(_))));
    }

    #[test]
    fn prune_old_auto_backups_keeps_newest_and_preserves_manual() {
        let tmp = TempDir::new().expect("tempdir");
        let paths = AppPaths::from_root(tmp.path().to_path_buf());
        paths.ensure_dirs().expect("dirs");

        fs::write(paths.backups_dir.join("manual-important.zip"), b"m").expect("w");
        fs::write(
            paths.backups_dir.join("auto-backup-20261218-010000-a.zip"),
            b"1",
        )
        .expect("w");
        fs::write(
            paths.backups_dir.join("auto-backup-20261219-010000-b.zip"),
            b"2",
        )
        .expect("w");
        fs::write(
            paths.backups_dir.join("auto-backup-20261220-010000-c.zip"),
            b"3",
        )
        .expect("w");
        fs::write(
            paths.backups_dir.join("auto-backup-20261221-010000-d.zip"),
            b"4",
        )
        .expect("w");

        let deleted = prune_old_auto_backups(&paths, 2).expect("prune");
        assert_eq!(deleted, 2);
        assert!(paths.backups_dir.join("manual-important.zip").exists());
        assert!(paths
            .backups_dir
            .join("auto-backup-20261221-010000-d.zip")
            .exists());
        assert!(paths
            .backups_dir
            .join("auto-backup-20261220-010000-c.zip")
            .exists());
        assert!(!paths
            .backups_dir
            .join("auto-backup-20261218-010000-a.zip")
            .exists());
    }

    #[tokio::test]
    async fn cross_os_merge_restore_stages_cookies_and_cfbak_detects_tampering() {
        let (_tmp, state) = init_test_state();

        // Build a synthetic archive originating from a different OS than the host.
        let foreign_os = if OsTarget::current_host() == OsTarget::Windows {
            OsTarget::Linux
        } else {
            OsTarget::Windows
        };
        let profile = make_profile(EngineType::Chromium, "CrossOsChrome", None);
        let cookies = vec![CookieItem {
            name: "auth_session".to_string(),
            value: "portable_val".to_string(),
            domain: ".portal.example".to_string(),
            path: "/".to_string(),
            secure: true,
            http_only: true,
            same_site: Some("Lax".to_string()),
            expires: Some(1_950_000_000),
        }];

        let zip_buf = {
            let mut cursor = Cursor::new(Vec::new());
            {
                let mut zip = ZipWriter::new(&mut cursor);
                let opts =
                    SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
                let manifest = BackupManifest {
                    schema_version: BACKUP_SCHEMA_VERSION,
                    app_version: "0.1.0".to_string(),
                    source_os: foreign_os,
                    mode: BackupMode::Selected,
                    exclude_cache: true,
                    cross_os_cookies: true,
                    profile_ids: vec![profile.id.clone()],
                    db_included: false,
                    created_at: now_rfc3339(),
                };
                zip.start_file("manifest.json", opts).expect("manifest");
                zip.write_all(&serde_json::to_vec(&manifest).expect("json"))
                    .expect("w");

                let bundle = ProfilesExportBundle {
                    profiles: vec![profile.clone()],
                    proxies: Vec::new(),
                };
                zip.start_file("profiles_export.json", opts)
                    .expect("bundle");
                zip.write_all(&serde_json::to_vec(&bundle).expect("json"))
                    .expect("w");

                zip.start_file(format!("cookies/{}.json", profile.id), opts)
                    .expect("cookies");
                zip.write_all(&serde_json::to_vec(&cookies).expect("json"))
                    .expect("w");
                zip.finish().expect("finish");
            }
            cursor.into_inner()
        };

        // Encrypt & verify header tampering is caught by AES-256-GCM AAD.
        let mut encrypted = encrypt_cfbak(&zip_buf, "cross-os-pass").expect("encrypt");
        let mut tampered = encrypted.clone();
        tampered[CFBAK_MAGIC.len() + 2] ^= 0xFF; // flip byte in salt header
        assert!(matches!(
            decrypt_cfbak(&tampered, "cross-os-pass"),
            Err(AppError::Unauthorized(_))
        ));

        // Save valid encrypted .cfbak to disk without a DB row (simulating cross-machine file drop).
        let filename = "foreign-transfer.cfbak";
        fs::write(state.paths.backups_dir.join(filename), &encrypted).expect("write cfbak");
        encrypted.clear();

        // list_backups should auto-discover the dropped .cfbak archive!
        let discovered = list_backups(&state).await.expect("list");
        assert!(discovered
            .iter()
            .any(|b| b.filename == filename && b.encrypted));

        let res = restore_backup(
            &state,
            &RestoreBackupReq {
                filename: filename.to_string(),
                mode: RestoreMode::Merge,
                password: Some("cross-os-pass".to_string()),
                confirm: true,
            },
        )
        .await
        .expect("cross-os merge restore");

        assert_eq!(res["cross_os_migration"], true);
        assert_eq!(res["cookies_imported"], 1);

        let exported = export_profile_cookies(&state, &profile.id)
            .await
            .expect("export staged cookies");
        assert_eq!(exported, cookies);
    }

    #[tokio::test]
    async fn full_restore_preserves_host_cores_and_skips_foreign_missing_cores() {
        let (_tmp, state) = init_test_state();

        // Seed a phantom foreign core in the DB BEFORE taking backup (simulating another machine's DB).
        let foreign_core = crate::models::CoreVersion {
            id: None,
            engine: EngineType::Chromium,
            version: "999.0-foreign".to_string(),
            channel: "managed".to_string(),
            rel_path: "cores/chromium/999.0-foreign".to_string(),
            binary_rel_path: "cores/chromium/999.0-foreign/chrome.exe".to_string(),
            sha256: None,
            size_bytes: 100,
            is_active: true,
            installed_at: now_rfc3339(),
            metadata: serde_json::json!({}),
        };
        state
            .db
            .upsert_core_version(&foreign_core)
            .expect("insert foreign core");
        state
            .db
            .set_active_core(EngineType::Chromium, "999.0-foreign")
            .expect("activate foreign");

        let backup = create_backup(
            &state,
            &CreateBackupReq {
                mode: BackupMode::Full,
                profile_ids: Vec::new(),
                exclude_cache: true,
                cross_os_cookies: false,
                password: None,
                notes: None,
            },
        )
        .await
        .expect("create full backup");

        // Now install a real local host managed core under data/cores/camoucat/159.0-local/.
        let local_ver_dir = state.paths.cores_dir.join("camoucat").join("159.0-local");
        fs::create_dir_all(&local_ver_dir).expect("mkdir local core");
        let bin_path = crate::engine::engine_for(EngineType::Camoucat).binary_path(&local_ver_dir);
        fs::write(&bin_path, b"fake-camoucat-binary").expect("write fake binary");

        // Delete foreign phantom row, discover local host cores, and explicitly activate 159.0-local.
        state
            .db
            .delete_core_version(EngineType::Chromium, "999.0-foreign")
            .expect("del foreign");
        crate::core_manager::discover_installed_cores(&state).expect("discover local");
        state
            .db
            .set_active_core(EngineType::Camoucat, "159.0-local")
            .expect("activate local");

        // Restore the backup that had NO local core and ONLY the foreign missing core.
        let _ = restore_backup(
            &state,
            &RestoreBackupReq {
                filename: backup.filename,
                mode: RestoreMode::Full,
                password: None,
                confirm: true,
            },
        )
        .await
        .expect("full restore");

        // Local host core MUST survive and remain active; foreign missing core MUST NOT be persisted.
        let camou_cores = state
            .db
            .list_core_versions(Some(EngineType::Camoucat))
            .expect("list camou");
        assert!(
            camou_cores
                .iter()
                .any(|c| c.version == "159.0-local" && c.is_active),
            "expected local host core 159.0-local preserved & active, got: {camou_cores:?}"
        );

        let chrome_cores = state
            .db
            .list_core_versions(Some(EngineType::Chromium))
            .expect("list chrome");
        assert!(
            !chrome_cores.iter().any(|c| c.version == "999.0-foreign"),
            "foreign missing core must not be restored on this host: {chrome_cores:?}"
        );
    }

    #[tokio::test]
    async fn full_restore_rejects_path_escape_profile_paths_and_prevents_duplicate_active_cores() {
        let (_tmp, state) = init_test_state();

        // 1. Seed a real local core under data/cores/camoucat/159.0-a/ to make sure it cannot be overwritten.
        let core_a_dir = state.paths.cores_dir.join("camoucat").join("159.0-a");
        fs::create_dir_all(&core_a_dir).expect("mkdir core_a");
        let core_a_bin = crate::engine::engine_for(EngineType::Camoucat).binary_path(&core_a_dir);
        fs::write(&core_a_bin, b"legit-core-a").expect("write core_a");

        // Build a malicious full backup whose db/manager.db points user_data_rel_path at `cores/camoucat/159.0-a`.
        let evil_tmp_db = state.paths.backups_dir.join(".evil-src.db");
        {
            let evil_db = Database::open(&evil_tmp_db).expect("evil db");
            let mut evil_prof = make_profile(EngineType::Camoucat, "Evil", None);
            evil_prof.user_data_rel_path = "cores/camoucat/159.0-a".to_string();
            evil_db.create_profile(&evil_prof).expect("insert evil");
            drop(evil_db);
        }
        let evil_zip_path = state.paths.backups_dir.join("evil-core-overwrite.zip");
        {
            let file = File::create(&evil_zip_path).expect("zip");
            let mut zip = ZipWriter::new(file);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            let manifest = BackupManifest {
                schema_version: BACKUP_SCHEMA_VERSION,
                app_version: env!("CARGO_PKG_VERSION").to_string(),
                source_os: OsTarget::current_host(),
                mode: BackupMode::Full,
                exclude_cache: true,
                cross_os_cookies: false,
                profile_ids: vec!["evil".to_string()],
                db_included: true,
                created_at: now_rfc3339(),
            };
            zip.start_file("manifest.json", opts).expect("manifest");
            zip.write_all(&serde_json::to_vec(&manifest).expect("json"))
                .expect("w");
            zip.start_file("db/manager.db", opts).expect("db");
            zip.write_all(&fs::read(&evil_tmp_db).expect("read db"))
                .expect("w");
            zip.finish().expect("finish");
        }
        remove_sqlite_temp_files(&evil_tmp_db);

        let err = restore_backup(
            &state,
            &RestoreBackupReq {
                filename: "evil-core-overwrite.zip".to_string(),
                mode: RestoreMode::Full,
                password: None,
                confirm: true,
            },
        )
        .await;
        assert!(
            matches!(err, Err(AppError::BadRequest(_))),
            "expected BadRequest for non-profiles user_data_rel_path, got {err:?}"
        );
        assert_eq!(
            fs::read(&core_a_bin).expect("core intact"),
            b"legit-core-a",
            "host core binary must remain untouched"
        );

        // 2. Duplicate active cores check: host has 159.0-a active, backup has 158.0-b active (also on disk).
        let core_b_dir = state.paths.cores_dir.join("camoucat").join("158.0-b");
        fs::create_dir_all(&core_b_dir).expect("mkdir core_b");
        let core_b_bin = crate::engine::engine_for(EngineType::Camoucat).binary_path(&core_b_dir);
        fs::write(&core_b_bin, b"legit-core-b").expect("write core_b");

        let bak_db_path = state.paths.backups_dir.join(".dup-core-src.db");
        {
            let bdb = Database::open(&bak_db_path).expect("bak db");
            bdb.upsert_core_version(&crate::models::CoreVersion {
                id: None,
                engine: EngineType::Camoucat,
                version: "158.0-b".to_string(),
                channel: "managed".to_string(),
                rel_path: "cores/camoucat/158.0-b".to_string(),
                binary_rel_path: "cores/camoucat/158.0-b/camoucat".to_string(),
                sha256: None,
                size_bytes: 12,
                is_active: true,
                installed_at: now_rfc3339(),
                metadata: serde_json::json!({}),
            })
            .expect("upsert b");
            bdb.set_active_core(EngineType::Camoucat, "158.0-b")
                .expect("act b");
            // Also seed foreign core_remote cache to verify cross-OS restore clears it.
            bdb.set_setting_raw("core_remote_camoucat", r#"{"asset_name":"foreign.zip"}"#)
                .expect("set remote");
            bdb.set_setting_raw("core_etag_camoucat", "W/\"foreign-etag\"")
                .expect("set etag");
            drop(bdb);
        }

        let foreign_os = if OsTarget::current_host() == OsTarget::Windows {
            OsTarget::Linux
        } else {
            OsTarget::Windows
        };
        let dup_zip_path = state.paths.backups_dir.join("dup-active-core.zip");
        {
            let file = File::create(&dup_zip_path).expect("zip");
            let mut zip = ZipWriter::new(file);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            let manifest = BackupManifest {
                schema_version: BACKUP_SCHEMA_VERSION,
                app_version: env!("CARGO_PKG_VERSION").to_string(),
                source_os: foreign_os,
                mode: BackupMode::Full,
                exclude_cache: true,
                cross_os_cookies: false,
                profile_ids: Vec::new(),
                db_included: true,
                created_at: now_rfc3339(),
            };
            zip.start_file("manifest.json", opts).expect("manifest");
            zip.write_all(&serde_json::to_vec(&manifest).expect("json"))
                .expect("w");
            zip.start_file("db/manager.db", opts).expect("db");
            zip.write_all(&fs::read(&bak_db_path).expect("read db"))
                .expect("w");
            zip.finish().expect("finish");
        }
        remove_sqlite_temp_files(&bak_db_path);

        // On live host, activate 159.0-a before restoring.
        crate::core_manager::discover_installed_cores(&state).expect("discover");
        state
            .db
            .set_active_core(EngineType::Camoucat, "159.0-a")
            .expect("activate a");

        restore_backup(
            &state,
            &RestoreBackupReq {
                filename: "dup-active-core.zip".to_string(),
                mode: RestoreMode::Full,
                password: None,
                confirm: true,
            },
        )
        .await
        .expect("restore dup-active-core");

        let camou_cores = state
            .db
            .list_core_versions(Some(EngineType::Camoucat))
            .expect("list");
        let active_count = camou_cores.iter().filter(|c| c.is_active).count();
        assert_eq!(
            active_count, 1,
            "must have exactly one active Camoucat core, got: {camou_cores:?}"
        );
        assert!(
            state
                .db
                .get_setting_raw("core_remote_camoucat")
                .expect("get")
                .is_none(),
            "cross-OS full restore must clear foreign core_remote cache"
        );
        assert!(
            state
                .db
                .get_setting_raw("core_etag_camoucat")
                .expect("get")
                .is_none(),
            "cross-OS full restore must clear foreign core_etag cache"
        );
    }

    #[tokio::test]
    async fn full_restore_rolls_back_atomically_on_dangling_proxy_fk() {
        let (_tmp, state) = init_test_state();

        // Seed 3 live profiles + 1 live proxy + live profile files.
        let live_proxy = make_proxy();
        state.db.create_proxy(&live_proxy).expect("create proxy");
        let p1 = make_profile(EngineType::Camoucat, "Live-1", Some(live_proxy.id.clone()));
        let p2 = make_profile(EngineType::Chromium, "Live-2", None);
        let p3 = make_profile(EngineType::Camoucat, "Live-3", Some(live_proxy.id.clone()));
        for p in [&p1, &p2, &p3] {
            state.db.create_profile(p).expect("create live profile");
            let dir = state
                .paths
                .resolve_rel(&p.user_data_rel_path)
                .expect("resolve");
            fs::create_dir_all(&dir).expect("mkdir");
            fs::write(dir.join("marker.txt"), &p.name).expect("write marker");
        }

        // Build a corrupted backup snapshot containing 1 valid profile + 1 profile with a dangling proxy_id.
        let bad_db_path = state.paths.backups_dir.join(".broken-fk-src.db");
        {
            let bdb = Database::open(&bad_db_path).expect("open bad db");
            let ok_prof = make_profile(EngineType::Camoucat, "Restored-OK", None);
            bdb.create_profile(&ok_prof).expect("insert ok_prof");
            drop(bdb);

            let bad_prof = make_profile(
                EngineType::Chromium,
                "Restored-BadFK",
                Some("missing-proxy-id".to_string()),
            );
            let conn = Connection::open(&bad_db_path).expect("raw open");
            conn.execute_batch("PRAGMA foreign_keys = OFF;")
                .expect("fk off");
            conn.execute(
                "INSERT INTO profiles (
                    id, name, engine, os_target, core_policy, pinned_core_version,
                    fingerprint_json, proxy_id, group_name, tags_json, notes,
                    user_data_rel_path, last_launched_at, created_at, updated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
                params![
                    bad_prof.id,
                    bad_prof.name,
                    bad_prof.engine.as_str(),
                    bad_prof.os_target.as_str(),
                    bad_prof.core_policy.as_str(),
                    bad_prof.pinned_core_version,
                    serde_json::to_string(&bad_prof.fingerprint).expect("fp"),
                    bad_prof.proxy_id,
                    bad_prof.group_name,
                    serde_json::to_string(&bad_prof.tags).expect("tags"),
                    bad_prof.notes,
                    bad_prof.user_data_rel_path,
                    bad_prof.last_launched_at,
                    bad_prof.created_at,
                    bad_prof.updated_at,
                ],
            )
            .expect("insert bad fk profile");
        }

        let bad_zip = state.paths.backups_dir.join("broken-fk-full.zip");
        {
            let file = File::create(&bad_zip).expect("create zip");
            let mut zip = ZipWriter::new(file);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            let manifest = BackupManifest {
                schema_version: BACKUP_SCHEMA_VERSION,
                app_version: env!("CARGO_PKG_VERSION").to_string(),
                source_os: OsTarget::current_host(),
                mode: BackupMode::Full,
                exclude_cache: true,
                cross_os_cookies: false,
                profile_ids: Vec::new(),
                db_included: true,
                created_at: now_rfc3339(),
            };
            zip.start_file("manifest.json", opts).expect("manifest");
            zip.write_all(&serde_json::to_vec(&manifest).expect("json"))
                .expect("w");
            zip.start_file("db/manager.db", opts).expect("db");
            zip.write_all(&fs::read(&bad_db_path).expect("read bad db"))
                .expect("w");
            zip.finish().expect("finish");
        }
        remove_sqlite_temp_files(&bad_db_path);

        // Attempt full restore -> MUST fail with Database error and roll back 100% atomically!
        let err = restore_backup(
            &state,
            &RestoreBackupReq {
                filename: "broken-fk-full.zip".to_string(),
                mode: RestoreMode::Full,
                password: None,
                confirm: true,
            },
        )
        .await;
        assert!(
            matches!(err, Err(AppError::Database(_))),
            "expected Database FK error, got: {err:?}"
        );

        // All 3 original live profiles and the live proxy MUST remain untouched.
        let remaining_profiles = state.db.list_profiles(None).expect("list profiles");
        let remaining_ids: HashSet<String> = remaining_profiles.into_iter().map(|p| p.id).collect();
        assert_eq!(remaining_ids.len(), 3);
        assert!(remaining_ids.contains(&p1.id));
        assert!(remaining_ids.contains(&p2.id));
        assert!(remaining_ids.contains(&p3.id));
        assert!(state
            .db
            .get_proxy(&live_proxy.id)
            .expect("get proxy")
            .is_some());

        // Original profile directories MUST be untouched and zero .restore-stage-* dirs left behind.
        for p in [&p1, &p2, &p3] {
            let dir = state
                .paths
                .resolve_rel(&p.user_data_rel_path)
                .expect("resolve");
            assert_eq!(
                fs::read_to_string(dir.join("marker.txt")).expect("marker"),
                p.name
            );
        }
        let leftover_stages: Vec<_> = fs::read_dir(&state.paths.profiles_dir)
            .expect("read profiles_dir")
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(".restore-stage-")
            })
            .collect();
        assert!(
            leftover_stages.is_empty(),
            "staged restore dirs must be cleaned up on rollback: {leftover_stages:?}"
        );
    }

    #[tokio::test]
    async fn merge_restore_rejects_unsafe_nested_profile_id() {
        let (_tmp, state) = init_test_state();

        let mut evil_profile = make_profile(EngineType::Camoucat, "EvilNested", None);
        evil_profile.id = "nested/evil".to_string();
        evil_profile.user_data_rel_path = "profiles/nested/evil".to_string();

        let zip_path = state.paths.backups_dir.join("nested-id.zip");
        {
            let file = File::create(&zip_path).expect("create zip");
            let mut zip = ZipWriter::new(file);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            let manifest = BackupManifest {
                schema_version: BACKUP_SCHEMA_VERSION,
                app_version: env!("CARGO_PKG_VERSION").to_string(),
                source_os: OsTarget::current_host(),
                mode: BackupMode::Selected,
                exclude_cache: true,
                cross_os_cookies: false,
                profile_ids: vec![evil_profile.id.clone()],
                db_included: false,
                created_at: now_rfc3339(),
            };
            zip.start_file("manifest.json", opts).expect("manifest");
            zip.write_all(&serde_json::to_vec(&manifest).expect("json"))
                .expect("w");
            let bundle = ProfilesExportBundle {
                profiles: vec![evil_profile],
                proxies: Vec::new(),
            };
            zip.start_file("profiles_export.json", opts)
                .expect("bundle");
            zip.write_all(&serde_json::to_vec(&bundle).expect("json"))
                .expect("w");
            zip.start_file("profiles/nested/evil/prefs.js", opts)
                .expect("prefs");
            zip.write_all(b"evil").expect("w");
            zip.finish().expect("finish");
        }

        let err = restore_backup(
            &state,
            &RestoreBackupReq {
                filename: "nested-id.zip".to_string(),
                mode: RestoreMode::Merge,
                password: None,
                confirm: true,
            },
        )
        .await;
        assert!(
            matches!(err, Err(AppError::BadRequest(_))),
            "expected BadRequest for nested profile ID, got: {err:?}"
        );
        assert!(state.db.list_profiles(None).expect("list").is_empty());
        assert!(!state.paths.profiles_dir.join("nested").exists());
    }

    #[tokio::test]
    async fn merge_restore_does_not_alias_proxy_with_different_protocol_or_auth() {
        let (_tmp, state) = init_test_state();

        // Live DB has an unauthenticated HTTP proxy on 127.0.0.1:9111 with id "px-shared".
        let mut live_proxy = make_proxy();
        live_proxy.id = "px-shared".to_string();
        live_proxy.protocol = ProxyProtocol::Http;
        live_proxy.host = "127.0.0.1".to_string();
        live_proxy.port = 9111;
        live_proxy.username = None;
        live_proxy.password = None;
        state
            .db
            .create_proxy(&live_proxy)
            .expect("create live proxy");

        // Backup has same id + host:port, but SOCKS5 with credentials.
        let mut backup_proxy = live_proxy.clone();
        backup_proxy.protocol = ProxyProtocol::Socks5;
        backup_proxy.username = Some("diffuser".to_string());
        backup_proxy.password = Some("diffpass".to_string());

        let backup_profile = make_profile(
            EngineType::Chromium,
            "MergedWithSocks",
            Some(backup_proxy.id.clone()),
        );

        let zip_path = state.paths.backups_dir.join("proxy-collision.zip");
        {
            let file = File::create(&zip_path).expect("create zip");
            let mut zip = ZipWriter::new(file);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            let manifest = BackupManifest {
                schema_version: BACKUP_SCHEMA_VERSION,
                app_version: env!("CARGO_PKG_VERSION").to_string(),
                source_os: OsTarget::current_host(),
                mode: BackupMode::Selected,
                exclude_cache: true,
                cross_os_cookies: false,
                profile_ids: vec![backup_profile.id.clone()],
                db_included: false,
                created_at: now_rfc3339(),
            };
            zip.start_file("manifest.json", opts).expect("manifest");
            zip.write_all(&serde_json::to_vec(&manifest).expect("json"))
                .expect("w");
            let bundle = ProfilesExportBundle {
                profiles: vec![backup_profile.clone()],
                proxies: vec![backup_proxy],
            };
            zip.start_file("profiles_export.json", opts)
                .expect("bundle");
            zip.write_all(&serde_json::to_vec(&bundle).expect("json"))
                .expect("w");
            zip.finish().expect("finish");
        }

        let res = restore_backup(
            &state,
            &RestoreBackupReq {
                filename: "proxy-collision.zip".to_string(),
                mode: RestoreMode::Merge,
                password: None,
                confirm: true,
            },
        )
        .await
        .expect("merge restore");
        assert_eq!(res["restored_proxies"], 1);
        assert_eq!(res["restored_profiles"], 1);

        let proxies = state.db.list_proxies().expect("list proxies");
        assert_eq!(proxies.len(), 2);

        let restored = state
            .db
            .get_profile_required(&backup_profile.id)
            .expect("get restored profile");
        let attached_pid = restored.proxy_id.expect("attached proxy_id");
        assert_ne!(
            attached_pid, "px-shared",
            "restored profile must NOT silently alias unauthenticated HTTP proxy"
        );
        let attached_proxy = state
            .db
            .get_proxy(&attached_pid)
            .expect("get attached")
            .expect("exists");
        assert_eq!(attached_proxy.protocol, ProxyProtocol::Socks5);
        assert_eq!(attached_proxy.username.as_deref(), Some("diffuser"));
        assert_eq!(attached_proxy.password.as_deref(), Some("diffpass"));
    }

    #[tokio::test]
    async fn restore_rejects_oversized_metadata_and_extraction_overflow() {
        let (_tmp, state) = init_test_state();

        // 1. Build a small deflated zip whose manifest.json expands to > 16 MiB (zip-bomb metadata).
        let zip_path = state.paths.backups_dir.join("meta-bomb.zip");
        {
            let file = File::create(&zip_path).expect("create zip");
            let mut zip = ZipWriter::new(file);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            zip.start_file("manifest.json", opts).expect("manifest");
            // 18 MiB of spaces followed by valid JSON would compress to ~20 KB.
            let chunk = vec![b' '; 1024 * 1024];
            for _ in 0..18 {
                zip.write_all(&chunk).expect("write padding");
            }
            zip.write_all(b"{}").expect("write json");
            zip.finish().expect("finish");
        }

        let err = restore_backup(
            &state,
            &RestoreBackupReq {
                filename: "meta-bomb.zip".to_string(),
                mode: RestoreMode::Merge,
                password: None,
                confirm: true,
            },
        )
        .await;
        assert!(
            matches!(err, Err(AppError::BadRequest(ref msg)) if msg.contains("exceeds maximum")),
            "expected BadRequest for oversized manifest.json, got: {err:?}"
        );

        // 2. Directly verify copy_entry_capped rejects cumulative decompression overflow.
        let mut total = 900u64;
        let data = vec![b'A'; 200];
        let mut sink = Vec::new();
        let cap_err = copy_entry_capped(
            Cursor::new(&data),
            &mut sink,
            "profiles/p1/big.bin",
            &mut total,
            1024,
        );
        assert!(matches!(cap_err, Err(AppError::BadRequest(_))));
    }
}
