-- Camoufox Manager initial schema (v1)
-- All filesystem paths stored in this database MUST be relative to `data_dir`
-- for cross-machine portability.

CREATE TABLE IF NOT EXISTS proxies (
    id              TEXT PRIMARY KEY NOT NULL,
    name            TEXT NOT NULL DEFAULT '',
    protocol        TEXT NOT NULL CHECK (protocol IN ('http', 'https', 'socks5')),
    host            TEXT NOT NULL,
    port            INTEGER NOT NULL CHECK (port > 0 AND port <= 65535),
    username        TEXT,
    password        TEXT,
    status          TEXT NOT NULL DEFAULT 'unchecked'
                    CHECK (status IN ('unchecked', 'live', 'dead')),
    exit_ip         TEXT,
    country         TEXT,
    region          TEXT,
    city            TEXT,
    timezone        TEXT,
    latitude        REAL,
    longitude       REAL,
    latency_ms      INTEGER,
    last_checked_at TEXT,
    created_at      TEXT NOT NULL,
    updated_at      TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_proxies_status ON proxies(status);
CREATE INDEX IF NOT EXISTS idx_proxies_host_port ON proxies(host, port);

CREATE TABLE IF NOT EXISTS profiles (
    id                  TEXT PRIMARY KEY NOT NULL,
    name                TEXT NOT NULL,
    engine              TEXT NOT NULL CHECK (engine IN ('camoucat', 'chromium')),
    os_target           TEXT NOT NULL CHECK (os_target IN ('windows', 'macos', 'linux')),
    core_policy         TEXT NOT NULL DEFAULT 'auto' CHECK (core_policy IN ('auto', 'pin')),
    pinned_core_version TEXT,
    fingerprint_json    TEXT NOT NULL,
    proxy_id            TEXT REFERENCES proxies(id) ON DELETE SET NULL,
    group_name          TEXT NOT NULL DEFAULT '',
    tags_json           TEXT NOT NULL DEFAULT '[]',
    notes               TEXT NOT NULL DEFAULT '',
    user_data_rel_path  TEXT NOT NULL UNIQUE,
    last_launched_at    TEXT,
    created_at          TEXT NOT NULL,
    updated_at          TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_profiles_engine ON profiles(engine);
CREATE INDEX IF NOT EXISTS idx_profiles_group ON profiles(group_name);
CREATE INDEX IF NOT EXISTS idx_profiles_proxy_id ON profiles(proxy_id);

CREATE TABLE IF NOT EXISTS core_versions (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    engine          TEXT NOT NULL CHECK (engine IN ('camoucat', 'chromium')),
    version         TEXT NOT NULL,
    channel         TEXT NOT NULL DEFAULT 'official',
    rel_path        TEXT NOT NULL,
    binary_rel_path TEXT NOT NULL DEFAULT '',
    sha256          TEXT,
    size_bytes      INTEGER NOT NULL DEFAULT 0,
    is_active       INTEGER NOT NULL DEFAULT 0 CHECK (is_active IN (0, 1)),
    installed_at    TEXT NOT NULL,
    metadata_json   TEXT NOT NULL DEFAULT '{}',
    UNIQUE(engine, version)
);

CREATE INDEX IF NOT EXISTS idx_core_versions_engine_active
    ON core_versions(engine, is_active);

CREATE TABLE IF NOT EXISTS settings (
    key        TEXT PRIMARY KEY NOT NULL,
    value      TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS backup_history (
    id               TEXT PRIMARY KEY NOT NULL,
    filename         TEXT NOT NULL UNIQUE,
    mode             TEXT NOT NULL CHECK (mode IN ('full', 'selected')),
    profile_count    INTEGER NOT NULL DEFAULT 0,
    size_bytes       INTEGER NOT NULL DEFAULT 0,
    encrypted        INTEGER NOT NULL DEFAULT 0 CHECK (encrypted IN (0, 1)),
    exclude_cache    INTEGER NOT NULL DEFAULT 1 CHECK (exclude_cache IN (0, 1)),
    cross_os_cookies INTEGER NOT NULL DEFAULT 0 CHECK (cross_os_cookies IN (0, 1)),
    source_os        TEXT NOT NULL,
    sha256           TEXT NOT NULL DEFAULT '',
    notes            TEXT NOT NULL DEFAULT '',
    created_at       TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_backup_history_created
    ON backup_history(created_at DESC);
