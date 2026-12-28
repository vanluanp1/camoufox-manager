use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use flate2::read::GzDecoder;
use futures_util::StreamExt;
use reqwest::header::{
    HeaderMap, HeaderValue, ACCEPT, AUTHORIZATION, ETAG, IF_NONE_MATCH, RANGE, USER_AGENT,
};
use reqwest::{Client, StatusCode};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tar::Archive;
use tokio::io::AsyncWriteExt;
use uuid::Uuid;
use xz2::read::XzDecoder;
use zip::ZipArchive;

use crate::config::{AppPaths, AppState};
use crate::engine::engine_for;
use crate::error::{AppError, AppResult};
use crate::models::{
    now_rfc3339, ActivateCoreReq, CorePolicy, CoreStatusResponse, CoreTaskState, CoreTaskStatus,
    CoreVersion, EngineCoreStatus, EngineType, InstallCoreReq, OsTarget, Profile,
    RemoteReleaseInfo,
};

const EXTERNAL_CAMOUCAT_PREFIX: &str = "external:camoucat-cache/";
const CAMOUCAT_REPO: &str = "daijro/camoucat";
const CHROMIUM_REPO: &str = "adryfish/fingerprint-chromium";
const GITHUB_API_TIMEOUT: Duration = Duration::from_secs(20);
const DOWNLOAD_CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const DOWNLOAD_CHUNK_READ_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_RETAINED_CORE_TASKS: usize = 64;
const PROGRESS_UPDATE_BYTES: u64 = 256 * 1024;
const PROGRESS_UPDATE_INTERVAL: Duration = Duration::from_millis(250);

const SETTING_LAST_CHECKED_AT: &str = "core_last_checked_at";

fn etag_setting_key(engine: EngineType) -> &'static str {
    match engine {
        EngineType::Camoucat => "core_etag_camoucat",
        EngineType::Chromium => "core_etag_chromium",
    }
}

fn remote_setting_key(engine: EngineType) -> &'static str {
    match engine {
        EngineType::Camoucat => "core_remote_camoucat",
        EngineType::Chromium => "core_remote_chromium",
    }
}

fn github_repo(engine: EngineType) -> &'static str {
    match engine {
        EngineType::Camoucat => CAMOUCAT_REPO,
        EngineType::Chromium => CHROMIUM_REPO,
    }
}

#[derive(Debug, Deserialize)]
struct CamoucatCacheConfig {
    active_version: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CamoucatVersionFile {
    version: Option<String>,
    build: Option<String>,
    asset_size: Option<u64>,
    sha256: Option<String>,
    created_at: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(Debug, Clone, Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

// ============================================================================
// Startup Core Discovery & Path Resolution
// ============================================================================

/// Scan `paths.system_camoucat_cache` (e.g. `~/.cache/camoucat/browsers/official/*`) and
/// `paths.cores_dir/{camoucat,chromium}/*`, syncing discovered browser cores into SQLite.
///
/// Returns the total number of installed cores discovered and synced.
pub fn discover_installed_cores(state: &AppState) -> AppResult<usize> {
    let mut discovered = 0usize;

    if let Some(cache_root) = &state.paths.system_camoucat_cache {
        discovered += discover_system_camoucat_cache(state, cache_root)?;
    }

    for engine in [EngineType::Camoucat, EngineType::Chromium] {
        discovered += discover_managed_engine_cores(state, engine)?;
    }

    tracing::info!(discovered, "completed installed browser core discovery");
    Ok(discovered)
}

fn discover_system_camoucat_cache(state: &AppState, cache_root: &Path) -> AppResult<usize> {
    let browsers_dir = cache_root.join("browsers");
    if !browsers_dir.is_dir() {
        return Ok(0);
    }

    let active_rel_hint = fs::read_to_string(cache_root.join("config.json"))
        .ok()
        .and_then(|raw| serde_json::from_str::<CamoucatCacheConfig>(&raw).ok())
        .and_then(|cfg| cfg.active_version)
        .map(|s| s.replace('\\', "/"));

    let existing_active = state.db.get_active_core(EngineType::Camoucat)?;
    let engine_impl = engine_for(EngineType::Camoucat);
    let mut count = 0usize;
    let mut preferred_active_version: Option<String> = None;
    let mut first_version: Option<String> = None;

    let Ok(channels) = fs::read_dir(&browsers_dir) else {
        return Ok(0);
    };

    for channel_entry in channels.flatten() {
        let channel_path = channel_entry.path();
        if !channel_path.is_dir() {
            continue;
        }
        let channel_name = channel_entry.file_name().to_string_lossy().into_owned();
        if channel_name.starts_with('.') {
            continue;
        }

        let Ok(versions) = fs::read_dir(&channel_path) else {
            continue;
        };

        for ver_entry in versions.flatten() {
            let ver_path = ver_entry.path();
            if !ver_path.is_dir() {
                continue;
            }
            let dir_name = ver_entry.file_name().to_string_lossy().into_owned();
            if dir_name.starts_with('.') || dir_name.ends_with(".tmp") {
                continue;
            }

            let binary = engine_impl.binary_path(&ver_path);
            if !binary.is_file() {
                continue;
            }

            let raw_version_json = fs::read_to_string(ver_path.join("version.json")).ok();
            let parsed_ver = raw_version_json
                .as_deref()
                .and_then(|raw| serde_json::from_str::<CamoucatVersionFile>(raw).ok());
            let mut metadata = raw_version_json
                .as_deref()
                .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
                .unwrap_or_else(|| serde_json::json!({}));
            if let Some(obj) = metadata.as_object_mut() {
                obj.insert(
                    "source".to_string(),
                    serde_json::Value::String("system_camoucat_cache".to_string()),
                );
            }

            let version = match parsed_ver.as_ref() {
                Some(vf) => match (vf.version.as_deref(), vf.build.as_deref()) {
                    (Some(v), Some(b)) if !v.is_empty() && !b.is_empty() => format!("{v}-{b}"),
                    (Some(v), _) if !v.is_empty() => v.to_string(),
                    _ => dir_name.clone(),
                },
                None => dir_name.clone(),
            };

            let sub_rel = format!("browsers/{channel_name}/{dir_name}");
            let bin_sub = binary
                .strip_prefix(&ver_path)
                .ok()
                .map(path_to_forward_slashes)
                .unwrap_or_else(|| {
                    binary
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "camoucat".to_string())
                });

            let size_bytes = parsed_ver
                .as_ref()
                .and_then(|vf| vf.asset_size)
                .or_else(|| fs::metadata(&binary).ok().map(|m| m.len()))
                .unwrap_or(0);

            let sha256 = parsed_ver.as_ref().and_then(|vf| vf.sha256.clone());
            let installed_at = parsed_ver
                .as_ref()
                .and_then(|vf| vf.created_at.clone())
                .unwrap_or_else(now_rfc3339);

            let is_hinted_active = active_rel_hint.as_deref() == Some(sub_rel.as_str());
            if is_hinted_active {
                preferred_active_version = Some(version.clone());
            }
            if first_version.is_none() {
                first_version = Some(version.clone());
            }

            let core = CoreVersion {
                id: None,
                engine: EngineType::Camoucat,
                version,
                channel: channel_name.clone(),
                rel_path: format!("{EXTERNAL_CAMOUCAT_PREFIX}{sub_rel}"),
                binary_rel_path: format!("{EXTERNAL_CAMOUCAT_PREFIX}{sub_rel}/{bin_sub}"),
                sha256,
                size_bytes,
                is_active: false,
                installed_at,
                metadata,
            };
            state.db.upsert_core_version(&core)?;
            count += 1;
        }
    }

    if existing_active.is_none() {
        if let Some(target_ver) = preferred_active_version.or(first_version) {
            state
                .db
                .set_active_core(EngineType::Camoucat, &target_ver)?;
        }
    }

    Ok(count)
}

fn discover_managed_engine_cores(state: &AppState, engine: EngineType) -> AppResult<usize> {
    let engine_dir = state.paths.cores_dir.join(engine.as_str());
    if !engine_dir.is_dir() {
        return Ok(0);
    }

    let existing_active = state.db.get_active_core(engine)?;
    let engine_impl = engine_for(engine);
    let mut count = 0usize;
    let mut newest_version: Option<String> = None;

    let Ok(entries) = fs::read_dir(&engine_dir) else {
        return Ok(0);
    };

    let mut version_dirs: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let ver_dir = entry.path();
            if !ver_dir.is_dir() {
                return None;
            }
            let dir_name = entry.file_name().to_string_lossy().into_owned();
            if dir_name.starts_with('.')
                || dir_name.ends_with(".tmp")
                || dir_name.ends_with(".download")
                || dir_name.ends_with(".old")
            {
                return None;
            }
            Some((dir_name, ver_dir))
        })
        .collect();

    // Sort deterministically by version order (never arbitrary `fs::read_dir` inode order)
    // so the highest installed version is consistently selected when no active core is set.
    version_dirs.sort_by(|a, b| compare_version_strings(&a.0, &b.0));

    for (dir_name, ver_dir) in version_dirs {
        let binary = engine_impl.binary_path(&ver_dir);
        if !binary.is_file() {
            continue;
        }

        let rel_path = ver_dir
            .strip_prefix(&state.paths.data_dir)
            .map(path_to_forward_slashes)
            .unwrap_or_else(|_| format!("cores/{}/{dir_name}", engine.as_str()));

        let binary_rel_path = binary
            .strip_prefix(&state.paths.data_dir)
            .map(path_to_forward_slashes)
            .unwrap_or_else(|_| {
                let bin_name = binary
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| engine.as_str().to_string());
                format!("{rel_path}/{bin_name}")
            });

        let raw_version_json = fs::read_to_string(ver_dir.join("version.json")).ok();
        let parsed_ver = raw_version_json
            .as_deref()
            .and_then(|raw| serde_json::from_str::<CamoucatVersionFile>(raw).ok());
        let metadata = raw_version_json
            .as_deref()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
            .unwrap_or_else(|| serde_json::json!({ "source": "managed" }));

        let size_bytes = parsed_ver
            .as_ref()
            .and_then(|vf| vf.asset_size)
            .or_else(|| fs::metadata(&binary).ok().map(|m| m.len()))
            .unwrap_or(0);
        let sha256 = parsed_ver.as_ref().and_then(|vf| vf.sha256.clone());
        let installed_at = parsed_ver
            .as_ref()
            .and_then(|vf| vf.created_at.clone())
            .unwrap_or_else(now_rfc3339);

        let core = CoreVersion {
            id: None,
            engine,
            version: dir_name.clone(),
            channel: "managed".to_string(),
            rel_path,
            binary_rel_path,
            sha256,
            size_bytes,
            is_active: false,
            installed_at,
            metadata,
        };
        state.db.upsert_core_version(&core)?;
        newest_version = Some(dir_name);
        count += 1;
    }

    if existing_active.is_none() {
        if let Some(ver) = newest_version {
            state.db.set_active_core(engine, &ver)?;
        }
    }

    Ok(count)
}

/// Resolve the absolute directory containing an installed `CoreVersion`.
pub fn resolve_core_dir(paths: &AppPaths, core: &CoreVersion) -> AppResult<PathBuf> {
    if let Some(sub) = core.rel_path.strip_prefix(EXTERNAL_CAMOUCAT_PREFIX) {
        let cache_root = paths.system_camoucat_cache.as_ref().ok_or_else(|| {
            AppError::NotFound(format!(
                "system camoucat cache unavailable for core {}",
                core.version
            ))
        })?;
        return safe_join_rel(cache_root, sub);
    }
    paths.resolve_rel(&core.rel_path)
}

/// Resolve the effective `(version, executable_path)` for `profile` respecting its `CorePolicy`.
pub fn resolve_core_binary(state: &AppState, profile: &Profile) -> AppResult<(String, PathBuf)> {
    let (version, _dir, binary) = resolve_core_for_profile(state, profile)?;
    Ok((version, binary))
}

/// Resolve `(version, core_dir, executable_path)` for `profile` respecting `CorePolicy::Auto` / `Pin`.
pub fn resolve_core_for_profile(
    state: &AppState,
    profile: &Profile,
) -> AppResult<(String, PathBuf, PathBuf)> {
    let core = match profile.core_policy {
        CorePolicy::Auto => match state.db.get_active_core(profile.engine)? {
            Some(active) => active,
            None => {
                // Lazy discovery attempt in case cores were added on disk after startup.
                let _ = discover_installed_cores(state);
                state.db.get_active_core(profile.engine)?.ok_or_else(|| {
                    AppError::NotFound(format!(
                        "no active {} core installed; install one from Browser Cores first",
                        profile.engine
                    ))
                })?
            }
        },
        CorePolicy::Pin => {
            if let Some(pinned) = profile
                .pinned_core_version
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                state
                    .db
                    .get_core_version(profile.engine, pinned)?
                    .ok_or_else(|| {
                        AppError::NotFound(format!(
                            "pinned {} core version `{pinned}` is not installed",
                            profile.engine
                        ))
                    })?
            } else {
                tracing::warn!(
                    profile_id = %profile.id,
                    engine = %profile.engine,
                    "profile has core_policy=pin without pinned_core_version; falling back to active core"
                );
                state.db.get_active_core(profile.engine)?.ok_or_else(|| {
                    AppError::NotFound(format!(
                        "no active {} core installed for profile {}",
                        profile.engine, profile.id
                    ))
                })?
            }
        }
    };

    let core_dir = resolve_core_dir(&state.paths, &core)?;
    let binary = engine_for(profile.engine).binary_path(&core_dir);
    if !binary.is_file() {
        return Err(AppError::NotFound(format!(
            "{} core `{}` binary missing at {}",
            profile.engine,
            core.version,
            binary.display()
        )));
    }

    Ok((core.version, core_dir, binary))
}

// ============================================================================
// Core Status & Remote GitHub Releases Check (with ETag Caching)
// ============================================================================

/// Read current installed cores and cached remote update metadata from SQLite.
pub fn get_core_status(state: &AppState) -> AppResult<CoreStatusResponse> {
    let settings = state.db.get_app_settings()?;
    let last_checked_at = state.db.get_setting_raw(SETTING_LAST_CHECKED_AT)?;

    let camoucat = build_engine_core_status(state, EngineType::Camoucat)?;
    let chromium = build_engine_core_status(state, EngineType::Chromium)?;

    Ok(CoreStatusResponse {
        camoucat,
        chromium,
        auto_update_cores: settings.auto_update_cores,
        last_checked_at,
    })
}

fn build_engine_core_status(state: &AppState, engine: EngineType) -> AppResult<EngineCoreStatus> {
    let installed = state.db.list_core_versions(Some(engine))?;
    let active_version = installed
        .iter()
        .find(|c| c.is_active)
        .map(|c| c.version.clone());

    let latest_remote = state
        .db
        .get_setting_raw(remote_setting_key(engine))?
        .and_then(|raw| serde_json::from_str::<RemoteReleaseInfo>(&raw).ok());

    let update_available = match (&latest_remote, &active_version) {
        (Some(remote), Some(active)) => {
            remote.version != *active && !installed.iter().any(|c| c.version == remote.version)
        }
        (Some(_), None) => true,
        (None, _) => false,
    };

    Ok(EngineCoreStatus {
        engine,
        active_version,
        installed,
        latest_remote,
        update_available,
    })
}

/// Query GitHub Releases API for `daijro/camoucat` and `adryfish/fingerprint-chromium` using
/// persisted `If-None-Match` ETags and optional `GITHUB_TOKEN` auth to avoid rate limits.
pub async fn check_remote_releases(state: &AppState) -> AppResult<CoreStatusResponse> {
    let client = build_github_client(GITHUB_API_TIMEOUT)?;
    let mut errors = Vec::new();

    for engine in [EngineType::Camoucat, EngineType::Chromium] {
        if let Err(err) = refresh_remote_release_for_engine(state, &client, engine).await {
            tracing::warn!(
                engine = %engine,
                error = %err,
                "failed to check remote GitHub releases"
            );
            errors.push(format!("{engine}: {err}"));
        }
    }

    let now = now_rfc3339();
    state.db.set_setting_raw(SETTING_LAST_CHECKED_AT, &now)?;

    let status = get_core_status(state)?;
    if errors.len() == 2
        && status.camoucat.latest_remote.is_none()
        && status.chromium.latest_remote.is_none()
    {
        return Err(AppError::Internal(format!(
            "failed to query GitHub releases ({})",
            errors.join("; ")
        )));
    }

    Ok(status)
}

async fn refresh_remote_release_for_engine(
    state: &AppState,
    client: &Client,
    engine: EngineType,
) -> AppResult<Option<RemoteReleaseInfo>> {
    let cached_remote = state
        .db
        .get_setting_raw(remote_setting_key(engine))?
        .and_then(|raw| serde_json::from_str::<RemoteReleaseInfo>(&raw).ok());
    let cached_etag = if cached_remote.is_some() {
        state.db.get_setting_raw(etag_setting_key(engine))?
    } else {
        None
    };

    let url = format!(
        "https://api.github.com/repos/{}/releases?per_page=10",
        github_repo(engine)
    );
    let mut req = client.get(&url);
    if let Some(etag) = cached_etag.as_deref().filter(|s| !s.trim().is_empty()) {
        req = req.header(IF_NONE_MATCH, etag);
    }

    let resp = req.send().await?;
    let status = resp.status();

    if status == StatusCode::NOT_MODIFIED {
        tracing::debug!(engine = %engine, "GitHub releases unchanged (304 Not Modified)");
        return Ok(cached_remote);
    }

    if status == StatusCode::FORBIDDEN || status == StatusCode::TOO_MANY_REQUESTS {
        let remaining = resp
            .headers()
            .get("x-ratelimit-remaining")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("unknown");
        tracing::warn!(
            engine = %engine,
            http_status = %status,
            rate_limit_remaining = remaining,
            "GitHub API rate limit encountered; set GITHUB_TOKEN env var to increase quota"
        );
        if cached_remote.is_some() {
            return Ok(cached_remote);
        }
        return Err(AppError::Internal(format!(
            "GitHub API rate limit ({status}, remaining={remaining}); export GITHUB_TOKEN to raise limit"
        )));
    }

    if !status.is_success() {
        return Err(AppError::Internal(format!(
            "GitHub API returned {status} for {}",
            github_repo(engine)
        )));
    }

    let new_etag = resp
        .headers()
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .map(ToString::to_string);

    let releases: Vec<GitHubRelease> = resp.json().await?;
    let mut selected = pick_best_release(
        engine,
        &releases,
        OsTarget::current_host(),
        std::env::consts::ARCH,
        None,
    );

    // Resolve sibling `.sha256` checksum asset before caching so subsequent installs never skip verification.
    if let Some(ref mut info) = selected {
        if info.sha256.is_none() {
            if let Some(rel) = releases.iter().find(|r| r.tag_name == info.tag_name) {
                if let Some(sha_asset) = find_checksum_asset(&rel.assets, &info.asset_name) {
                    if let Ok(text) =
                        fetch_text_small(client, &sha_asset.browser_download_url).await
                    {
                        info.sha256 = parse_sha256_from_checksum_text(&text, &info.asset_name);
                    }
                }
            }
        }
    }

    if let Some(etag) = new_etag {
        state.db.set_setting_raw(etag_setting_key(engine), &etag)?;
    }

    if let Some(ref info) = selected {
        let json = serde_json::to_string(info)?;
        state
            .db
            .set_setting_raw(remote_setting_key(engine), &json)?;
    }

    Ok(selected)
}

async fn fetch_release_for_install(
    state: &AppState,
    engine: EngineType,
    requested_version: Option<&str>,
) -> AppResult<RemoteReleaseInfo> {
    let wanted = requested_version.map(str::trim).filter(|s| !s.is_empty());

    // Fast path: cached remote release matches requested version, matches current host OS/arch,
    // AND already carries a resolved SHA-256 digest (prevents foreign-OS cache poisoning and
    // ensures sibling `.sha256` assets are never bypassed).
    if let Some(cached) = state
        .db
        .get_setting_raw(remote_setting_key(engine))?
        .and_then(|raw| serde_json::from_str::<RemoteReleaseInfo>(&raw).ok())
    {
        let cached_matches_host = cached_asset_matches_host(
            engine,
            &cached.asset_name,
            OsTarget::current_host(),
            std::env::consts::ARCH,
        );
        if cached_matches_host && cached.sha256.is_some() {
            match wanted {
                None => return Ok(cached),
                Some(ver) if versions_match(&cached.version, &cached.tag_name, ver) => {
                    return Ok(cached);
                }
                _ => {}
            }
        }
    }

    let client = build_github_client(GITHUB_API_TIMEOUT)?;
    let url = format!(
        "https://api.github.com/repos/{}/releases?per_page=20",
        github_repo(engine)
    );
    let resp = client.get(&url).send().await?;
    if !resp.status().is_success() {
        return Err(AppError::Internal(format!(
            "failed to query GitHub releases for {} (HTTP {})",
            github_repo(engine),
            resp.status()
        )));
    }

    let releases: Vec<GitHubRelease> = resp.json().await?;
    let mut info = pick_best_release(
        engine,
        &releases,
        OsTarget::current_host(),
        std::env::consts::ARCH,
        wanted,
    )
    .ok_or_else(|| {
        AppError::NotFound(format!(
            "no compatible {} release asset found for {}/{} (requested: {:?})",
            engine,
            OsTarget::current_host(),
            std::env::consts::ARCH,
            wanted
        ))
    })?;

    // If the release asset lacks a built-in digest, look for a sibling `.sha256` asset and fetch it.
    if info.sha256.is_none() {
        if let Some(rel) = releases.iter().find(|r| r.tag_name == info.tag_name) {
            if let Some(sha_asset) = find_checksum_asset(&rel.assets, &info.asset_name) {
                if let Ok(text) = fetch_text_small(&client, &sha_asset.browser_download_url).await {
                    info.sha256 = parse_sha256_from_checksum_text(&text, &info.asset_name);
                }
            }
        }
    }

    Ok(info)
}

fn build_github_client(timeout: Duration) -> AppResult<Client> {
    let mut headers = HeaderMap::new();
    headers.insert(
        USER_AGENT,
        HeaderValue::from_static(concat!("camoufox-manager/", env!("CARGO_PKG_VERSION"))),
    );
    headers.insert(
        ACCEPT,
        HeaderValue::from_static("application/vnd.github+json"),
    );

    if let Ok(token) = std::env::var("GITHUB_TOKEN") {
        let trimmed = token.trim();
        if !trimmed.is_empty() {
            if let Ok(val) = HeaderValue::from_str(&format!("Bearer {trimmed}")) {
                headers.insert(AUTHORIZATION, val);
            }
        }
    }

    let client = Client::builder()
        .default_headers(headers)
        .timeout(timeout)
        .build()?;
    Ok(client)
}

async fn fetch_text_small(client: &Client, url: &str) -> AppResult<String> {
    let resp = client.get(url).send().await?;
    if !resp.status().is_success() {
        return Err(AppError::Internal(format!(
            "checksum fetch returned HTTP {}",
            resp.status()
        )));
    }
    let text = resp.text().await?;
    Ok(text)
}

fn pick_best_release(
    engine: EngineType,
    releases: &[GitHubRelease],
    host_os: OsTarget,
    arch: &str,
    requested_version: Option<&str>,
) -> Option<RemoteReleaseInfo> {
    let candidates: Vec<&GitHubRelease> = releases
        .iter()
        .filter(|rel| !rel.draft)
        .filter(|rel| match requested_version {
            Some(ver) => versions_match(&normalize_tag(&rel.tag_name), &rel.tag_name, ver),
            None => true,
        })
        .collect();

    // Prefer non-prerelease builds when no explicit version was requested, then fall back to prereleases.
    let ordered: Vec<&GitHubRelease> = if requested_version.is_none() {
        let mut stable: Vec<&GitHubRelease> = candidates
            .iter()
            .copied()
            .filter(|r| !r.prerelease)
            .collect();
        let pre: Vec<&GitHubRelease> = candidates
            .iter()
            .copied()
            .filter(|r| r.prerelease)
            .collect();
        stable.extend(pre);
        stable
    } else {
        candidates
    };

    for rel in ordered {
        if let Some(asset) = select_release_asset(engine, &rel.assets, host_os, arch) {
            let sha256 = asset
                .digest
                .as_deref()
                .and_then(|d| d.strip_prefix("sha256:").or(Some(d)))
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit()));

            return Some(RemoteReleaseInfo {
                engine,
                version: normalize_tag(&rel.tag_name),
                tag_name: rel.tag_name.clone(),
                asset_name: asset.name.clone(),
                download_url: asset.browser_download_url.clone(),
                size_bytes: asset.size,
                sha256,
                published_at: rel.published_at.clone(),
                prerelease: rel.prerelease,
            });
        }
    }

    None
}

fn select_release_asset<'a>(
    engine: EngineType,
    assets: &'a [GitHubAsset],
    host_os: OsTarget,
    arch: &str,
) -> Option<&'a GitHubAsset> {
    let arch_l = arch.to_ascii_lowercase();
    let is_arm64 = arch_l == "aarch64" || arch_l == "arm64";

    let mut scored: Vec<(i32, &GitHubAsset)> = Vec::new();
    for asset in assets {
        let name = asset.name.to_ascii_lowercase();
        if name.ends_with(".sha256")
            || name.ends_with(".sha256sum")
            || name.ends_with(".sig")
            || name.ends_with(".asc")
            || name.ends_with(".txt")
            || name.ends_with(".json")
        {
            continue;
        }

        let is_archive = name.ends_with(".zip")
            || name.ends_with(".tar.xz")
            || name.ends_with(".txz")
            || name.ends_with(".tar.gz")
            || name.ends_with(".tgz");
        if !is_archive {
            continue;
        }

        let score = match engine {
            EngineType::Camoucat => score_camoucat_asset(&name, host_os, is_arm64),
            EngineType::Chromium => score_chromium_asset(&name, host_os, is_arm64),
        };
        if score > 0 {
            scored.push((score, asset));
        }
    }

    scored.sort_by_key(|a| std::cmp::Reverse(a.0));
    scored.first().map(|(_, asset)| *asset)
}

fn cached_asset_matches_host(
    engine: EngineType,
    asset_name: &str,
    host_os: OsTarget,
    arch: &str,
) -> bool {
    let arch_l = arch.to_ascii_lowercase();
    let is_arm64 = arch_l == "aarch64" || arch_l == "arm64";
    let lower = asset_name.to_ascii_lowercase();
    let score = match engine {
        EngineType::Camoucat => score_camoucat_asset(&lower, host_os, is_arm64),
        EngineType::Chromium => score_chromium_asset(&lower, host_os, is_arm64),
    };
    score > 0
}

fn asset_tokens(name: &str) -> Vec<&str> {
    name.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|tok| !tok.is_empty())
        .collect()
}

fn is_macos_asset(tokens: &[&str]) -> bool {
    tokens
        .iter()
        .any(|t| matches!(*t, "darwin" | "macos" | "mac" | "osx" | "apple"))
}

fn is_windows_asset(tokens: &[&str]) -> bool {
    !is_macos_asset(tokens)
        && tokens
            .iter()
            .any(|t| matches!(*t, "win" | "windows" | "win64" | "win32" | "mingw" | "msvc"))
}

fn is_linux_asset(tokens: &[&str]) -> bool {
    !is_macos_asset(tokens)
        && !is_windows_asset(tokens)
        && tokens.iter().any(|t| matches!(*t, "linux" | "lin"))
}

fn score_camoucat_asset(name: &str, host_os: OsTarget, is_arm64: bool) -> i32 {
    let tokens = asset_tokens(name);
    let os_match = match host_os {
        OsTarget::Linux => is_linux_asset(&tokens),
        OsTarget::Windows => is_windows_asset(&tokens),
        OsTarget::Macos => is_macos_asset(&tokens),
    };
    if !os_match {
        return 0;
    }

    let mentions_arm = tokens.iter().any(|t| matches!(*t, "arm64" | "aarch64"));
    let mentions_x64 = name.contains("x86_64")
        || tokens
            .iter()
            .any(|t| matches!(*t, "amd64" | "x64" | "win64"));
    let mentions_x86 = !mentions_x64
        && tokens
            .iter()
            .any(|t| matches!(*t, "i686" | "i386" | "x86" | "win32"));

    if is_arm64 && (mentions_x64 || mentions_x86) && !mentions_arm {
        return 0;
    }
    if !is_arm64 && (mentions_arm || mentions_x86) && !mentions_x64 {
        return 0;
    }

    let mut score = 10;
    if (is_arm64 && mentions_arm) || (!is_arm64 && mentions_x64) {
        score += 20;
    }
    if name.ends_with(".zip") {
        score += 5;
    }
    score
}

fn score_chromium_asset(name: &str, host_os: OsTarget, is_arm64: bool) -> i32 {
    let tokens = asset_tokens(name);
    let os_match = match host_os {
        OsTarget::Linux => is_linux_asset(&tokens) && tokens.contains(&"linux"),
        OsTarget::Windows => is_windows_asset(&tokens),
        OsTarget::Macos => is_macos_asset(&tokens),
    };
    if !os_match {
        return 0;
    }

    let mentions_arm = tokens.iter().any(|t| matches!(*t, "arm64" | "aarch64"));
    let mentions_x64 = name.contains("x86_64")
        || tokens
            .iter()
            .any(|t| matches!(*t, "amd64" | "x64" | "win64"));
    let mentions_x86 = !mentions_x64
        && tokens
            .iter()
            .any(|t| matches!(*t, "i686" | "i386" | "x86" | "win32"));

    if is_arm64 && (mentions_x64 || mentions_x86) && !mentions_arm {
        return 0;
    }
    if !is_arm64 && (mentions_arm || mentions_x86) && !mentions_x64 {
        return 0;
    }

    let mut score = 10;
    if (is_arm64 && mentions_arm) || (!is_arm64 && mentions_x64) {
        score += 15;
    }
    if name.ends_with(".tar.xz") || name.ends_with(".zip") {
        score += 8;
    } else if name.ends_with(".tar.gz") {
        score += 5;
    }
    score
}

fn find_checksum_asset<'a>(
    assets: &'a [GitHubAsset],
    target_asset_name: &str,
) -> Option<&'a GitHubAsset> {
    let exact = format!("{target_asset_name}.sha256").to_ascii_lowercase();
    assets
        .iter()
        .find(|a| a.name.to_ascii_lowercase() == exact)
        .or_else(|| {
            assets.iter().find(|a| {
                let n = a.name.to_ascii_lowercase();
                n.contains("sha256")
                    && (n.ends_with(".txt") || n.ends_with(".sha256") || n.ends_with("sums"))
            })
        })
}

fn parse_sha256_from_checksum_text(text: &str, target_asset_name: &str) -> Option<String> {
    let target_lower = target_asset_name.to_ascii_lowercase();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(first) = parts.next() else {
            continue;
        };
        let is_hex64 = first.len() == 64 && first.chars().all(|c| c.is_ascii_hexdigit());
        if !is_hex64 {
            continue;
        }
        match parts.next() {
            Some(file_part) => {
                let clean = file_part.trim_start_matches('*').to_ascii_lowercase();
                if clean == target_lower || clean.ends_with(&format!("/{target_lower}")) {
                    return Some(first.to_ascii_lowercase());
                }
            }
            None => {
                // Single-hash `.sha256` file without filename.
                return Some(first.to_ascii_lowercase());
            }
        }
    }
    None
}

fn normalize_tag(tag: &str) -> String {
    tag.trim()
        .strip_prefix('v')
        .or_else(|| tag.trim().strip_prefix('V'))
        .unwrap_or_else(|| tag.trim())
        .to_string()
}

fn versions_match(normalized: &str, tag: &str, requested: &str) -> bool {
    let req_norm = normalize_tag(requested);
    normalized.eq_ignore_ascii_case(&req_norm) || tag.eq_ignore_ascii_case(requested)
}

// ============================================================================
// Asynchronous Core Download, Verify, Atomic Extract & Activate
// ============================================================================

/// Read the current status of a core installation task by `task_id`.
pub async fn get_core_task(state: &AppState, task_id: &str) -> Option<CoreTaskStatus> {
    let tasks = state.core_tasks.read().await;
    tasks.get(task_id).cloned()
}

/// Start an asynchronous background core install task (download with HTTP Range resume,
/// SHA-256 verification, atomic `.tmp` -> final rename extraction, DB registration, and optional
/// activation + Smart UA Sync). Returns `task_id` immediately.
pub async fn start_install_core(state: Arc<AppState>, req: InstallCoreReq) -> AppResult<String> {
    let task_id = Uuid::new_v4().to_string();
    let now = now_rfc3339();
    let initial_version = req.version.clone().unwrap_or_else(|| "latest".to_string());

    let initial_status = CoreTaskStatus {
        task_id: task_id.clone(),
        engine: req.engine,
        version: initial_version,
        state: CoreTaskState::Pending,
        downloaded_bytes: 0,
        total_bytes: None,
        progress_pct: 0.0,
        message: "Resolving release metadata...".to_string(),
        error: None,
        started_at: now.clone(),
        updated_at: now,
    };

    {
        let mut tasks = state.core_tasks.write().await;
        let already_running = tasks.values().any(|t| {
            t.engine == req.engine
                && !matches!(t.state, CoreTaskState::Completed | CoreTaskState::Failed)
        });
        if already_running {
            return Err(AppError::Conflict(format!(
                "an installation for {} core is already in progress",
                req.engine
            )));
        }
        tasks.insert(task_id.clone(), initial_status);
        prune_finished_core_tasks(&mut tasks, MAX_RETAINED_CORE_TASKS);
    }

    let task_id_bg = task_id.clone();
    tokio::spawn(async move {
        if let Err(err) = run_install_core_task(Arc::clone(&state), &task_id_bg, req).await {
            tracing::error!(
                task_id = %task_id_bg,
                error = %err,
                "browser core installation task failed"
            );
            update_task(&state, &task_id_bg, |t| {
                t.state = CoreTaskState::Failed;
                t.error = Some(err.to_string());
                t.message = format!("Installation failed: {err}");
            })
            .await;
        }
    });

    Ok(task_id)
}

async fn update_task<F>(state: &AppState, task_id: &str, mutate: F)
where
    F: FnOnce(&mut CoreTaskStatus),
{
    let mut tasks = state.core_tasks.write().await;
    let finished = if let Some(entry) = tasks.get_mut(task_id) {
        mutate(entry);
        entry.updated_at = now_rfc3339();
        matches!(
            entry.state,
            CoreTaskState::Completed | CoreTaskState::Failed
        )
    } else {
        false
    };
    if finished {
        prune_finished_core_tasks(&mut tasks, MAX_RETAINED_CORE_TASKS);
    }
}

fn prune_finished_core_tasks(
    tasks: &mut std::collections::HashMap<String, CoreTaskStatus>,
    max_retained: usize,
) {
    if tasks.len() <= max_retained {
        return;
    }
    let excess = tasks.len() - max_retained;
    let mut finished_ids: Vec<(String, String, String)> = tasks
        .iter()
        .filter(|(_, status)| {
            matches!(
                status.state,
                CoreTaskState::Completed | CoreTaskState::Failed
            )
        })
        .map(|(id, status)| {
            (
                status.updated_at.clone(),
                status.started_at.clone(),
                id.clone(),
            )
        })
        .collect();
    finished_ids.sort();
    for (_, _, id) in finished_ids.into_iter().take(excess) {
        tasks.remove(&id);
    }
}

async fn run_install_core_task(
    state: Arc<AppState>,
    task_id: &str,
    req: InstallCoreReq,
) -> AppResult<()> {
    let release = fetch_release_for_install(&state, req.engine, req.version.as_deref()).await?;
    let safe_ver = sanitize_version_dir(&release.version)?;

    update_task(&state, task_id, |t| {
        t.version = release.version.clone();
        t.state = CoreTaskState::Downloading;
        t.total_bytes = (release.size_bytes > 0).then_some(release.size_bytes);
        t.message = format!("Downloading {} ({})", release.asset_name, release.version);
    })
    .await;

    let engine_dir = state.paths.cores_dir.join(req.engine.as_str());
    fs::create_dir_all(&engine_dir)?;
    let download_path = engine_dir.join(format!("{safe_ver}.download"));

    download_with_resume(&state, task_id, &release, &download_path).await?;

    // Verify SHA-256 checksum on blocking pool.
    update_task(&state, task_id, |t| {
        t.state = CoreTaskState::Verifying;
        t.message = "Verifying SHA-256 checksum...".to_string();
    })
    .await;

    let dl_for_hash = download_path.clone();
    let actual_sha256 = tokio::task::spawn_blocking(move || sha256_file(&dl_for_hash))
        .await
        .map_err(|err| AppError::Internal(format!("sha256 task join error: {err}")))??;

    if let Some(expected_sha) = release.sha256.as_deref() {
        if !actual_sha256.eq_ignore_ascii_case(expected_sha) {
            let _ = fs::remove_file(&download_path);
            return Err(AppError::Internal(format!(
                "SHA-256 mismatch for {}: expected {expected_sha}, got {actual_sha256}",
                release.asset_name
            )));
        }
    }

    // Extract into `<ver>.tmp/` and atomically rename to `<ver>/`.
    update_task(&state, task_id, |t| {
        t.state = CoreTaskState::Extracting;
        t.message = format!("Extracting {}...", release.asset_name);
    })
    .await;

    let tmp_dir = engine_dir.join(format!("{safe_ver}.tmp"));
    let final_dir = engine_dir.join(&safe_ver);
    let asset_name = release.asset_name.clone();
    let engine = req.engine;
    let dl_for_extract = download_path.clone();
    let tmp_for_extract = tmp_dir.clone();
    let final_for_extract = final_dir.clone();
    let data_dir = state.paths.data_dir.clone();

    let (binary_rel_path, rel_path, archive_size) = tokio::task::spawn_blocking(move || {
        extract_and_promote_core(
            engine,
            &safe_ver,
            &asset_name,
            &dl_for_extract,
            &tmp_for_extract,
            &final_for_extract,
            &data_dir,
        )
    })
    .await
    .map_err(|err| AppError::Internal(format!("extract task join error: {err}")))??;

    let core_record = CoreVersion {
        id: None,
        engine: req.engine,
        version: release.version.clone(),
        channel: if release.prerelease {
            "prerelease".to_string()
        } else {
            "official".to_string()
        },
        rel_path,
        binary_rel_path,
        sha256: Some(actual_sha256),
        size_bytes: if release.size_bytes > 0 {
            release.size_bytes
        } else {
            archive_size
        },
        is_active: false,
        installed_at: now_rfc3339(),
        metadata: serde_json::json!({
            "tag_name": release.tag_name,
            "asset_name": release.asset_name,
            "published_at": release.published_at,
            "source": "github_release",
        }),
    };
    state.db.upsert_core_version(&core_record)?;

    let mut completion_note = format!("Installed {} {}", req.engine, release.version);

    if req.activate {
        update_task(&state, task_id, |t| {
            t.state = CoreTaskState::Activating;
            t.message = format!(
                "Activating {} {} and running Smart UA Sync...",
                req.engine, release.version
            );
        })
        .await;

        let upgraded = activate_core(
            &state,
            ActivateCoreReq {
                engine: req.engine,
                version: release.version.clone(),
                upgrade_auto_profiles: true,
            },
        )?;
        completion_note = format!(
            "Installed and activated {} {} ({upgraded} auto profiles UA-synced)",
            req.engine, release.version
        );
    }

    update_task(&state, task_id, |t| {
        t.state = CoreTaskState::Completed;
        t.progress_pct = 100.0;
        t.message = completion_note;
    })
    .await;

    Ok(())
}

fn extract_and_promote_core(
    engine: EngineType,
    safe_ver: &str,
    asset_name: &str,
    dl_for_extract: &Path,
    tmp_for_extract: &Path,
    final_for_extract: &Path,
    data_dir: &Path,
) -> AppResult<(String, String, u64)> {
    let archive_size = fs::metadata(dl_for_extract).map(|m| m.len()).unwrap_or(0);
    if tmp_for_extract.exists() {
        fs::remove_dir_all(tmp_for_extract)?;
    }
    fs::create_dir_all(tmp_for_extract)?;

    // Extract & validate the archive. On any failure, clean up both `.tmp` and the corrupt
    // `.download` archive so retries never hit HTTP 416 on a corrupt same-size file.
    let extract_res: AppResult<()> = (|| {
        extract_archive_safe(dl_for_extract, asset_name, tmp_for_extract)?;
        flatten_single_wrapper_dir(tmp_for_extract)?;

        let engine_impl = engine_for(engine);
        let binary_in_tmp = engine_impl.binary_path(tmp_for_extract);
        if !binary_in_tmp.is_file() {
            return Err(AppError::Internal(format!(
                "extracted archive `{asset_name}` did not contain a valid {engine} executable"
            )));
        }

        ensure_executable_perms(&binary_in_tmp)?;
        Ok(())
    })();

    if let Err(err) = extract_res {
        let _ = fs::remove_dir_all(tmp_for_extract);
        let _ = fs::remove_file(dl_for_extract);
        return Err(err);
    }

    // Atomic promotion into versioned sibling directory (never overwrite live binaries in place).
    let promote_res: AppResult<()> = if final_for_extract.exists() {
        let old_backup = sibling_old_dir(final_for_extract);
        if old_backup.exists() {
            let _ = fs::remove_dir_all(&old_backup);
        }
        fs::rename(final_for_extract, &old_backup)?;
        if let Err(err) = fs::rename(tmp_for_extract, final_for_extract) {
            let _ = fs::rename(&old_backup, final_for_extract);
            Err(AppError::Io(err))
        } else {
            let _ = fs::remove_dir_all(&old_backup);
            Ok(())
        }
    } else {
        fs::rename(tmp_for_extract, final_for_extract).map_err(AppError::Io)
    };

    if let Err(err) = promote_res {
        let _ = fs::remove_dir_all(tmp_for_extract);
        return Err(err);
    }

    let _ = fs::remove_file(dl_for_extract);

    let engine_impl = engine_for(engine);
    let final_binary = engine_impl.binary_path(final_for_extract);
    let rel_path = final_for_extract
        .strip_prefix(data_dir)
        .map(path_to_forward_slashes)
        .unwrap_or_else(|_| format!("cores/{}/{safe_ver}", engine.as_str()));
    let binary_rel_path = final_binary
        .strip_prefix(data_dir)
        .map(path_to_forward_slashes)
        .unwrap_or_else(|_| format!("{rel_path}/{}", engine.as_str()));

    Ok((binary_rel_path, rel_path, archive_size))
}

async fn download_with_resume(
    state: &AppState,
    task_id: &str,
    release: &RemoteReleaseInfo,
    dest_path: &Path,
) -> AppResult<()> {
    download_with_resume_timeout(
        state,
        task_id,
        release,
        dest_path,
        DOWNLOAD_CHUNK_READ_TIMEOUT,
    )
    .await
}

async fn download_with_resume_timeout(
    state: &AppState,
    task_id: &str,
    release: &RemoteReleaseInfo,
    dest_path: &Path,
    chunk_timeout: Duration,
) -> AppResult<()> {
    let client = Client::builder()
        .connect_timeout(DOWNLOAD_CONNECT_TIMEOUT)
        .read_timeout(chunk_timeout)
        .user_agent(concat!("camoufox-manager/", env!("CARGO_PKG_VERSION")))
        .build()?;

    let mut existing_len = fs::metadata(dest_path).map(|m| m.len()).unwrap_or(0);
    let mut resp = {
        let mut req = client.get(&release.download_url);
        if existing_len > 0 {
            req = req.header(RANGE, format!("bytes={existing_len}-"));
        }
        tokio::time::timeout(chunk_timeout, req.send())
            .await
            .map_err(|_| {
                AppError::Internal(format!(
                    "download response timed out for {} after {}s",
                    release.asset_name,
                    chunk_timeout.as_secs()
                ))
            })??
    };
    let mut status = resp.status();

    if status == StatusCode::RANGE_NOT_SATISFIABLE {
        if release.size_bytes > 0 && existing_len == release.size_bytes {
            update_task(state, task_id, |t| {
                t.downloaded_bytes = existing_len;
                t.total_bytes = Some(existing_len);
                t.progress_pct = 100.0;
            })
            .await;
            return Ok(());
        }
        // Stale or oversized `.download` file: remove and retry once from byte 0 so retries never wedge.
        tracing::warn!(
            asset = %release.asset_name,
            existing_len,
            expected_size = release.size_bytes,
            "received HTTP 416 on partial core download; resetting file and retrying from byte 0"
        );
        let _ = fs::remove_file(dest_path);
        existing_len = 0;
        resp = tokio::time::timeout(chunk_timeout, client.get(&release.download_url).send())
            .await
            .map_err(|_| {
                AppError::Internal(format!(
                    "download retry timed out for {} after {}s",
                    release.asset_name,
                    chunk_timeout.as_secs()
                ))
            })??;
        status = resp.status();
    }

    if !status.is_success() && status != StatusCode::PARTIAL_CONTENT {
        return Err(AppError::Internal(format!(
            "download failed for {} with HTTP {status}",
            release.asset_name
        )));
    }

    let resuming = status == StatusCode::PARTIAL_CONTENT && existing_len > 0;
    let mut downloaded = if resuming { existing_len } else { 0 };
    let total_bytes = match resp.content_length() {
        Some(len) => Some(downloaded.saturating_add(len)),
        None if release.size_bytes > 0 => Some(release.size_bytes),
        None => None,
    };

    let mut file = if resuming {
        tokio::fs::OpenOptions::new()
            .append(true)
            .open(dest_path)
            .await?
    } else {
        tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(dest_path)
            .await?
    };

    let mut stream = resp.bytes_stream();
    let mut last_report_bytes = downloaded;
    let mut last_report_time = Instant::now();

    loop {
        let next_chunk = tokio::time::timeout(chunk_timeout, stream.next())
            .await
            .map_err(|_| {
                AppError::Internal(format!(
                    "download stalled for {} (no data for {}s)",
                    release.asset_name,
                    chunk_timeout.as_secs()
                ))
            })?;
        let Some(chunk_res) = next_chunk else {
            break;
        };
        let chunk = chunk_res?;
        file.write_all(&chunk).await?;
        downloaded = downloaded.saturating_add(chunk.len() as u64);

        if downloaded.saturating_sub(last_report_bytes) >= PROGRESS_UPDATE_BYTES
            || last_report_time.elapsed() >= PROGRESS_UPDATE_INTERVAL
        {
            let pct = total_bytes
                .filter(|&tot| tot > 0)
                .map(|tot| ((downloaded as f64 / tot as f64) * 100.0).min(99.9) as f32)
                .unwrap_or(0.0);
            update_task(state, task_id, |t| {
                t.downloaded_bytes = downloaded;
                t.total_bytes = total_bytes;
                t.progress_pct = pct;
            })
            .await;
            last_report_bytes = downloaded;
            last_report_time = Instant::now();
        }
    }

    file.flush().await?;
    file.sync_all().await?;

    update_task(state, task_id, |t| {
        t.downloaded_bytes = downloaded;
        t.total_bytes = total_bytes.or(Some(downloaded));
        t.progress_pct = 100.0;
    })
    .await;

    Ok(())
}

// ============================================================================
// Core Activation (+ Smart UA Sync) & Safe Removal
// ============================================================================

/// Set the active core for `req.engine` transactionally in SQLite. When
/// `req.upgrade_auto_profiles` is `true`, updates all `CorePolicy::Auto` profiles of that engine
/// via `crate::fingerprint::smart_ua_sync` while preserving hardware/screen/WebGL/seed fields.
///
/// Returns the number of profiles whose User-Agent / Client Hints were updated.
pub fn activate_core(state: &AppState, req: ActivateCoreReq) -> AppResult<usize> {
    let core = state
        .db
        .get_core_version(req.engine, &req.version)?
        .ok_or_else(|| {
            AppError::NotFound(format!(
                "{} core version `{}` is not installed",
                req.engine, req.version
            ))
        })?;

    let core_dir = resolve_core_dir(&state.paths, &core)?;
    let binary = engine_for(req.engine).binary_path(&core_dir);
    if !binary.is_file() {
        return Err(AppError::NotFound(format!(
            "cannot activate {} `{}`: binary missing at {}",
            req.engine,
            req.version,
            binary.display()
        )));
    }

    state.db.set_active_core(req.engine, &req.version)?;

    if !req.upgrade_auto_profiles {
        return Ok(0);
    }

    let auto_profiles = state.db.list_auto_profiles_by_engine(req.engine)?;
    let mut upgraded = 0usize;
    let now = now_rfc3339();

    for mut profile in auto_profiles {
        let changed =
            crate::fingerprint::smart_ua_sync(&mut profile.fingerprint, req.engine, &req.version);
        if changed {
            profile.updated_at = now.clone();
            state.db.update_profile(&profile)?;
            upgraded += 1;
        }
    }

    tracing::info!(
        engine = %req.engine,
        version = %req.version,
        upgraded_profiles = upgraded,
        "activated browser core"
    );

    Ok(upgraded)
}

/// Remove an installed core version safely. Refuses with `AppError::Conflict` if any currently
/// running profile is using `(engine, version)`. Managed directories under `data/cores/` are
/// removed from disk; external system cache entries are unregistered from DB without deleting
/// the host system cache.
pub async fn remove_core(state: &AppState, engine: EngineType, version: &str) -> AppResult<()> {
    let core = state
        .db
        .get_core_version(engine, version)?
        .ok_or_else(|| AppError::NotFound(format!("{engine} core `{version}`")))?;

    // Check whether any live running profile uses this exact engine & version.
    {
        let running = state.running_profiles.read().await;
        let in_use: Vec<String> = running
            .values()
            .filter(|entry| {
                entry.engine == engine && entry.core_version == version && entry.handle.is_alive()
            })
            .map(|entry| entry.profile_id.clone())
            .collect();
        if !in_use.is_empty() {
            return Err(AppError::Conflict(format!(
                "cannot remove {engine} core `{version}` while running in profiles: {}",
                in_use.join(", ")
            )));
        }
    }

    // Delete managed core directory on disk (strictly within `data/cores/`).
    if !core.rel_path.starts_with(EXTERNAL_CAMOUCAT_PREFIX) {
        let core_dir = state.paths.resolve_rel(&core.rel_path)?;
        if core_dir.starts_with(&state.paths.cores_dir) && core_dir.exists() {
            let dir_to_delete = core_dir.clone();
            tokio::task::spawn_blocking(move || fs::remove_dir_all(&dir_to_delete))
                .await
                .map_err(|err| AppError::Internal(format!("remove_core join error: {err}")))??;
        }
    }

    state.db.delete_core_version(engine, version)?;

    // If we just removed the active core, promote another installed version if available.
    if core.is_active {
        let remaining = state.db.list_core_versions(Some(engine))?;
        if let Some(next_core) = remaining.first() {
            let _ = state.db.set_active_core(engine, &next_core.version);
        }
    }

    tracing::info!(engine = %engine, version, "removed browser core");
    Ok(())
}

// ============================================================================
// Archive Extraction, SHA-256 & Path Helpers
// ============================================================================

fn sha256_file(path: &Path) -> AppResult<String> {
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

fn extract_archive_safe(archive_path: &Path, asset_name: &str, dest_dir: &Path) -> AppResult<()> {
    let lower = asset_name.to_ascii_lowercase();
    if lower.ends_with(".zip") {
        extract_zip_safe(archive_path, dest_dir)
    } else if lower.ends_with(".tar.xz") || lower.ends_with(".txz") {
        let file = File::open(archive_path)?;
        let decoder = XzDecoder::new(file);
        extract_tar_safe(decoder, dest_dir)
    } else if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        let file = File::open(archive_path)?;
        let decoder = GzDecoder::new(file);
        extract_tar_safe(decoder, dest_dir)
    } else {
        Err(AppError::Unsupported(format!(
            "unsupported core archive format: {asset_name}"
        )))
    }
}

fn extract_zip_safe(archive_path: &Path, dest_dir: &Path) -> AppResult<()> {
    let file = File::open(archive_path)?;
    let mut archive = ZipArchive::new(file)
        .map_err(|err| AppError::Internal(format!("invalid zip archive: {err}")))?;

    for idx in 0..archive.len() {
        let mut entry = archive
            .by_index(idx)
            .map_err(|err| AppError::Internal(format!("zip entry error: {err}")))?;

        let rel_path = entry.enclosed_name().ok_or_else(|| {
            AppError::BadRequest(format!(
                "zip archive contains unsafe path traversal entry: {}",
                entry.name()
            ))
        })?;
        let out_path = dest_dir.join(rel_path);

        if entry.is_dir() {
            fs::create_dir_all(&out_path)?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out_file = File::create(&out_path)?;
            io::copy(&mut entry, &mut out_file)?;

            #[cfg(unix)]
            if let Some(mode) = entry.unix_mode() {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&out_path, fs::Permissions::from_mode(mode & 0o777));
            }
        }
    }

    Ok(())
}

fn extract_tar_safe<R: Read>(reader: R, dest_dir: &Path) -> AppResult<()> {
    let canon_dest = fs::canonicalize(dest_dir)?;
    let mut archive = Archive::new(reader);
    let entries = archive.entries()?;

    for entry_res in entries {
        let mut entry = entry_res?;
        let rel = entry.path()?.into_owned();
        let out_path = safe_join_path(dest_dir, &rel)?;
        ensure_no_symlink_ancestors(dest_dir, &canon_dest, &out_path)?;

        if entry.header().entry_type().is_dir() {
            if let Ok(meta) = fs::symlink_metadata(&out_path) {
                if meta.file_type().is_symlink() {
                    return Err(AppError::BadRequest(format!(
                        "tar directory entry collides with existing symlink: {}",
                        rel.display()
                    )));
                }
            }
            fs::create_dir_all(&out_path)?;
        } else if entry.header().entry_type().is_file() {
            if let Ok(meta) = fs::symlink_metadata(&out_path) {
                if meta.file_type().is_symlink() {
                    return Err(AppError::BadRequest(format!(
                        "tar file entry collides with existing symlink: {}",
                        rel.display()
                    )));
                }
            }
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
                ensure_no_symlink_ancestors(dest_dir, &canon_dest, &out_path)?;
            }
            let mut out_file = File::create(&out_path)?;
            io::copy(&mut entry, &mut out_file)?;

            #[cfg(unix)]
            if let Ok(mode) = entry.header().mode() {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&out_path, fs::Permissions::from_mode(mode & 0o777));
            }
        } else if entry.header().entry_type().is_symlink() {
            let target = entry
                .link_name()?
                .ok_or_else(|| {
                    AppError::BadRequest(format!(
                        "tar symlink entry missing target: {}",
                        rel.display()
                    ))
                })?
                .into_owned();
            validate_relative_symlink_target(dest_dir, &out_path, &target)?;

            #[cfg(unix)]
            {
                if let Some(parent) = out_path.parent() {
                    fs::create_dir_all(parent)?;
                    ensure_no_symlink_ancestors(dest_dir, &canon_dest, &out_path)?;
                }
                if out_path.symlink_metadata().is_ok() {
                    let _ = fs::remove_file(&out_path);
                }
                std::os::unix::fs::symlink(&target, &out_path)?;
            }
            #[cfg(not(unix))]
            {
                tracing::debug!(
                    link = %out_path.display(),
                    target = %target.display(),
                    "skipping POSIX symlink entry on non-Unix host"
                );
            }
        }
    }

    Ok(())
}

/// Reject chained-symlink tar traversal attacks by verifying that no existing ancestor directory
/// between `dest_dir` and `out_path` is a symlink and that the deepest existing ancestor resolves
/// within `canon_dest`.
fn ensure_no_symlink_ancestors(
    dest_dir: &Path,
    canon_dest: &Path,
    out_path: &Path,
) -> AppResult<()> {
    let rel = out_path.strip_prefix(dest_dir).map_err(|_| {
        AppError::BadRequest(format!(
            "archive path escapes extraction directory: {}",
            out_path.display()
        ))
    })?;

    let mut cur = dest_dir.to_path_buf();
    let mut deepest_existing = dest_dir.to_path_buf();
    if let Some(parent) = rel.parent() {
        for comp in parent.components() {
            if let Component::Normal(part) = comp {
                cur.push(part);
                match fs::symlink_metadata(&cur) {
                    Ok(meta) => {
                        if meta.file_type().is_symlink() {
                            return Err(AppError::BadRequest(format!(
                                "archive entry traverses existing symlink ancestor: {}",
                                rel.display()
                            )));
                        }
                        deepest_existing = cur.clone();
                    }
                    Err(err) if err.kind() == io::ErrorKind::NotFound => break,
                    Err(err) => return Err(AppError::Io(err)),
                }
            }
        }
    }

    let canon_ancestor = fs::canonicalize(&deepest_existing)?;
    if !canon_ancestor.starts_with(canon_dest) {
        return Err(AppError::BadRequest(format!(
            "archive ancestor resolves outside extraction root: {}",
            rel.display()
        )));
    }
    Ok(())
}

/// Ensure a tar symlink target is strictly relative and lexically resolves within `dest_dir`.
fn validate_relative_symlink_target(
    dest_dir: &Path,
    link_path: &Path,
    target: &Path,
) -> AppResult<()> {
    if target.as_os_str().is_empty() || target.is_absolute() {
        return Err(AppError::BadRequest(format!(
            "unsafe absolute or empty symlink target in archive: {}",
            target.display()
        )));
    }

    let rel_link = link_path.strip_prefix(dest_dir).map_err(|_| {
        AppError::BadRequest(format!(
            "symlink path escapes extraction directory: {}",
            link_path.display()
        ))
    })?;

    let mut stack: Vec<std::ffi::OsString> = Vec::new();
    if let Some(parent) = rel_link.parent() {
        for comp in parent.components() {
            if let Component::Normal(part) = comp {
                stack.push(part.to_os_string());
            }
        }
    }

    for comp in target.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(part) => stack.push(part.to_os_string()),
            Component::ParentDir => {
                if stack.pop().is_none() {
                    return Err(AppError::BadRequest(format!(
                        "symlink target escapes extraction root: {} -> {}",
                        rel_link.display(),
                        target.display()
                    )));
                }
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(AppError::BadRequest(format!(
                    "unsafe symlink target in archive: {}",
                    target.display()
                )));
            }
        }
    }

    Ok(())
}

/// If extraction produced a single top-level wrapper directory (e.g. `chrome-linux64/`), move its
/// contents up one level so `data/cores/<engine>/<version>/` has a consistent flat layout.
fn flatten_single_wrapper_dir(root: &Path) -> AppResult<()> {
    let entries: Vec<PathBuf> = fs::read_dir(root)?
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .collect();

    if entries.len() != 1 || !entries[0].is_dir() {
        return Ok(());
    }

    let wrapper = &entries[0];
    let staging = root.join(".flatten-staging");
    fs::rename(wrapper, &staging)?;

    for item in fs::read_dir(&staging)? {
        let item = item?;
        let target = root.join(item.file_name());
        fs::rename(item.path(), target)?;
    }
    fs::remove_dir(&staging)?;
    Ok(())
}

fn ensure_executable_perms(binary: &Path) -> AppResult<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = fs::metadata(binary)?;
        let mode = meta.permissions().mode();
        if mode & 0o111 == 0 {
            fs::set_permissions(binary, fs::Permissions::from_mode(mode | 0o755))?;
        }
    }
    #[cfg(not(unix))]
    {
        let _ = binary;
    }
    Ok(())
}

/// Build `<dir>.old` as a sibling path without truncating dotted version segments
/// (unlike `Path::with_extension("old")`, which turns `136.0.7103.48` into `136.0.7103.old`).
fn sibling_old_dir(dir: &Path) -> PathBuf {
    let mut os_name = dir
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| std::ffi::OsString::from("core"));
    os_name.push(".old");
    dir.with_file_name(os_name)
}

fn sanitize_version_dir(version: &str) -> AppResult<String> {
    let trimmed = version.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return Err(AppError::BadRequest(format!(
            "invalid core version string: `{version}`"
        )));
    }
    let clean: String = trimmed
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if clean.contains("..") {
        return Err(AppError::BadRequest(format!(
            "invalid core version string: `{version}`"
        )));
    }
    Ok(clean)
}

fn safe_join_rel(base: &Path, rel: &str) -> AppResult<PathBuf> {
    safe_join_path(base, Path::new(rel))
}

fn safe_join_path(base: &Path, rel: &Path) -> AppResult<PathBuf> {
    if rel.is_absolute() {
        return Err(AppError::BadRequest(format!(
            "absolute path not allowed in archive/core path: {}",
            rel.display()
        )));
    }
    let mut normalized = PathBuf::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(part) => normalized.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(AppError::BadRequest(format!(
                    "path traversal rejected: {}",
                    rel.display()
                )));
            }
        }
    }
    Ok(base.join(normalized))
}

fn path_to_forward_slashes(path: &Path) -> String {
    path.components()
        .filter_map(|c| match c {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// Deterministic natural version comparator (handles numeric segments like `136.0.9.0 < 136.0.10.0`
/// and prerelease suffixes like `159.0-beta.9 < 159.0-beta.48 < 159.0`).
fn compare_version_strings(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;

    fn split_ver(s: &str) -> (&str, Option<&str>) {
        let trimmed = s.trim().trim_start_matches(['v', 'V']);
        match trimmed.split_once('-') {
            Some((main, pre)) => (main, Some(pre)),
            None => (trimmed, None),
        }
    }

    fn cmp_dot_parts(left: &str, right: &str) -> Ordering {
        let mut l_it = left.split(['.', '_']).filter(|p| !p.is_empty());
        let mut r_it = right.split(['.', '_']).filter(|p| !p.is_empty());
        loop {
            match (l_it.next(), r_it.next()) {
                (Some(lp), Some(rp)) => {
                    let ord = match (lp.parse::<u64>(), rp.parse::<u64>()) {
                        (Ok(ln), Ok(rn)) => ln.cmp(&rn),
                        _ => lp.to_ascii_lowercase().cmp(&rp.to_ascii_lowercase()),
                    };
                    if ord != Ordering::Equal {
                        return ord;
                    }
                }
                (Some(_), None) => return Ordering::Greater,
                (None, Some(_)) => return Ordering::Less,
                (None, None) => return Ordering::Equal,
            }
        }
    }

    let (a_main, a_pre) = split_ver(a);
    let (b_main, b_pre) = split_ver(b);
    let main_ord = cmp_dot_parts(a_main, b_main);
    if main_ord != Ordering::Equal {
        return main_ord;
    }

    match (a_pre, b_pre) {
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(ap), Some(bp)) => {
            let pre_ord = cmp_dot_parts(ap, bp);
            if pre_ord != Ordering::Equal {
                pre_ord
            } else {
                a.cmp(b)
            }
        }
        (None, None) => a.cmp(b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::atomic::{AtomicBool, Ordering};

    use tempfile::TempDir;
    use zip::write::SimpleFileOptions;

    use crate::config::{ProcessHandle, RunningProfileEntry};
    use crate::db::Database;
    use crate::models::FingerprintConfig;

    struct FakeAliveHandle(Arc<AtomicBool>);

    impl ProcessHandle for FakeAliveHandle {
        fn pid(&self) -> u32 {
            4242
        }

        fn is_alive(&self) -> bool {
            self.0.load(Ordering::SeqCst)
        }

        fn terminate(&self) -> AppResult<()> {
            self.0.store(false, Ordering::SeqCst);
            Ok(())
        }
    }

    fn setup_state_with_mock_cache() -> (TempDir, AppState) {
        let tmp = TempDir::new().expect("tempdir");
        let mut paths = AppPaths::from_root(tmp.path().join("app"));
        let sys_cache = tmp.path().join("sys-camoucat-cache");
        let core_dir = sys_cache.join("browsers/official/159.0-beta.48-712e6b1c");
        fs::create_dir_all(&core_dir).expect("mkdir cache");
        fs::write(
            sys_cache.join("config.json"),
            r#"{"active_version":"browsers/official/159.0-beta.48-712e6b1c"}"#,
        )
        .expect("config.json");
        fs::write(
            core_dir.join("version.json"),
            r#"{"version":"159.0","build":"beta.48","asset_size":1339237509,"sha256":"712e6b1c7485e040ac12b37444730c59623b79276260b99bb7c77295ac6d170b","created_at":"2026-12-14T11:29:51Z"}"#,
        )
        .expect("version.json");
        #[cfg(windows)]
        let bin_name = "camoucat.exe";
        #[cfg(not(windows))]
        let bin_name = "camoucat";
        fs::write(core_dir.join(bin_name), b"fake-camoucat").expect("bin");

        // Also seed a managed Chromium core under data/cores/chromium/136.0.0.0
        let chrom_dir = paths.cores_dir.join("chromium/136.0.0.0");
        fs::create_dir_all(&chrom_dir).expect("mkdir chrom");
        #[cfg(windows)]
        let chrom_bin = "chrome.exe";
        #[cfg(not(windows))]
        let chrom_bin = "chrome";
        fs::write(chrom_dir.join(chrom_bin), b"fake-chrome").expect("chrome bin");

        paths.system_camoucat_cache = Some(sys_cache);
        paths.ensure_dirs().expect("ensure dirs");
        let db = Database::open_in_memory().expect("db");
        let state = AppState::from_parts(paths, db, "tok".to_string());
        (tmp, state)
    }

    #[test]
    fn discover_and_resolve_cores_for_auto_and_pin() {
        let (_tmp, state) = setup_state_with_mock_cache();
        let count = discover_installed_cores(&state).expect("discover");
        assert_eq!(count, 2);

        let status = get_core_status(&state).expect("status");
        assert_eq!(
            status.camoucat.active_version.as_deref(),
            Some("159.0-beta.48")
        );
        assert_eq!(status.chromium.active_version.as_deref(), Some("136.0.0.0"));

        let now = now_rfc3339();
        let profile = Profile {
            id: "p-1".to_string(),
            name: "Auto Camoucat".to_string(),
            engine: EngineType::Camoucat,
            os_target: OsTarget::Windows,
            core_policy: CorePolicy::Auto,
            pinned_core_version: None,
            fingerprint: FingerprintConfig::baseline(EngineType::Camoucat, OsTarget::Windows),
            proxy_id: None,
            group_name: "default".to_string(),
            tags: Vec::new(),
            notes: String::new(),
            user_data_rel_path: "profiles/p-1".to_string(),
            last_launched_at: None,
            created_at: now.clone(),
            updated_at: now,
        };

        let (ver, bin) = resolve_core_binary(&state, &profile).expect("resolve auto");
        assert_eq!(ver, "159.0-beta.48");
        assert!(bin.is_file());
    }

    #[test]
    fn select_release_asset_picks_matching_os_and_arch() {
        let camou_assets = vec![
            GitHubAsset {
                name: "camoucat-159.0-beta.48-lin.x86_64.zip".to_string(),
                browser_download_url: "https://example.invalid/lin.zip".to_string(),
                size: 100,
                digest: None,
            },
            GitHubAsset {
                name: "camoucat-159.0-beta.48-win.x86_64.zip".to_string(),
                browser_download_url: "https://example.invalid/win.zip".to_string(),
                size: 100,
                digest: None,
            },
        ];

        assert_eq!(
            select_release_asset(
                EngineType::Camoucat,
                &camou_assets,
                OsTarget::Linux,
                "x86_64"
            )
            .map(|a| a.name.as_str()),
            Some("camoucat-159.0-beta.48-lin.x86_64.zip")
        );
        assert_eq!(
            select_release_asset(
                EngineType::Camoucat,
                &camou_assets,
                OsTarget::Windows,
                "x86_64"
            )
            .map(|a| a.name.as_str()),
            Some("camoucat-159.0-beta.48-win.x86_64.zip")
        );

        let chrom_assets = vec![
            GitHubAsset {
                name: "ungoogled-chromium_150.0.7871.186-1.1_darwin-x86_64.tar.xz".to_string(),
                browser_download_url: "https://example.invalid/darwin.tar.xz".to_string(),
                size: 100,
                digest: None,
            },
            GitHubAsset {
                name: "ungoogled-chromium-150.0.7871.186_linux.tar.xz".to_string(),
                browser_download_url: "https://example.invalid/lin.tar.xz".to_string(),
                size: 100,
                digest: None,
            },
            GitHubAsset {
                name: "ungoogled-chromium-150.0.7871.186_windows_x64.zip".to_string(),
                browser_download_url: "https://example.invalid/win.zip".to_string(),
                size: 100,
                digest: None,
            },
        ];

        assert_eq!(
            select_release_asset(
                EngineType::Chromium,
                &chrom_assets,
                OsTarget::Linux,
                "x86_64"
            )
            .map(|a| a.name.as_str()),
            Some("ungoogled-chromium-150.0.7871.186_linux.tar.xz")
        );
        assert_eq!(
            select_release_asset(
                EngineType::Chromium,
                &chrom_assets,
                OsTarget::Windows,
                "x86_64"
            )
            .map(|a| a.name.as_str()),
            Some("ungoogled-chromium-150.0.7871.186_windows_x64.zip")
        );

        // Windows must NEVER falsely match a macOS "darwin" asset (which contains substring "win").
        let darwin_only = vec![
            GitHubAsset {
                name: "camoucat-159.0-beta.48-darwin.x86_64.zip".to_string(),
                browser_download_url: "https://example.invalid/camou-darwin.zip".to_string(),
                size: 100,
                digest: None,
            },
            GitHubAsset {
                name: "ungoogled-chromium-150.0-darwin-x86_64.tar.xz".to_string(),
                browser_download_url: "https://example.invalid/chrom-darwin.tar.xz".to_string(),
                size: 100,
                digest: None,
            },
            GitHubAsset {
                name: "online-installer-159.0-x86_64.zip".to_string(),
                browser_download_url: "https://example.invalid/online.zip".to_string(),
                size: 100,
                digest: None,
            },
        ];
        assert!(select_release_asset(
            EngineType::Camoucat,
            &darwin_only,
            OsTarget::Windows,
            "x86_64"
        )
        .is_none());
        assert!(select_release_asset(
            EngineType::Chromium,
            &darwin_only,
            OsTarget::Windows,
            "x86_64"
        )
        .is_none());
        assert!(select_release_asset(
            EngineType::Camoucat,
            &darwin_only,
            OsTarget::Linux,
            "x86_64"
        )
        .is_none());
    }

    #[test]
    fn extract_tar_safe_preserves_internal_symlinks_and_rejects_escaping_symlinks() {
        // 1. Valid archive containing a file and a relative internal symlink.
        let mut tar_bytes = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut tar_bytes);
            let data = b"shared-library-bytes";
            let mut file_hdr = tar::Header::new_gnu();
            file_hdr.set_size(data.len() as u64);
            file_hdr.set_mode(0o755);
            file_hdr.set_cksum();
            builder
                .append_data(&mut file_hdr, "app/libfoo.so.1", &data[..])
                .expect("append file");

            let mut link_hdr = tar::Header::new_gnu();
            link_hdr.set_entry_type(tar::EntryType::Symlink);
            link_hdr.set_size(0);
            link_hdr.set_mode(0o777);
            builder
                .append_link(&mut link_hdr, "app/libfoo.so", "libfoo.so.1")
                .expect("append symlink");
            builder.finish().expect("finish tar");
        }

        let tmp = TempDir::new().expect("tempdir");
        let ok_dir = tmp.path().join("ok");
        fs::create_dir_all(&ok_dir).expect("mkdir ok");
        extract_tar_safe(&tar_bytes[..], &ok_dir).expect("extract valid tar");
        assert!(ok_dir.join("app/libfoo.so.1").is_file());
        #[cfg(unix)]
        {
            let link_meta = fs::symlink_metadata(ok_dir.join("app/libfoo.so")).expect("symlink");
            assert!(link_meta.file_type().is_symlink());
            assert_eq!(
                fs::read_link(ok_dir.join("app/libfoo.so")).expect("read_link"),
                PathBuf::from("libfoo.so.1")
            );
        }

        // 2. Archive containing an escaping relative symlink (`../../etc/passwd`) must fail.
        let mut escape_bytes = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut escape_bytes);
            let mut link_hdr = tar::Header::new_gnu();
            link_hdr.set_entry_type(tar::EntryType::Symlink);
            link_hdr.set_size(0);
            builder
                .append_link(&mut link_hdr, "app/evil", "../../etc/passwd")
                .expect("append escape symlink");
            builder.finish().expect("finish escape tar");
        }
        let esc_dir = tmp.path().join("escape");
        fs::create_dir_all(&esc_dir).expect("mkdir escape");
        assert!(extract_tar_safe(&escape_bytes[..], &esc_dir).is_err());

        // 3. Archive containing an absolute symlink (`/etc/passwd`) must fail.
        let mut abs_bytes = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut abs_bytes);
            let mut link_hdr = tar::Header::new_gnu();
            link_hdr.set_entry_type(tar::EntryType::Symlink);
            link_hdr.set_size(0);
            builder
                .append_link(&mut link_hdr, "app/evil_abs", "/etc/passwd")
                .expect("append abs symlink");
            builder.finish().expect("finish abs tar");
        }
        let abs_dir = tmp.path().join("abs");
        fs::create_dir_all(&abs_dir).expect("mkdir abs");
        assert!(extract_tar_safe(&abs_bytes[..], &abs_dir).is_err());
    }

    #[test]
    fn extract_zip_safe_roundtrip_and_zip_slip_rejection() {
        let tmp = TempDir::new().expect("tempdir");
        let good_zip = tmp.path().join("good.zip");
        {
            let file = File::create(&good_zip).expect("create zip");
            let mut writer = zip::ZipWriter::new(file);
            writer
                .start_file("chrome-linux64/chrome", SimpleFileOptions::default())
                .expect("start");
            writer.write_all(b"binary-bytes").expect("write");
            writer.finish().expect("finish");
        }

        let out_dir = tmp.path().join("extracted");
        fs::create_dir_all(&out_dir).expect("mkdir");
        extract_zip_safe(&good_zip, &out_dir).expect("extract good");
        flatten_single_wrapper_dir(&out_dir).expect("flatten");
        assert!(out_dir.join("chrome").is_file());

        // Malicious Zip Slip archive.
        let bad_zip = tmp.path().join("bad.zip");
        {
            let file = File::create(&bad_zip).expect("create bad zip");
            let mut writer = zip::ZipWriter::new(file);
            writer
                .start_file("../escape.txt", SimpleFileOptions::default())
                .expect("start");
            writer.write_all(b"evil").expect("write");
            writer.finish().expect("finish");
        }
        let bad_out = tmp.path().join("bad_out");
        fs::create_dir_all(&bad_out).expect("mkdir");
        assert!(extract_zip_safe(&bad_zip, &bad_out).is_err());
    }

    #[test]
    fn activate_core_upgrades_only_auto_profiles_and_preserves_hardware() {
        let (_tmp, state) = setup_state_with_mock_cache();
        discover_installed_cores(&state).expect("discover");

        // Add a second Camoucat core 160.0-beta.1
        let new_dir = state.paths.cores_dir.join("camoucat/160.0-beta.1");
        fs::create_dir_all(&new_dir).expect("mkdir 160");
        #[cfg(windows)]
        let bin = "camoucat.exe";
        #[cfg(not(windows))]
        let bin = "camoucat";
        fs::write(new_dir.join(bin), b"fake-160").expect("bin 160");
        discover_installed_cores(&state).expect("rediscover");

        let now = now_rfc3339();
        let auto_prof = Profile {
            id: "auto-1".to_string(),
            name: "Auto Profile".to_string(),
            engine: EngineType::Camoucat,
            os_target: OsTarget::Windows,
            core_policy: CorePolicy::Auto,
            pinned_core_version: None,
            fingerprint: FingerprintConfig::baseline(EngineType::Camoucat, OsTarget::Windows),
            proxy_id: None,
            group_name: "default".to_string(),
            tags: Vec::new(),
            notes: String::new(),
            user_data_rel_path: "profiles/auto-1".to_string(),
            last_launched_at: None,
            created_at: now.clone(),
            updated_at: now.clone(),
        };
        let pin_prof = Profile {
            id: "pin-1".to_string(),
            name: "Pinned Profile".to_string(),
            core_policy: CorePolicy::Pin,
            pinned_core_version: Some("159.0-beta.48".to_string()),
            user_data_rel_path: "profiles/pin-1".to_string(),
            ..auto_prof.clone()
        };
        state.db.create_profile(&auto_prof).expect("create auto");
        state.db.create_profile(&pin_prof).expect("create pin");

        let upgraded = activate_core(
            &state,
            ActivateCoreReq {
                engine: EngineType::Camoucat,
                version: "160.0-beta.1".to_string(),
                upgrade_auto_profiles: true,
            },
        )
        .expect("activate");
        assert_eq!(upgraded, 1);

        let reloaded_auto = state.db.get_profile_required("auto-1").expect("get auto");
        assert!(reloaded_auto
            .fingerprint
            .user_agent
            .contains("Firefox/160.0"));
        assert_eq!(
            reloaded_auto.fingerprint.webgl_renderer,
            auto_prof.fingerprint.webgl_renderer
        );

        let reloaded_pin = state.db.get_profile_required("pin-1").expect("get pin");
        assert!(reloaded_pin
            .fingerprint
            .user_agent
            .contains("Firefox/159.0"));
    }

    #[tokio::test]
    async fn remove_core_blocks_when_running_and_deletes_when_stopped() {
        let (_tmp, state) = setup_state_with_mock_cache();
        discover_installed_cores(&state).expect("discover");

        let alive_flag = Arc::new(AtomicBool::new(true));
        {
            let mut running = state.running_profiles.write().await;
            running.insert(
                "prof-run".to_string(),
                RunningProfileEntry {
                    profile_id: "prof-run".to_string(),
                    profile_name: "Running Chrome".to_string(),
                    engine: EngineType::Chromium,
                    core_version: "136.0.0.0".to_string(),
                    window_class: "camou-prof-prof-run".to_string(),
                    debug_port: None,
                    ws_endpoint: None,
                    relay_port: None,
                    started_at: now_rfc3339(),
                    handle: Arc::new(FakeAliveHandle(Arc::clone(&alive_flag))),
                },
            );
        }

        let err = remove_core(&state, EngineType::Chromium, "136.0.0.0")
            .await
            .expect_err("must reject in-use core");
        assert!(matches!(err, AppError::Conflict(_)));

        // Mark process stopped -> removal succeeds and deletes managed dir.
        alive_flag.store(false, Ordering::SeqCst);
        remove_core(&state, EngineType::Chromium, "136.0.0.0")
            .await
            .expect("remove stopped core");
        assert!(!state.paths.cores_dir.join("chromium/136.0.0.0").exists());
        assert!(state
            .db
            .get_core_version(EngineType::Chromium, "136.0.0.0")
            .expect("query")
            .is_none());
    }

    #[test]
    fn sibling_old_dir_preserves_full_dotted_version_name() {
        assert_eq!(
            sibling_old_dir(Path::new("cores/chromium/136.0.7103.48")),
            PathBuf::from("cores/chromium/136.0.7103.48.old")
        );
        assert_eq!(
            sibling_old_dir(Path::new("cores/camoucat/159.0-beta.48")),
            PathBuf::from("cores/camoucat/159.0-beta.48.old")
        );
    }

    #[cfg(unix)]
    #[test]
    fn extract_tar_safe_blocks_chained_symlink_traversal() {
        let mut tar_bytes = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut tar_bytes);

            let mut link1 = tar::Header::new_gnu();
            link1.set_entry_type(tar::EntryType::Symlink);
            link1.set_size(0);
            builder
                .append_link(&mut link1, "a/up", "..")
                .expect("append link1");

            let mut link2 = tar::Header::new_gnu();
            link2.set_entry_type(tar::EntryType::Symlink);
            link2.set_size(0);
            builder
                .append_link(&mut link2, "a/up/esc", "..")
                .expect("append link2");

            let payload = b"escaped";
            let mut file_hdr = tar::Header::new_gnu();
            file_hdr.set_size(payload.len() as u64);
            file_hdr.set_mode(0o644);
            file_hdr.set_cksum();
            builder
                .append_data(&mut file_hdr, "esc/outside.txt", &payload[..])
                .expect("append file");
            builder.finish().expect("finish");
        }

        let tmp = TempDir::new().expect("tempdir");
        let dest = tmp.path().join("extract");
        fs::create_dir_all(&dest).expect("mkdir");
        assert!(extract_tar_safe(&tar_bytes[..], &dest).is_err());
        assert!(!tmp.path().join("outside.txt").exists());
    }

    #[tokio::test]
    async fn start_install_core_rejects_concurrent_same_engine_and_recovers_from_http_416() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let (_tmp, state) = setup_state_with_mock_cache();
        let state = Arc::new(state);

        // Seed an active Downloading task for Camoucat -> concurrent start must return 409 Conflict.
        {
            let mut tasks = state.core_tasks.write().await;
            tasks.insert(
                "in-flight-1".to_string(),
                CoreTaskStatus {
                    task_id: "in-flight-1".to_string(),
                    engine: EngineType::Camoucat,
                    version: "159.0".to_string(),
                    state: CoreTaskState::Downloading,
                    downloaded_bytes: 10,
                    total_bytes: Some(100),
                    progress_pct: 10.0,
                    message: "Downloading".to_string(),
                    error: None,
                    started_at: now_rfc3339(),
                    updated_at: now_rfc3339(),
                },
            );
        }
        let conflict = start_install_core(
            Arc::clone(&state),
            InstallCoreReq {
                engine: EngineType::Camoucat,
                version: None,
                activate: true,
            },
        )
        .await;
        assert!(matches!(conflict, Err(AppError::Conflict(_))));

        // Mock HTTP server returning 416 when Range header is present, then 200 on full retry.
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut sock, _) = listener.accept().await.expect("accept");
                let mut buf = [0u8; 2048];
                let n = sock.read(&mut buf).await.expect("read");
                let req = String::from_utf8_lossy(&buf[..n]);
                if req.to_ascii_lowercase().contains("range:") {
                    sock.write_all(
                        b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await
                    .expect("write 416");
                } else {
                    sock.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\n0123456789",
                    )
                    .await
                    .expect("write 200");
                }
            }
        });

        let stale_dl = state.paths.cores_dir.join("stale.download");
        fs::write(&stale_dl, b"oversized-stale-bytes-larger-than-10").expect("write stale");

        let rel = RemoteReleaseInfo {
            engine: EngineType::Chromium,
            version: "136.0".to_string(),
            tag_name: "v136.0".to_string(),
            asset_name: "chromium-win.zip".to_string(),
            download_url: format!("http://127.0.0.1:{port}/chromium-win.zip"),
            size_bytes: 10,
            sha256: None,
            published_at: None,
            prerelease: false,
        };
        download_with_resume(&state, "in-flight-1", &rel, &stale_dl)
            .await
            .expect("416 recovery download");
        assert_eq!(fs::read(&stale_dl).expect("read"), b"0123456789");
        server.await.expect("server ok");
    }

    #[tokio::test]
    async fn download_with_resume_times_out_on_stalled_stream() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let (_tmp, state) = setup_state_with_mock_cache();
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.expect("accept");
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf).await;
            // Send headers + 4 bytes of a promised 100-byte body, then stall without closing.
            let _ = sock
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nPART")
                .await;
            tokio::time::sleep(Duration::from_secs(5)).await;
        });

        let dl = state.paths.cores_dir.join("stalled.download");
        let rel = RemoteReleaseInfo {
            engine: EngineType::Chromium,
            version: "136.0".to_string(),
            tag_name: "v136.0".to_string(),
            asset_name: "chromium-stall.zip".to_string(),
            download_url: format!("http://127.0.0.1:{port}/chromium-stall.zip"),
            size_bytes: 100,
            sha256: None,
            published_at: None,
            prerelease: false,
        };

        let start = Instant::now();
        let res = download_with_resume_timeout(
            &state,
            "stall-task",
            &rel,
            &dl,
            Duration::from_millis(200),
        )
        .await;
        assert!(
            res.is_err(),
            "stalled stream must time out instead of hanging"
        );
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "timeout must trigger promptly"
        );
        server.abort();
    }

    #[test]
    fn failed_extraction_cleans_up_tmp_and_corrupt_download() {
        let (_tmp, state) = setup_state_with_mock_cache();
        let engine_dir = state.paths.cores_dir.join("chromium");
        fs::create_dir_all(&engine_dir).expect("mkdir");

        // 1. Corrupt zip file
        let dl_corrupt = engine_dir.join("137.0.download");
        let tmp_corrupt = engine_dir.join("137.0.tmp");
        let final_corrupt = engine_dir.join("137.0");
        fs::write(&dl_corrupt, b"not-a-valid-zip-payload").expect("write corrupt");

        let err = extract_and_promote_core(
            EngineType::Chromium,
            "137.0",
            "chromium-137.0-linux.zip",
            &dl_corrupt,
            &tmp_corrupt,
            &final_corrupt,
            &state.paths.data_dir,
        );
        assert!(err.is_err());
        assert!(!tmp_corrupt.exists(), ".tmp dir must be removed on failure");
        assert!(
            !dl_corrupt.exists(),
            "corrupt .download file must be removed on failure"
        );

        // 2. Valid zip lacking a browser executable
        let dl_empty = engine_dir.join("138.0.download");
        let tmp_empty = engine_dir.join("138.0.tmp");
        let final_empty = engine_dir.join("138.0");
        {
            let f = File::create(&dl_empty).expect("create zip");
            let mut w = zip::ZipWriter::new(f);
            w.start_file("README.txt", SimpleFileOptions::default())
                .expect("start");
            w.write_all(b"no binary here").expect("write");
            w.finish().expect("finish");
        }
        let err2 = extract_and_promote_core(
            EngineType::Chromium,
            "138.0",
            "chromium-138.0-linux.zip",
            &dl_empty,
            &tmp_empty,
            &final_empty,
            &state.paths.data_dir,
        );
        assert!(err2.is_err());
        assert!(
            !tmp_empty.exists(),
            ".tmp dir must be removed on validation failure"
        );
        assert!(
            !dl_empty.exists(),
            "invalid .download archive must be removed on validation failure"
        );
    }

    #[test]
    fn prune_finished_core_tasks_caps_map_and_preserves_active_tasks() {
        let mut tasks = std::collections::HashMap::new();
        for i in 0..70u32 {
            let id = format!("done-{i:03}");
            let ts = format!("2026-12-28T00:{:02}:{:02}Z", i / 60, i % 60);
            tasks.insert(
                id.clone(),
                CoreTaskStatus {
                    task_id: id,
                    engine: EngineType::Chromium,
                    version: format!("136.0.{i}"),
                    state: CoreTaskState::Completed,
                    downloaded_bytes: 10,
                    total_bytes: Some(10),
                    progress_pct: 100.0,
                    message: "ok".to_string(),
                    error: None,
                    started_at: ts.clone(),
                    updated_at: ts,
                },
            );
        }
        tasks.insert(
            "active-0".to_string(),
            CoreTaskStatus {
                task_id: "active-0".to_string(),
                engine: EngineType::Camoucat,
                version: "159.0".to_string(),
                state: CoreTaskState::Downloading,
                downloaded_bytes: 1,
                total_bytes: Some(10),
                progress_pct: 10.0,
                message: "dl".to_string(),
                error: None,
                started_at: "2026-01-01T00:00:00Z".to_string(),
                updated_at: "2026-01-01T00:00:00Z".to_string(),
            },
        );

        prune_finished_core_tasks(&mut tasks, MAX_RETAINED_CORE_TASKS);
        assert_eq!(tasks.len(), MAX_RETAINED_CORE_TASKS);
        assert!(
            tasks.contains_key("active-0"),
            "active task must never be evicted"
        );
        assert!(
            !tasks.contains_key("done-000"),
            "oldest finished task must be evicted"
        );
        assert!(
            tasks.contains_key("done-069"),
            "newest finished task must remain"
        );
    }

    #[test]
    fn discover_managed_cores_selects_highest_version_deterministically() {
        let tmp = TempDir::new().expect("tempdir");
        let mut paths = AppPaths::from_root(tmp.path().join("app"));
        paths.system_camoucat_cache = None;
        paths.ensure_dirs().expect("ensure dirs");

        #[cfg(windows)]
        let chrom_bin = "chrome.exe";
        #[cfg(not(windows))]
        let chrom_bin = "chrome";

        for ver in ["136.0.2.0", "136.0.10.0", "136.0.9.0"] {
            let dir = paths.cores_dir.join("chromium").join(ver);
            fs::create_dir_all(&dir).expect("mkdir");
            fs::write(dir.join(chrom_bin), b"fake-chrome").expect("write bin");
        }

        let db = Database::open_in_memory().expect("db");
        let state = AppState::from_parts(paths, db, "tok".to_string());
        let found = discover_installed_cores(&state).expect("discover");
        assert_eq!(found, 3);

        let active = state
            .db
            .get_active_core(EngineType::Chromium)
            .expect("get active")
            .expect("active core");
        assert_eq!(active.version, "136.0.10.0");
    }
}
