use std::path::Path;
use std::str::FromStr;
use std::sync::Mutex;

use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::error::{AppError, AppResult};
use crate::models::{
    now_rfc3339, AppSettings, BackupInfo, BackupMode, CorePolicy, CoreVersion, EngineType,
    FingerprintConfig, OsTarget, Profile, Proxy, ProxyProtocol, ProxyStatus,
};

const MIGRATIONS: &[(i32, &str)] = &[(1, include_str!("../migrations/0001_init.sql"))];
const APP_SETTINGS_KEY: &str = "app_settings";

/// Optional filter criteria for `Database::list_profiles`.
#[derive(Debug, Clone, Default)]
pub struct ProfileFilter {
    pub engine: Option<EngineType>,
    pub group_name: Option<String>,
    pub search: Option<String>,
}

/// Atomic payload for `Database::apply_full_restore_tx`.
///
/// All deletes and inserts execute inside a single SQLite transaction so any failure
/// (such as a dangling foreign key, unique path collision, or serialization error) rolls back
/// cleanly, leaving live profiles, proxies, cores, settings, and backup history untouched.
#[derive(Debug, Clone, Default)]
pub struct FullRestorePlan {
    pub proxies: Vec<Proxy>,
    pub profiles: Vec<Profile>,
    /// Existing stale host `(engine, version)` core rows to remove.
    pub delete_cores: Vec<(EngineType, String)>,
    /// Valid host-present cores from backup to upsert (normalized with `is_active = 0`;
    /// activation is handled exclusively via `activate_cores`).
    pub upsert_cores: Vec<CoreVersion>,
    /// `(engine, version)` cores to activate (at most one per engine).
    pub activate_cores: Vec<(EngineType, String)>,
    /// Settings key/value pairs to upsert.
    pub upsert_settings: Vec<(String, String)>,
    /// Settings keys to delete (e.g., stale cross-OS core release cache keys).
    pub delete_settings: Vec<String>,
    /// Backup history entries to insert if their filename is not already present.
    pub insert_missing_backups: Vec<BackupInfo>,
}

/// Result payload written back to SQLite after checking a proxy.
#[derive(Debug, Clone)]
pub struct ProxyCheckUpdate {
    pub status: ProxyStatus,
    pub exit_ip: Option<String>,
    pub country: Option<String>,
    pub region: Option<String>,
    pub city: Option<String>,
    pub timezone: Option<String>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub latency_ms: Option<u64>,
    pub checked_at: String,
}

/// Thread-safe SQLite database handle with WAL mode, foreign keys, and versioned migrations.
pub struct Database {
    conn: Mutex<Connection>,
}

impl Database {
    /// Open or create a persistent SQLite database at `path` and run pending migrations.
    pub fn open(path: &Path) -> AppResult<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
        )?;
        let db = Self {
            conn: Mutex::new(conn),
        };
        db.migrate()?;
        Ok(db)
    }

    /// Open an isolated in-memory SQLite database (primarily for tests) and run migrations.
    pub fn open_in_memory() -> AppResult<Self> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        let db = Self {
            conn: Mutex::new(conn),
        };
        db.migrate()?;
        Ok(db)
    }

    fn lock(&self) -> AppResult<std::sync::MutexGuard<'_, Connection>> {
        self.conn
            .lock()
            .map_err(|_| AppError::Internal("database mutex poisoned".to_string()))
    }

    /// Execute any unapplied SQL migrations based on `PRAGMA user_version`.
    pub fn migrate(&self) -> AppResult<()> {
        let mut conn = self.lock()?;
        let current_version: i32 = conn.query_row("PRAGMA user_version;", [], |row| row.get(0))?;

        for &(version, sql) in MIGRATIONS {
            if version > current_version {
                let tx = conn.transaction()?;
                tx.execute_batch(sql)?;
                tx.pragma_update(None, "user_version", version)?;
                tx.commit()?;
            }
        }
        Ok(())
    }

    /// Return the current SQLite `PRAGMA user_version`.
    pub fn schema_version(&self) -> AppResult<i32> {
        let conn = self.lock()?;
        let version: i32 = conn.query_row("PRAGMA user_version;", [], |row| row.get(0))?;
        Ok(version)
    }

    /// Create a consistent hot-backup copy of the database using `VACUUM INTO`.
    /// Safe while running in WAL mode without corrupting the live database.
    pub fn vacuum_into(&self, dest: &Path) -> AppResult<()> {
        if dest.exists() {
            std::fs::remove_file(dest)?;
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let dest_str = dest
            .to_str()
            .ok_or_else(|| AppError::BadRequest("backup path must be valid UTF-8".to_string()))?;
        let conn = self.lock()?;
        conn.execute("VACUUM INTO ?1", params![dest_str])?;
        Ok(())
    }

    // ========================================================================
    // Profiles CRUD
    // ========================================================================

    pub fn create_profile(&self, profile: &Profile) -> AppResult<()> {
        let conn = self.lock()?;
        insert_profile_stmt(&conn, profile)?;
        Ok(())
    }

    pub fn get_profile(&self, id: &str) -> AppResult<Option<Profile>> {
        let conn = self.lock()?;
        let row = conn
            .query_row(
                "SELECT id, name, engine, os_target, core_policy, pinned_core_version,
                        fingerprint_json, proxy_id, group_name, tags_json, notes,
                        user_data_rel_path, last_launched_at, created_at, updated_at
                 FROM profiles WHERE id = ?1",
                params![id],
                row_to_profile,
            )
            .optional()?;
        match row {
            Some(parsed) => Ok(Some(parsed?)),
            None => Ok(None),
        }
    }

    pub fn get_profile_required(&self, id: &str) -> AppResult<Profile> {
        self.get_profile(id)?
            .ok_or_else(|| AppError::NotFound(format!("profile {id}")))
    }

    pub fn list_profiles(&self, filter: Option<&ProfileFilter>) -> AppResult<Vec<Profile>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, name, engine, os_target, core_policy, pinned_core_version,
                    fingerprint_json, proxy_id, group_name, tags_json, notes,
                    user_data_rel_path, last_launched_at, created_at, updated_at
             FROM profiles
             ORDER BY created_at DESC",
        )?;

        let rows = stmt.query_map([], row_to_profile)?;
        let mut profiles = Vec::new();
        for row in rows {
            let profile = row??;
            if let Some(f) = filter {
                if let Some(engine) = f.engine {
                    if profile.engine != engine {
                        continue;
                    }
                }
                if let Some(group) = f.group_name.as_deref() {
                    if !group.is_empty() && profile.group_name != group {
                        continue;
                    }
                }
                if let Some(q) = f.search.as_deref() {
                    let needle = q.trim().to_ascii_lowercase();
                    if !needle.is_empty() {
                        let haystack_match = profile.name.to_ascii_lowercase().contains(&needle)
                            || profile.notes.to_ascii_lowercase().contains(&needle)
                            || profile.group_name.to_ascii_lowercase().contains(&needle)
                            || profile
                                .tags
                                .iter()
                                .any(|t| t.to_ascii_lowercase().contains(&needle));
                        if !haystack_match {
                            continue;
                        }
                    }
                }
            }
            profiles.push(profile);
        }
        Ok(profiles)
    }

    pub fn list_auto_profiles_by_engine(&self, engine: EngineType) -> AppResult<Vec<Profile>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, name, engine, os_target, core_policy, pinned_core_version,
                    fingerprint_json, proxy_id, group_name, tags_json, notes,
                    user_data_rel_path, last_launched_at, created_at, updated_at
             FROM profiles
             WHERE engine = ?1 AND core_policy = 'auto'",
        )?;

        let rows = stmt.query_map(params![engine.as_str()], row_to_profile)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    pub fn update_profile(&self, profile: &Profile) -> AppResult<()> {
        let conn = self.lock()?;
        let fp_json = serde_json::to_string(&profile.fingerprint)?;
        let tags_json = serde_json::to_string(&profile.tags)?;

        let affected = conn.execute(
            "UPDATE profiles
             SET name = ?1,
                 engine = ?2,
                 os_target = ?3,
                 core_policy = ?4,
                 pinned_core_version = ?5,
                 fingerprint_json = ?6,
                 proxy_id = ?7,
                 group_name = ?8,
                 tags_json = ?9,
                 notes = ?10,
                 user_data_rel_path = ?11,
                 last_launched_at = ?12,
                 updated_at = ?13
             WHERE id = ?14",
            params![
                profile.name,
                profile.engine.as_str(),
                profile.os_target.as_str(),
                profile.core_policy.as_str(),
                profile.pinned_core_version,
                fp_json,
                profile.proxy_id,
                profile.group_name,
                tags_json,
                profile.notes,
                profile.user_data_rel_path,
                profile.last_launched_at,
                profile.updated_at,
                profile.id,
            ],
        )?;
        if affected == 0 {
            return Err(AppError::NotFound(format!("profile {}", profile.id)));
        }
        Ok(())
    }

    pub fn touch_profile_launched(&self, id: &str, timestamp: &str) -> AppResult<()> {
        let conn = self.lock()?;
        conn.execute(
            "UPDATE profiles SET last_launched_at = ?1, updated_at = ?1 WHERE id = ?2",
            params![timestamp, id],
        )?;
        Ok(())
    }

    pub fn delete_profile(&self, id: &str) -> AppResult<bool> {
        let conn = self.lock()?;
        let affected = conn.execute("DELETE FROM profiles WHERE id = ?1", params![id])?;
        Ok(affected > 0)
    }

    pub fn bulk_assign_proxy(&self, ids: &[String], proxy_id: Option<&str>) -> AppResult<usize> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let now = now_rfc3339();
        let mut updated = 0usize;
        for id in ids {
            updated += tx.execute(
                "UPDATE profiles SET proxy_id = ?1, updated_at = ?2 WHERE id = ?3",
                params![proxy_id, now, id],
            )?;
        }
        tx.commit()?;
        Ok(updated)
    }

    pub fn bulk_assign_group(&self, ids: &[String], group_name: &str) -> AppResult<usize> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let now = now_rfc3339();
        let mut updated = 0usize;
        for id in ids {
            updated += tx.execute(
                "UPDATE profiles SET group_name = ?1, updated_at = ?2 WHERE id = ?3",
                params![group_name, now, id],
            )?;
        }
        tx.commit()?;
        Ok(updated)
    }

    pub fn bulk_delete_profiles(&self, ids: &[String]) -> AppResult<usize> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let mut deleted = 0usize;
        for id in ids {
            deleted += tx.execute("DELETE FROM profiles WHERE id = ?1", params![id])?;
        }
        tx.commit()?;
        Ok(deleted)
    }

    // ========================================================================
    // Proxies CRUD
    // ========================================================================

    pub fn create_proxy(&self, proxy: &Proxy) -> AppResult<()> {
        let conn = self.lock()?;
        insert_proxy_stmt(&conn, proxy)?;
        Ok(())
    }

    pub fn create_proxies_batch(&self, proxies: &[Proxy]) -> AppResult<usize> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        for proxy in proxies {
            insert_proxy_stmt(&tx, proxy)?;
        }
        tx.commit()?;
        Ok(proxies.len())
    }

    pub fn get_proxy(&self, id: &str) -> AppResult<Option<Proxy>> {
        let conn = self.lock()?;
        let row = conn
            .query_row(
                "SELECT id, name, protocol, host, port, username, password, status,
                        exit_ip, country, region, city, timezone, latitude, longitude,
                        latency_ms, last_checked_at, created_at, updated_at
                 FROM proxies WHERE id = ?1",
                params![id],
                row_to_proxy,
            )
            .optional()?;
        match row {
            Some(parsed) => Ok(Some(parsed?)),
            None => Ok(None),
        }
    }

    pub fn list_proxies(&self) -> AppResult<Vec<Proxy>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, name, protocol, host, port, username, password, status,
                    exit_ip, country, region, city, timezone, latitude, longitude,
                    latency_ms, last_checked_at, created_at, updated_at
             FROM proxies
             ORDER BY created_at DESC",
        )?;

        let rows = stmt.query_map([], row_to_proxy)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    pub fn update_proxy_check_result(&self, id: &str, result: &ProxyCheckUpdate) -> AppResult<()> {
        let conn = self.lock()?;
        let latency: Option<i64> = result.latency_ms.and_then(|v| i64::try_from(v).ok());
        let affected = conn.execute(
            "UPDATE proxies
             SET status = ?1,
                 exit_ip = ?2,
                 country = ?3,
                 region = ?4,
                 city = ?5,
                 timezone = ?6,
                 latitude = ?7,
                 longitude = ?8,
                 latency_ms = ?9,
                 last_checked_at = ?10,
                 updated_at = ?10
             WHERE id = ?11",
            params![
                result.status.as_str(),
                result.exit_ip,
                result.country,
                result.region,
                result.city,
                result.timezone,
                result.latitude,
                result.longitude,
                latency,
                result.checked_at,
                id,
            ],
        )?;
        if affected == 0 {
            return Err(AppError::NotFound(format!("proxy {id}")));
        }
        Ok(())
    }

    pub fn delete_proxy(&self, id: &str) -> AppResult<bool> {
        let conn = self.lock()?;
        let affected = conn.execute("DELETE FROM proxies WHERE id = ?1", params![id])?;
        Ok(affected > 0)
    }

    // ========================================================================
    // Core Versions CRUD
    // ========================================================================

    pub fn upsert_core_version(&self, core: &CoreVersion) -> AppResult<()> {
        let conn = self.lock()?;
        upsert_core_version_stmt(&conn, core)?;
        Ok(())
    }

    pub fn list_core_versions(&self, engine: Option<EngineType>) -> AppResult<Vec<CoreVersion>> {
        let conn = self.lock()?;
        let mut out = Vec::new();
        match engine {
            Some(eng) => {
                let mut stmt = conn.prepare(
                    "SELECT id, engine, version, channel, rel_path, binary_rel_path,
                            sha256, size_bytes, is_active, installed_at, metadata_json
                     FROM core_versions
                     WHERE engine = ?1
                     ORDER BY is_active DESC, installed_at DESC",
                )?;
                let rows = stmt.query_map(params![eng.as_str()], row_to_core_version)?;
                for row in rows {
                    out.push(row??);
                }
            }
            None => {
                let mut stmt = conn.prepare(
                    "SELECT id, engine, version, channel, rel_path, binary_rel_path,
                            sha256, size_bytes, is_active, installed_at, metadata_json
                     FROM core_versions
                     ORDER BY engine ASC, is_active DESC, installed_at DESC",
                )?;
                let rows = stmt.query_map([], row_to_core_version)?;
                for row in rows {
                    out.push(row??);
                }
            }
        }
        Ok(out)
    }

    pub fn get_active_core(&self, engine: EngineType) -> AppResult<Option<CoreVersion>> {
        let conn = self.lock()?;
        let row = conn
            .query_row(
                "SELECT id, engine, version, channel, rel_path, binary_rel_path,
                        sha256, size_bytes, is_active, installed_at, metadata_json
                 FROM core_versions
                 WHERE engine = ?1 AND is_active = 1
                 LIMIT 1",
                params![engine.as_str()],
                row_to_core_version,
            )
            .optional()?;
        match row {
            Some(parsed) => Ok(Some(parsed?)),
            None => Ok(None),
        }
    }

    pub fn get_core_version(
        &self,
        engine: EngineType,
        version: &str,
    ) -> AppResult<Option<CoreVersion>> {
        let conn = self.lock()?;
        let row = conn
            .query_row(
                "SELECT id, engine, version, channel, rel_path, binary_rel_path,
                        sha256, size_bytes, is_active, installed_at, metadata_json
                 FROM core_versions
                 WHERE engine = ?1 AND version = ?2",
                params![engine.as_str(), version],
                row_to_core_version,
            )
            .optional()?;
        match row {
            Some(parsed) => Ok(Some(parsed?)),
            None => Ok(None),
        }
    }

    /// Atomically switch the active core version for `engine`.
    pub fn set_active_core(&self, engine: EngineType, version: &str) -> AppResult<bool> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE core_versions SET is_active = 0 WHERE engine = ?1",
            params![engine.as_str()],
        )?;
        let affected = tx.execute(
            "UPDATE core_versions SET is_active = 1 WHERE engine = ?1 AND version = ?2",
            params![engine.as_str(), version],
        )?;
        tx.commit()?;
        Ok(affected > 0)
    }

    pub fn delete_core_version(&self, engine: EngineType, version: &str) -> AppResult<bool> {
        let conn = self.lock()?;
        let affected = conn.execute(
            "DELETE FROM core_versions WHERE engine = ?1 AND version = ?2",
            params![engine.as_str(), version],
        )?;
        Ok(affected > 0)
    }

    // ========================================================================
    // Settings CRUD
    // ========================================================================

    pub fn get_setting_raw(&self, key: &str) -> AppResult<Option<String>> {
        let conn = self.lock()?;
        let value = conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        Ok(value)
    }

    pub fn list_all_settings(&self) -> AppResult<Vec<(String, String)>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare("SELECT key, value FROM settings")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn set_setting_raw(&self, key: &str, value: &str) -> AppResult<()> {
        let conn = self.lock()?;
        let now = now_rfc3339();
        conn.execute(
            "INSERT INTO settings (key, value, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET
                 value = excluded.value,
                 updated_at = excluded.updated_at",
            params![key, value, now],
        )?;
        Ok(())
    }

    pub fn delete_setting_raw(&self, key: &str) -> AppResult<bool> {
        let conn = self.lock()?;
        let affected = conn.execute("DELETE FROM settings WHERE key = ?1", params![key])?;
        Ok(affected > 0)
    }

    pub fn get_app_settings(&self) -> AppResult<AppSettings> {
        match self.get_setting_raw(APP_SETTINGS_KEY)? {
            Some(raw) => Ok(serde_json::from_str(&raw)?),
            None => Ok(AppSettings::default()),
        }
    }

    pub fn save_app_settings(&self, settings: &AppSettings) -> AppResult<()> {
        let json = serde_json::to_string(settings)?;
        self.set_setting_raw(APP_SETTINGS_KEY, &json)
    }

    // ========================================================================
    // Backup History CRUD
    // ========================================================================

    pub fn insert_backup(&self, backup: &BackupInfo) -> AppResult<()> {
        let conn = self.lock()?;
        let profile_count = i64::try_from(backup.profile_count).unwrap_or(i64::MAX);
        let size_bytes = i64::try_from(backup.size_bytes).unwrap_or(i64::MAX);
        conn.execute(
            "INSERT INTO backup_history (
                id, filename, mode, profile_count, size_bytes, encrypted,
                exclude_cache, cross_os_cookies, source_os, sha256, notes, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                backup.id,
                backup.filename,
                backup.mode.as_str(),
                profile_count,
                size_bytes,
                i32::from(backup.encrypted),
                i32::from(backup.exclude_cache),
                i32::from(backup.cross_os_cookies),
                backup.source_os,
                backup.sha256,
                backup.notes,
                backup.created_at,
            ],
        )?;
        Ok(())
    }

    pub fn list_backups(&self) -> AppResult<Vec<BackupInfo>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, filename, mode, profile_count, size_bytes, encrypted,
                    exclude_cache, cross_os_cookies, source_os, sha256, notes, created_at
             FROM backup_history
             ORDER BY created_at DESC",
        )?;
        let rows = stmt.query_map([], row_to_backup)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    pub fn get_backup_by_filename(&self, filename: &str) -> AppResult<Option<BackupInfo>> {
        let conn = self.lock()?;
        let row = conn
            .query_row(
                "SELECT id, filename, mode, profile_count, size_bytes, encrypted,
                        exclude_cache, cross_os_cookies, source_os, sha256, notes, created_at
                 FROM backup_history WHERE filename = ?1",
                params![filename],
                row_to_backup,
            )
            .optional()?;
        match row {
            Some(parsed) => Ok(Some(parsed?)),
            None => Ok(None),
        }
    }

    pub fn delete_backup_record(&self, filename: &str) -> AppResult<bool> {
        let conn = self.lock()?;
        let affected = conn.execute(
            "DELETE FROM backup_history WHERE filename = ?1",
            params![filename],
        )?;
        Ok(affected > 0)
    }

    // ========================================================================
    // Atomic Full Restore Transaction
    // ========================================================================

    /// Atomically replace live profiles and proxies and synchronize cores, settings, and backup
    /// history inside a single SQLite transaction. Any error rolls back completely, preserving
    /// every pre-existing live record.
    pub fn apply_full_restore_tx(&self, plan: &FullRestorePlan) -> AppResult<()> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;

        // Delete profiles before proxies to satisfy foreign key constraints.
        tx.execute("DELETE FROM profiles", [])?;
        tx.execute("DELETE FROM proxies", [])?;

        for (engine, version) in &plan.delete_cores {
            tx.execute(
                "DELETE FROM core_versions WHERE engine = ?1 AND version = ?2",
                params![engine.as_str(), version],
            )?;
        }

        for proxy in &plan.proxies {
            insert_proxy_stmt(&tx, proxy)?;
        }

        for profile in &plan.profiles {
            insert_profile_stmt(&tx, profile)?;
        }

        for core in &plan.upsert_cores {
            let mut normalized = core.clone();
            normalized.is_active = false;
            upsert_core_version_stmt(&tx, &normalized)?;
        }

        for (engine, version) in &plan.activate_cores {
            tx.execute(
                "UPDATE core_versions SET is_active = 0 WHERE engine = ?1",
                params![engine.as_str()],
            )?;
            tx.execute(
                "UPDATE core_versions SET is_active = 1 WHERE engine = ?1 AND version = ?2",
                params![engine.as_str(), version],
            )?;
        }

        let now = now_rfc3339();
        for (key, value) in &plan.upsert_settings {
            tx.execute(
                "INSERT INTO settings (key, value, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET
                     value = excluded.value,
                     updated_at = excluded.updated_at",
                params![key, value, now],
            )?;
        }

        for key in &plan.delete_settings {
            tx.execute("DELETE FROM settings WHERE key = ?1", params![key])?;
        }

        for bak in &plan.insert_missing_backups {
            insert_backup_ignore_stmt(&tx, bak)?;
        }

        tx.commit()?;
        Ok(())
    }
}

// ============================================================================
// Row Mappers
// ============================================================================

fn insert_profile_stmt(conn: &Connection, profile: &Profile) -> AppResult<usize> {
    let fp_json = serde_json::to_string(&profile.fingerprint)?;
    let tags_json = serde_json::to_string(&profile.tags)?;
    let affected = conn.execute(
        "INSERT INTO profiles (
            id, name, engine, os_target, core_policy, pinned_core_version,
            fingerprint_json, proxy_id, group_name, tags_json, notes,
            user_data_rel_path, last_launched_at, created_at, updated_at
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
        params![
            profile.id,
            profile.name,
            profile.engine.as_str(),
            profile.os_target.as_str(),
            profile.core_policy.as_str(),
            profile.pinned_core_version,
            fp_json,
            profile.proxy_id,
            profile.group_name,
            tags_json,
            profile.notes,
            profile.user_data_rel_path,
            profile.last_launched_at,
            profile.created_at,
            profile.updated_at,
        ],
    )?;
    Ok(affected)
}

fn upsert_core_version_stmt(conn: &Connection, core: &CoreVersion) -> AppResult<usize> {
    let size_bytes = i64::try_from(core.size_bytes).unwrap_or(i64::MAX);
    let metadata_json = serde_json::to_string(&core.metadata)?;
    let affected = conn.execute(
        "INSERT INTO core_versions (
            engine, version, channel, rel_path, binary_rel_path,
            sha256, size_bytes, is_active, installed_at, metadata_json
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
        ON CONFLICT(engine, version) DO UPDATE SET
            channel = excluded.channel,
            rel_path = excluded.rel_path,
            binary_rel_path = excluded.binary_rel_path,
            sha256 = excluded.sha256,
            size_bytes = excluded.size_bytes,
            installed_at = excluded.installed_at,
            metadata_json = excluded.metadata_json",
        params![
            core.engine.as_str(),
            core.version,
            core.channel,
            core.rel_path,
            core.binary_rel_path,
            core.sha256,
            size_bytes,
            i32::from(core.is_active),
            core.installed_at,
            metadata_json,
        ],
    )?;
    Ok(affected)
}

fn insert_backup_ignore_stmt(conn: &Connection, backup: &BackupInfo) -> rusqlite::Result<usize> {
    let profile_count = i64::try_from(backup.profile_count).unwrap_or(i64::MAX);
    let size_bytes = i64::try_from(backup.size_bytes).unwrap_or(i64::MAX);
    conn.execute(
        "INSERT OR IGNORE INTO backup_history (
            id, filename, mode, profile_count, size_bytes, encrypted,
            exclude_cache, cross_os_cookies, source_os, sha256, notes, created_at
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            backup.id,
            backup.filename,
            backup.mode.as_str(),
            profile_count,
            size_bytes,
            i32::from(backup.encrypted),
            i32::from(backup.exclude_cache),
            i32::from(backup.cross_os_cookies),
            backup.source_os,
            backup.sha256,
            backup.notes,
            backup.created_at,
        ],
    )
}

fn insert_proxy_stmt(conn: &Connection, proxy: &Proxy) -> rusqlite::Result<usize> {
    let latency: Option<i64> = proxy.latency_ms.and_then(|v| i64::try_from(v).ok());
    conn.execute(
        "INSERT INTO proxies (
            id, name, protocol, host, port, username, password, status,
            exit_ip, country, region, city, timezone, latitude, longitude,
            latency_ms, last_checked_at, created_at, updated_at
        ) VALUES (
            ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
            ?9, ?10, ?11, ?12, ?13, ?14, ?15,
            ?16, ?17, ?18, ?19
        )",
        params![
            proxy.id,
            proxy.name,
            proxy.protocol.as_str(),
            proxy.host,
            i64::from(proxy.port),
            proxy.username,
            proxy.password,
            proxy.status.as_str(),
            proxy.exit_ip,
            proxy.country,
            proxy.region,
            proxy.city,
            proxy.timezone,
            proxy.latitude,
            proxy.longitude,
            latency,
            proxy.last_checked_at,
            proxy.created_at,
            proxy.updated_at,
        ],
    )
}

fn row_to_profile(row: &Row<'_>) -> rusqlite::Result<AppResult<Profile>> {
    let id: String = row.get(0)?;
    let name: String = row.get(1)?;
    let engine_s: String = row.get(2)?;
    let os_s: String = row.get(3)?;
    let policy_s: String = row.get(4)?;
    let pinned_core_version: Option<String> = row.get(5)?;
    let fp_json: String = row.get(6)?;
    let proxy_id: Option<String> = row.get(7)?;
    let group_name: String = row.get(8)?;
    let tags_json: String = row.get(9)?;
    let notes: String = row.get(10)?;
    let user_data_rel_path: String = row.get(11)?;
    let last_launched_at: Option<String> = row.get(12)?;
    let created_at: String = row.get(13)?;
    let updated_at: String = row.get(14)?;

    Ok((|| -> AppResult<Profile> {
        let engine = EngineType::from_str(&engine_s)?;
        let os_target = OsTarget::from_str(&os_s)?;
        let core_policy = CorePolicy::from_str(&policy_s)?;
        let fingerprint: FingerprintConfig = serde_json::from_str(&fp_json)?;
        let tags: Vec<String> = serde_json::from_str(&tags_json)?;
        Ok(Profile {
            id,
            name,
            engine,
            os_target,
            core_policy,
            pinned_core_version,
            fingerprint,
            proxy_id,
            group_name,
            tags,
            notes,
            user_data_rel_path,
            last_launched_at,
            created_at,
            updated_at,
        })
    })())
}

fn row_to_proxy(row: &Row<'_>) -> rusqlite::Result<AppResult<Proxy>> {
    let id: String = row.get(0)?;
    let name: String = row.get(1)?;
    let proto_s: String = row.get(2)?;
    let host: String = row.get(3)?;
    let port_i: i64 = row.get(4)?;
    let username: Option<String> = row.get(5)?;
    let password: Option<String> = row.get(6)?;
    let status_s: String = row.get(7)?;
    let exit_ip: Option<String> = row.get(8)?;
    let country: Option<String> = row.get(9)?;
    let region: Option<String> = row.get(10)?;
    let city: Option<String> = row.get(11)?;
    let timezone: Option<String> = row.get(12)?;
    let latitude: Option<f64> = row.get(13)?;
    let longitude: Option<f64> = row.get(14)?;
    let latency_i: Option<i64> = row.get(15)?;
    let last_checked_at: Option<String> = row.get(16)?;
    let created_at: String = row.get(17)?;
    let updated_at: String = row.get(18)?;

    Ok((|| -> AppResult<Proxy> {
        let protocol = ProxyProtocol::from_str(&proto_s)?;
        let status = ProxyStatus::from_str(&status_s)?;
        let port = u16::try_from(port_i)
            .map_err(|_| AppError::Internal(format!("invalid proxy port in db: {port_i}")))?;
        let latency_ms = latency_i.and_then(|v| u64::try_from(v).ok());
        Ok(Proxy {
            id,
            name,
            protocol,
            host,
            port,
            username,
            password,
            status,
            exit_ip,
            country,
            region,
            city,
            timezone,
            latitude,
            longitude,
            latency_ms,
            last_checked_at,
            created_at,
            updated_at,
        })
    })())
}

fn row_to_core_version(row: &Row<'_>) -> rusqlite::Result<AppResult<CoreVersion>> {
    let id: i64 = row.get(0)?;
    let engine_s: String = row.get(1)?;
    let version: String = row.get(2)?;
    let channel: String = row.get(3)?;
    let rel_path: String = row.get(4)?;
    let binary_rel_path: String = row.get(5)?;
    let sha256: Option<String> = row.get(6)?;
    let size_i: i64 = row.get(7)?;
    let is_active_i: i32 = row.get(8)?;
    let installed_at: String = row.get(9)?;
    let metadata_json: String = row.get(10)?;

    Ok((|| -> AppResult<CoreVersion> {
        let engine = EngineType::from_str(&engine_s)?;
        let size_bytes = u64::try_from(size_i).unwrap_or(0);
        let metadata: serde_json::Value = serde_json::from_str(&metadata_json)?;
        Ok(CoreVersion {
            id: Some(id),
            engine,
            version,
            channel,
            rel_path,
            binary_rel_path,
            sha256,
            size_bytes,
            is_active: is_active_i != 0,
            installed_at,
            metadata,
        })
    })())
}

fn row_to_backup(row: &Row<'_>) -> rusqlite::Result<AppResult<BackupInfo>> {
    let id: String = row.get(0)?;
    let filename: String = row.get(1)?;
    let mode_s: String = row.get(2)?;
    let profile_count_i: i64 = row.get(3)?;
    let size_i: i64 = row.get(4)?;
    let encrypted_i: i32 = row.get(5)?;
    let exclude_cache_i: i32 = row.get(6)?;
    let cross_os_i: i32 = row.get(7)?;
    let source_os: String = row.get(8)?;
    let sha256: String = row.get(9)?;
    let notes: String = row.get(10)?;
    let created_at: String = row.get(11)?;

    Ok((|| -> AppResult<BackupInfo> {
        let mode = BackupMode::from_str(&mode_s)?;
        let profile_count = usize::try_from(profile_count_i).unwrap_or(0);
        let size_bytes = u64::try_from(size_i).unwrap_or(0);
        Ok(BackupInfo {
            id,
            filename,
            mode,
            profile_count,
            size_bytes,
            encrypted: encrypted_i != 0,
            exclude_cache: exclude_cache_i != 0,
            cross_os_cookies: cross_os_i != 0,
            source_os,
            sha256,
            notes,
            created_at,
        })
    })())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;
    use uuid::Uuid;

    fn sample_proxy() -> Proxy {
        let now = now_rfc3339();
        Proxy {
            id: Uuid::new_v4().to_string(),
            name: "US Residential".to_string(),
            protocol: ProxyProtocol::Socks5,
            host: "198.51.100.10".to_string(),
            port: 1080,
            username: Some("alice".to_string()),
            password: Some("secret".to_string()),
            status: ProxyStatus::Unchecked,
            exit_ip: None,
            country: None,
            region: None,
            city: None,
            timezone: None,
            latitude: None,
            longitude: None,
            latency_ms: None,
            last_checked_at: None,
            created_at: now.clone(),
            updated_at: now,
        }
    }

    fn sample_profile(engine: EngineType, proxy_id: Option<String>) -> Profile {
        let id = Uuid::new_v4().to_string();
        let now = now_rfc3339();
        Profile {
            id: id.clone(),
            name: format!("Profile-{engine}"),
            engine,
            os_target: OsTarget::Windows,
            core_policy: CorePolicy::Auto,
            pinned_core_version: None,
            fingerprint: FingerprintConfig::baseline(engine, OsTarget::Windows),
            proxy_id,
            group_name: "farming".to_string(),
            tags: vec!["vip".to_string(), "us".to_string()],
            notes: "test profile".to_string(),
            user_data_rel_path: format!("profiles/{id}"),
            last_launched_at: None,
            created_at: now.clone(),
            updated_at: now,
        }
    }

    #[test]
    fn migration_is_idempotent() {
        let db = Database::open_in_memory().expect("open");
        assert_eq!(db.schema_version().expect("version"), 1);
        db.migrate().expect("re-migrate");
        assert_eq!(db.schema_version().expect("version"), 1);
    }

    #[test]
    fn profile_and_proxy_crud_with_fk_set_null() {
        let db = Database::open_in_memory().expect("open");
        let proxy = sample_proxy();
        db.create_proxy(&proxy).expect("create proxy");

        let mut p1 = sample_profile(EngineType::Camoucat, Some(proxy.id.clone()));
        let p2 = sample_profile(EngineType::Chromium, None);
        db.create_profile(&p1).expect("create p1");
        db.create_profile(&p2).expect("create p2");

        let fetched = db.get_profile_required(&p1.id).expect("get p1");
        assert_eq!(fetched.name, p1.name);
        assert_eq!(fetched.proxy_id.as_deref(), Some(proxy.id.as_str()));
        assert_eq!(fetched.tags, vec!["vip", "us"]);

        // Filter by engine
        let chrome_only = db
            .list_profiles(Some(&ProfileFilter {
                engine: Some(EngineType::Chromium),
                ..Default::default()
            }))
            .expect("filter");
        assert_eq!(chrome_only.len(), 1);
        assert_eq!(chrome_only[0].id, p2.id);

        // Update profile
        p1.name = "Renamed".to_string();
        p1.core_policy = CorePolicy::Pin;
        p1.pinned_core_version = Some("159.0-beta.48".to_string());
        db.update_profile(&p1).expect("update");
        let updated = db.get_profile_required(&p1.id).expect("get updated");
        assert_eq!(updated.name, "Renamed");
        assert_eq!(updated.core_policy, CorePolicy::Pin);

        // Deleting proxy must cascade ON DELETE SET NULL on profiles.proxy_id
        assert!(db.delete_proxy(&proxy.id).expect("delete proxy"));
        let after_del = db.get_profile_required(&p1.id).expect("get after del");
        assert_eq!(after_del.proxy_id, None);

        // Bulk assign group & delete
        let count = db
            .bulk_assign_group(&[p1.id.clone(), p2.id.clone()], "tier-1")
            .expect("bulk group");
        assert_eq!(count, 2);
        assert_eq!(
            db.get_profile_required(&p2.id).expect("get p2").group_name,
            "tier-1"
        );
        assert_eq!(
            db.bulk_delete_profiles(&[p1.id, p2.id]).expect("bulk del"),
            2
        );
        assert!(db.list_profiles(None).expect("list").is_empty());
    }

    #[test]
    fn proxy_check_update_and_public_redaction() {
        let db = Database::open_in_memory().expect("open");
        let proxy = sample_proxy();
        db.create_proxy(&proxy).expect("create");

        db.update_proxy_check_result(
            &proxy.id,
            &ProxyCheckUpdate {
                status: ProxyStatus::Live,
                exit_ip: Some("203.0.113.5".to_string()),
                country: Some("US".to_string()),
                region: Some("NY".to_string()),
                city: Some("New York".to_string()),
                timezone: Some("America/New_York".to_string()),
                latitude: Some(40.7128),
                longitude: Some(-74.0060),
                latency_ms: Some(142),
                checked_at: now_rfc3339(),
            },
        )
        .expect("check update");

        let reloaded = db.get_proxy(&proxy.id).expect("get").expect("exists");
        assert_eq!(reloaded.status, ProxyStatus::Live);
        assert_eq!(reloaded.exit_ip.as_deref(), Some("203.0.113.5"));
        assert_eq!(reloaded.latency_ms, Some(142));

        let public = reloaded.to_public();
        assert!(public.has_auth);
        let serialized = serde_json::to_string(&public).expect("json");
        assert!(!serialized.contains("secret"));
    }

    #[test]
    fn core_versions_active_switching() {
        let db = Database::open_in_memory().expect("open");
        let v1 = CoreVersion {
            id: None,
            engine: EngineType::Camoucat,
            version: "159.0-beta.48".to_string(),
            channel: "official".to_string(),
            rel_path: "cores/camoucat/159.0-beta.48".to_string(),
            binary_rel_path: "cores/camoucat/159.0-beta.48/camoucat".to_string(),
            sha256: Some("abc".to_string()),
            size_bytes: 1_339_237_509,
            is_active: true,
            installed_at: now_rfc3339(),
            metadata: serde_json::json!({"interface": 1}),
        };
        let v2 = CoreVersion {
            version: "160.0-beta.1".to_string(),
            rel_path: "cores/camoucat/160.0-beta.1".to_string(),
            binary_rel_path: "cores/camoucat/160.0-beta.1/camoucat".to_string(),
            is_active: false,
            ..v1.clone()
        };

        db.upsert_core_version(&v1).expect("insert v1");
        db.upsert_core_version(&v2).expect("insert v2");

        assert!(db
            .set_active_core(EngineType::Camoucat, "160.0-beta.1")
            .expect("activate"));
        let active = db
            .get_active_core(EngineType::Camoucat)
            .expect("active")
            .expect("some");
        assert_eq!(active.version, "160.0-beta.1");

        assert!(db
            .delete_core_version(EngineType::Camoucat, "159.0-beta.48")
            .expect("delete"));
        assert_eq!(
            db.list_core_versions(Some(EngineType::Camoucat))
                .expect("list")
                .len(),
            1
        );
    }

    #[test]
    fn settings_and_backup_history_roundtrip() {
        let db = Database::open_in_memory().expect("open");
        let mut settings = db.get_app_settings().expect("default settings");
        assert_eq!(settings.bind_port, 8765);
        settings.auto_update_cores = true;
        settings.default_grid_cols = 3;
        db.save_app_settings(&settings).expect("save");
        assert_eq!(db.get_app_settings().expect("reload"), settings);

        let bak = BackupInfo {
            id: Uuid::new_v4().to_string(),
            filename: "backup-20261221.zip".to_string(),
            mode: BackupMode::Full,
            profile_count: 4,
            size_bytes: 2048,
            encrypted: true,
            exclude_cache: true,
            cross_os_cookies: true,
            source_os: "linux".to_string(),
            sha256: "deadbeef".to_string(),
            notes: "nightly".to_string(),
            created_at: now_rfc3339(),
        };
        db.insert_backup(&bak).expect("insert backup");
        let listed = db.list_backups().expect("list backups");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].filename, "backup-20261221.zip");
        assert!(db
            .delete_backup_record("backup-20261221.zip")
            .expect("delete"));
    }

    #[test]
    fn vacuum_into_creates_valid_wal_hot_backup() {
        let tmp = TempDir::new().expect("tempdir");
        let live_path = tmp.path().join("live.db");
        let bak_path = tmp.path().join("backup.db");

        let db = Database::open(&live_path).expect("open wal db");
        let p = sample_profile(EngineType::Camoucat, None);
        db.create_profile(&p).expect("insert");

        db.vacuum_into(&bak_path).expect("vacuum into");
        assert!(bak_path.exists());

        let restored = Database::open(&bak_path).expect("open backup db");
        let fetched = restored.get_profile_required(&p.id).expect("read backup");
        assert_eq!(fetched.name, p.name);
    }

    #[test]
    fn apply_full_restore_tx_rolls_back_atomically_on_fk_failure() {
        let db = Database::open_in_memory().expect("open");

        let live_proxy = sample_proxy();
        db.create_proxy(&live_proxy).expect("live proxy");
        let live_p1 = sample_profile(EngineType::Camoucat, Some(live_proxy.id.clone()));
        let live_p2 = sample_profile(EngineType::Chromium, None);
        db.create_profile(&live_p1).expect("live p1");
        db.create_profile(&live_p2).expect("live p2");
        db.set_setting_raw("custom_key", "live_value")
            .expect("live setting");

        // Build a corrupted restore plan: 1 valid profile + 1 profile with dangling proxy_id.
        let valid_restored = sample_profile(EngineType::Camoucat, None);
        let broken_restored = sample_profile(
            EngineType::Chromium,
            Some("missing-proxy-fk-id".to_string()),
        );
        let plan = FullRestorePlan {
            proxies: Vec::new(),
            profiles: vec![valid_restored, broken_restored],
            upsert_settings: vec![("custom_key".to_string(), "corrupted_value".to_string())],
            ..Default::default()
        };

        let err = db
            .apply_full_restore_tx(&plan)
            .expect_err("dangling proxy_id must fail with FK constraint");
        assert!(matches!(err, AppError::Database(_)));

        // Every pre-existing live record MUST be completely preserved.
        let remaining_profiles = db.list_profiles(None).expect("list profiles");
        assert_eq!(remaining_profiles.len(), 2);
        assert!(db.get_profile(&live_p1.id).expect("p1").is_some());
        assert!(db.get_profile(&live_p2.id).expect("p2").is_some());
        assert!(db.get_proxy(&live_proxy.id).expect("proxy").is_some());
        assert_eq!(
            db.get_setting_raw("custom_key")
                .expect("setting")
                .as_deref(),
            Some("live_value")
        );
    }

    #[test]
    fn apply_full_restore_tx_commits_valid_restore_cleanly() {
        let db = Database::open_in_memory().expect("open");

        let old_profile = sample_profile(EngineType::Camoucat, None);
        db.create_profile(&old_profile).expect("old profile");
        db.set_setting_raw("core_etag_camoucat", "stale-etag")
            .expect("etag");

        let new_proxy = sample_proxy();
        let new_profile = sample_profile(EngineType::Chromium, Some(new_proxy.id.clone()));
        let plan = FullRestorePlan {
            proxies: vec![new_proxy.clone()],
            profiles: vec![new_profile.clone()],
            upsert_settings: vec![("restored_key".to_string(), "ok".to_string())],
            delete_settings: vec!["core_etag_camoucat".to_string()],
            ..Default::default()
        };

        db.apply_full_restore_tx(&plan).expect("commit restore");

        let profiles = db.list_profiles(None).expect("profiles");
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].id, new_profile.id);
        assert_eq!(db.list_proxies().expect("proxies").len(), 1);
        assert_eq!(
            db.get_setting_raw("restored_key").expect("key").as_deref(),
            Some("ok")
        );
        assert_eq!(
            db.get_setting_raw("core_etag_camoucat").expect("deleted"),
            None
        );
    }
}
