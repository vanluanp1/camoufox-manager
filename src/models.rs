use std::collections::HashMap;
use std::fmt;
use std::str::FromStr;

use chrono::Utc;
use serde::{Deserialize, Deserializer, Serialize};

use crate::error::AppError;

/// Current UTC timestamp formatted as RFC 3339 string.
pub fn now_rfc3339() -> String {
    Utc::now().to_rfc3339()
}

fn default_true() -> bool {
    true
}

fn default_jitter_min() -> u64 {
    50
}

fn default_jitter_max() -> u64 {
    250
}

fn default_click_jitter() -> i32 {
    3
}

/// Deserializer for tri-state JSON patch fields:
/// - missing field => `None` (do not change)
/// - `null` => `Some(None)` (clear field)
/// - `"value"` => `Some(Some("value"))` (set field)
pub fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

// ============================================================================
// Core Enums
// ============================================================================

/// Supported browser engines in Dual-Engine mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EngineType {
    /// Firefox-based Camoufox / Camoucat engine.
    Camoucat,
    /// Chromium-based `adryfish/fingerprint-chromium` engine.
    Chromium,
}

impl EngineType {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Camoucat => "camoucat",
            Self::Chromium => "chromium",
        }
    }
}

impl fmt::Display for EngineType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for EngineType {
    type Err = AppError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "camoucat" | "camoufox" | "firefox" => Ok(Self::Camoucat),
            "chromium" | "chrome" => Ok(Self::Chromium),
            other => Err(AppError::BadRequest(format!("unknown engine: {other}"))),
        }
    }
}

/// Target operating system spoofed by a profile's fingerprint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OsTarget {
    Windows,
    Macos,
    Linux,
}

impl OsTarget {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Macos => "macos",
            Self::Linux => "linux",
        }
    }

    /// Returns the OS of the host machine compiling/running the binary.
    pub const fn current_host() -> Self {
        #[cfg(target_os = "windows")]
        {
            Self::Windows
        }
        #[cfg(target_os = "macos")]
        {
            Self::Macos
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            Self::Linux
        }
    }
}

impl fmt::Display for OsTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for OsTarget {
    type Err = AppError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "windows" | "win" | "win32" => Ok(Self::Windows),
            "macos" | "mac" | "darwin" => Ok(Self::Macos),
            "linux" => Ok(Self::Linux),
            other => Err(AppError::BadRequest(format!("unknown os_target: {other}"))),
        }
    }
}

/// Core version resolution policy for a profile.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CorePolicy {
    /// Automatically follow the active core version (triggers Smart UA Sync on upgrade).
    #[default]
    Auto,
    /// Pin to a specific installed core version (`pinned_core_version`).
    Pin,
}

impl CorePolicy {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Pin => "pin",
        }
    }
}

impl fmt::Display for CorePolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for CorePolicy {
    type Err = AppError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "pin" => Ok(Self::Pin),
            other => Err(AppError::BadRequest(format!(
                "unknown core_policy: {other}"
            ))),
        }
    }
}

/// Upstream proxy protocol supported by the local proxy relay and checker.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxyProtocol {
    #[default]
    Http,
    Https,
    Socks5,
}

impl ProxyProtocol {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
            Self::Socks5 => "socks5",
        }
    }
}

impl fmt::Display for ProxyProtocol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ProxyProtocol {
    type Err = AppError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "http" => Ok(Self::Http),
            "https" => Ok(Self::Https),
            "socks5" | "socks5h" => Ok(Self::Socks5),
            other => Err(AppError::BadRequest(format!(
                "unknown proxy protocol: {other}"
            ))),
        }
    }
}

/// Health status of a proxy in the pool.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxyStatus {
    #[default]
    Unchecked,
    Live,
    Dead,
}

impl ProxyStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unchecked => "unchecked",
            Self::Live => "live",
            Self::Dead => "dead",
        }
    }
}

impl fmt::Display for ProxyStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ProxyStatus {
    type Err = AppError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "unchecked" => Ok(Self::Unchecked),
            "live" => Ok(Self::Live),
            "dead" => Ok(Self::Dead),
            other => Err(AppError::BadRequest(format!(
                "unknown proxy status: {other}"
            ))),
        }
    }
}

// ============================================================================
// Fingerprints
// ============================================================================

/// Spoofed geolocation coordinates derived from GeoIP or manually configured.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GeoLocation {
    pub latitude: f64,
    pub longitude: f64,
    #[serde(default = "default_geo_accuracy")]
    pub accuracy: f64,
}

fn default_geo_accuracy() -> f64 {
    25.0
}

/// Camoucat-specific configuration maps serialized into `CAMOU_CONFIG_1..N` and `CAMOU_PREFS_1..N`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CamoucatFingerprint {
    /// Properties matching Camoucat's `properties.json` (e.g. `navigator.userAgent`, `webGl:renderer`).
    #[serde(default)]
    pub config: serde_json::Map<String, serde_json::Value>,
    /// Firefox user preference overrides serialized into `CAMOU_PREFS_1..N`.
    #[serde(default)]
    pub prefs: serde_json::Map<String, serde_json::Value>,
}

/// `adryfish/fingerprint-chromium` CLI flag configuration.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ChromiumFingerprint {
    /// Deterministic fingerprint seed passed via `--fingerprint=<seed>`.
    pub seed: i64,
    /// Platform name passed via `--fingerprint-platform` (`windows`, `macos`, `linux`).
    pub platform: String,
    /// OS platform version passed via `--fingerprint-platform-version`.
    #[serde(default)]
    pub platform_version: String,
    /// Browser brand passed via `--fingerprint-brand` (`Chrome`, `Edge`, `Opera`, `Vivaldi`).
    #[serde(default = "default_chromium_brand")]
    pub brand: String,
    /// Brand version passed via `--fingerprint-brand-version`.
    #[serde(default)]
    pub brand_version: String,
    /// Logical CPU count passed via `--fingerprint-hardware-concurrency`.
    #[serde(default = "default_hw_concurrency")]
    pub hardware_concurrency: u32,
    /// IANA timezone passed via `--timezone`.
    #[serde(default)]
    pub timezone: String,
    /// Primary UI language passed via `--lang`.
    #[serde(default)]
    pub lang: String,
    /// Accept-Language header passed via `--accept-lang`.
    #[serde(default)]
    pub accept_lang: String,
    /// Optional additional CLI flags for advanced fingerprint customization.
    #[serde(default)]
    pub extra_args: Vec<String>,
}

fn default_chromium_brand() -> String {
    "Chrome".to_string()
}

fn default_hw_concurrency() -> u32 {
    8
}

/// Unified cross-engine fingerprint representation stored in `profiles.fingerprint_json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FingerprintConfig {
    pub os: OsTarget,
    pub user_agent: String,
    #[serde(default)]
    pub browser_major_version: u32,
    pub platform: String,
    #[serde(default)]
    pub oscpu: Option<String>,
    pub locale: String,
    #[serde(default)]
    pub languages: Vec<String>,
    pub timezone: String,
    pub screen_width: u32,
    pub screen_height: u32,
    pub avail_width: u32,
    pub avail_height: u32,
    #[serde(default = "default_color_depth")]
    pub color_depth: u8,
    #[serde(default = "default_dpr")]
    pub device_pixel_ratio: f64,
    #[serde(default = "default_hw_concurrency")]
    pub hardware_concurrency: u32,
    #[serde(default = "default_device_memory")]
    pub device_memory: u32,
    #[serde(default)]
    pub max_touch_points: u32,
    pub webgl_vendor: String,
    pub webgl_renderer: String,
    #[serde(default)]
    pub fonts: Vec<String>,
    #[serde(default)]
    pub geolocation: Option<GeoLocation>,
    #[serde(default)]
    pub webrtc_ipv4: Option<String>,
    #[serde(default)]
    pub webrtc_ipv6: Option<String>,
    #[serde(default)]
    pub camoucat: Option<CamoucatFingerprint>,
    #[serde(default)]
    pub chromium: Option<ChromiumFingerprint>,
}

fn default_color_depth() -> u8 {
    24
}

fn default_dpr() -> f64 {
    1.0
}

fn default_device_memory() -> u32 {
    8
}

impl FingerprintConfig {
    /// Deterministic baseline fingerprint (used as fallback or in unit tests before full randomization).
    pub fn baseline(engine: EngineType, os: OsTarget) -> Self {
        let (platform, oscpu, ua, major) = match (engine, os) {
            (EngineType::Camoucat, OsTarget::Windows) => (
                "Win32",
                Some("Windows NT 10.0; Win64; x64".to_string()),
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:159.0) Gecko/20100101 Firefox/159.0",
                159,
            ),
            (EngineType::Camoucat, OsTarget::Macos) => (
                "MacIntel",
                Some("Intel Mac OS X 10.15".to_string()),
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:159.0) Gecko/20100101 Firefox/159.0",
                159,
            ),
            (EngineType::Camoucat, OsTarget::Linux) => (
                "Linux x86_64",
                Some("Linux x86_64".to_string()),
                "Mozilla/5.0 (X11; Linux x86_64; rv:159.0) Gecko/20100101 Firefox/159.0",
                159,
            ),
            (EngineType::Chromium, OsTarget::Windows) => (
                "Win32",
                None,
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/150.0.0.0 Safari/537.36",
                150,
            ),
            (EngineType::Chromium, OsTarget::Macos) => (
                "MacIntel",
                None,
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/150.0.0.0 Safari/537.36",
                150,
            ),
            (EngineType::Chromium, OsTarget::Linux) => (
                "Linux x86_64",
                None,
                "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/150.0.0.0 Safari/537.36",
                150,
            ),
        };

        let camoucat = if engine == EngineType::Camoucat {
            Some(CamoucatFingerprint::default())
        } else {
            None
        };

        let chromium = if engine == EngineType::Chromium {
            Some(ChromiumFingerprint {
                seed: 100_001,
                platform: os.as_str().to_string(),
                platform_version: match os {
                    OsTarget::Windows => "15.0.0".to_string(),
                    OsTarget::Macos => "14.5.0".to_string(),
                    OsTarget::Linux => "6.8.0".to_string(),
                },
                brand: "Chrome".to_string(),
                brand_version: format!("{major}.0.0.0"),
                hardware_concurrency: 8,
                timezone: "America/New_York".to_string(),
                lang: "en-US".to_string(),
                accept_lang: "en-US,en".to_string(),
                extra_args: Vec::new(),
            })
        } else {
            None
        };

        Self {
            os,
            user_agent: ua.to_string(),
            browser_major_version: major,
            platform: platform.to_string(),
            oscpu,
            locale: "en-US".to_string(),
            languages: vec!["en-US".to_string(), "en".to_string()],
            timezone: "America/New_York".to_string(),
            screen_width: 1920,
            screen_height: 1080,
            avail_width: 1920,
            avail_height: 1040,
            color_depth: 24,
            device_pixel_ratio: 1.0,
            hardware_concurrency: 8,
            device_memory: 8,
            max_touch_points: 0,
            webgl_vendor: "Google Inc. (NVIDIA)".to_string(),
            webgl_renderer:
                "ANGLE (NVIDIA, NVIDIA GeForce RTX 3060 Direct3D11 vs_5_0 ps_5_0, D3D11)"
                    .to_string(),
            fonts: Vec::new(),
            geolocation: None,
            webrtc_ipv4: None,
            webrtc_ipv6: None,
            camoucat,
            chromium,
        }
    }
}

// ============================================================================
// Profiles
// ============================================================================

/// Persisted browser profile record (all filesystem paths are relative to `data_dir`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub engine: EngineType,
    pub os_target: OsTarget,
    pub core_policy: CorePolicy,
    pub pinned_core_version: Option<String>,
    pub fingerprint: FingerprintConfig,
    pub proxy_id: Option<String>,
    pub group_name: String,
    pub tags: Vec<String>,
    pub notes: String,
    pub user_data_rel_path: String,
    pub last_launched_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Safe proxy summary embedded inside `ProfileView` (never exposes proxy credentials).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxySummary {
    pub id: String,
    pub protocol: ProxyProtocol,
    pub host: String,
    pub port: u16,
    pub has_auth: bool,
    pub status: ProxyStatus,
    pub exit_ip: Option<String>,
    pub country: Option<String>,
    pub timezone: Option<String>,
    pub latency_ms: Option<u64>,
}

/// Enriched profile view combining DB state with live runtime and proxy metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileView {
    #[serde(flatten)]
    pub profile: Profile,
    pub running: bool,
    pub pid: Option<u32>,
    pub debug_enabled: bool,
    pub debug_port: Option<u16>,
    pub relay_port: Option<u16>,
    pub effective_core_version: Option<String>,
    pub proxy_summary: Option<ProxySummary>,
}

/// Request payload for `POST /api/profiles`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateProfileReq {
    pub name: String,
    pub engine: EngineType,
    #[serde(default)]
    pub os_target: Option<OsTarget>,
    #[serde(default)]
    pub core_policy: Option<CorePolicy>,
    #[serde(default)]
    pub pinned_core_version: Option<String>,
    #[serde(default)]
    pub fingerprint: Option<FingerprintConfig>,
    #[serde(default)]
    pub proxy_id: Option<String>,
    #[serde(default)]
    pub group_name: Option<String>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(default)]
    pub notes: Option<String>,
}

/// Request payload for `PUT /api/profiles/:id`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateProfileReq {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub os_target: Option<OsTarget>,
    #[serde(default)]
    pub core_policy: Option<CorePolicy>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub pinned_core_version: Option<Option<String>>,
    #[serde(default)]
    pub fingerprint: Option<FingerprintConfig>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub proxy_id: Option<Option<String>>,
    #[serde(default)]
    pub group_name: Option<String>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(default)]
    pub notes: Option<String>,
}

/// Supported bulk profile operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BulkProfileAction {
    Launch,
    Stop,
    AssignProxy,
    AssignGroup,
    Delete,
}

/// Request payload for `POST /api/profiles/bulk`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BulkProfileReq {
    pub action: BulkProfileAction,
    pub ids: Vec<String>,
    #[serde(default)]
    pub proxy_id: Option<String>,
    #[serde(default)]
    pub group_name: Option<String>,
    #[serde(default)]
    pub enable_debug: bool,
    #[serde(default)]
    pub confirm: bool,
}

/// Request payload for `POST /api/profiles/:id/launch`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LaunchProfileReq {
    /// Opt-in debugging port (OFF by default to preserve anti-detect cleanliness).
    #[serde(default)]
    pub enable_debug: bool,
    #[serde(default)]
    pub start_url: Option<String>,
    #[serde(default)]
    pub extra_args: Vec<String>,
}

/// Response payload returned after successfully launching a profile.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchResult {
    pub profile_id: String,
    pub engine: EngineType,
    pub pid: u32,
    pub core_version: String,
    pub relay_port: Option<u16>,
    pub debug_port: Option<u16>,
    pub ws_endpoint: Option<String>,
    pub window_class: String,
    pub started_at: String,
}

// ============================================================================
// Proxies
// ============================================================================

/// Persisted upstream proxy entry.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Proxy {
    pub id: String,
    pub name: String,
    pub protocol: ProxyProtocol,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
    pub status: ProxyStatus,
    pub exit_ip: Option<String>,
    pub country: Option<String>,
    pub region: Option<String>,
    pub city: Option<String>,
    pub timezone: Option<String>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub latency_ms: Option<u64>,
    pub last_checked_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl Proxy {
    pub fn has_auth(&self) -> bool {
        self.username.as_deref().is_some_and(|u| !u.is_empty())
            || self.password.as_deref().is_some_and(|p| !p.is_empty())
    }

    pub fn to_summary(&self) -> ProxySummary {
        ProxySummary {
            id: self.id.clone(),
            protocol: self.protocol,
            host: self.host.clone(),
            port: self.port,
            has_auth: self.has_auth(),
            status: self.status,
            exit_ip: self.exit_ip.clone(),
            country: self.country.clone(),
            timezone: self.timezone.clone(),
            latency_ms: self.latency_ms,
        }
    }

    /// Converts into an API-safe representation that omits raw proxy passwords.
    pub fn to_public(&self) -> ProxyPublic {
        ProxyPublic {
            id: self.id.clone(),
            name: self.name.clone(),
            protocol: self.protocol,
            host: self.host.clone(),
            port: self.port,
            username: self.username.clone(),
            has_auth: self.has_auth(),
            status: self.status,
            exit_ip: self.exit_ip.clone(),
            country: self.country.clone(),
            region: self.region.clone(),
            city: self.city.clone(),
            timezone: self.timezone.clone(),
            latitude: self.latitude,
            longitude: self.longitude,
            latency_ms: self.latency_ms,
            last_checked_at: self.last_checked_at.clone(),
            created_at: self.created_at.clone(),
            updated_at: self.updated_at.clone(),
        }
    }
}

/// API-safe proxy representation (redacts `password` while exposing `has_auth` and `username`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxyPublic {
    pub id: String,
    pub name: String,
    pub protocol: ProxyProtocol,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub has_auth: bool,
    pub status: ProxyStatus,
    pub exit_ip: Option<String>,
    pub country: Option<String>,
    pub region: Option<String>,
    pub city: Option<String>,
    pub timezone: Option<String>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub latency_ms: Option<u64>,
    pub last_checked_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Request payload for `POST /api/proxies` (supports bulk `raw_lines` or structured fields).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AddProxyReq {
    #[serde(default)]
    pub raw_lines: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub protocol: Option<ProxyProtocol>,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
}

/// Request payload for `POST /api/proxies/check`. Empty `ids` checks all proxies.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CheckProxyReq {
    #[serde(default)]
    pub ids: Vec<String>,
}

// ============================================================================
// Browser Cores & Auto-Update
// ============================================================================

/// Installed browser core version tracked in SQLite.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoreVersion {
    pub id: Option<i64>,
    pub engine: EngineType,
    pub version: String,
    pub channel: String,
    /// Relative path under `data_dir` (or external sentinel such as `external:camoucat-cache/...`).
    pub rel_path: String,
    pub binary_rel_path: String,
    pub sha256: Option<String>,
    pub size_bytes: u64,
    pub is_active: bool,
    pub installed_at: String,
    #[serde(default)]
    pub metadata: serde_json::Value,
}

/// Remote GitHub release metadata discovered by the core manager.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteReleaseInfo {
    pub engine: EngineType,
    pub version: String,
    pub tag_name: String,
    pub asset_name: String,
    pub download_url: String,
    pub size_bytes: u64,
    pub sha256: Option<String>,
    pub published_at: Option<String>,
    pub prerelease: bool,
}

/// Per-engine core inventory and remote update status.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineCoreStatus {
    pub engine: EngineType,
    pub active_version: Option<String>,
    pub installed: Vec<CoreVersion>,
    pub latest_remote: Option<RemoteReleaseInfo>,
    pub update_available: bool,
}

/// Response payload for `GET /api/cores` and `POST /api/cores/check`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoreStatusResponse {
    pub camoucat: EngineCoreStatus,
    pub chromium: EngineCoreStatus,
    pub auto_update_cores: bool,
    pub last_checked_at: Option<String>,
}

/// Request payload for `POST /api/cores/install`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstallCoreReq {
    pub engine: EngineType,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default = "default_true")]
    pub activate: bool,
}

/// Request payload for `POST /api/cores/activate`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivateCoreReq {
    pub engine: EngineType,
    pub version: String,
    #[serde(default = "default_true")]
    pub upgrade_auto_profiles: bool,
}

/// Lifecycle state of an asynchronous core download/install task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CoreTaskState {
    Pending,
    Downloading,
    Verifying,
    Extracting,
    Activating,
    Completed,
    Failed,
}

/// Progress record returned by `GET /api/cores/tasks/:task_id`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoreTaskStatus {
    pub task_id: String,
    pub engine: EngineType,
    pub version: String,
    pub state: CoreTaskState,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub progress_pct: f32,
    pub message: String,
    pub error: Option<String>,
    pub started_at: String,
    pub updated_at: String,
}

// ============================================================================
// Settings
// ============================================================================

/// Global persisted application settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AppSettings {
    pub auto_update_cores: bool,
    pub auto_backup_enabled: bool,
    pub auto_backup_keep: u32,
    pub auto_sync_geoip_on_launch: bool,
    pub default_grid_cols: u32,
    pub default_grid_rows: u32,
    pub default_grid_gap: u32,
    pub default_jitter_min_ms: u64,
    pub default_jitter_max_ms: u64,
    pub default_click_jitter_px: i32,
    pub bind_port: u16,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            auto_update_cores: false,
            auto_backup_enabled: false,
            auto_backup_keep: 5,
            auto_sync_geoip_on_launch: false,
            default_grid_cols: 2,
            default_grid_rows: 2,
            default_grid_gap: 8,
            default_jitter_min_ms: default_jitter_min(),
            default_jitter_max_ms: default_jitter_max(),
            default_click_jitter_px: default_click_jitter(),
            bind_port: 8765,
        }
    }
}

// ============================================================================
// Window Tiler
// ============================================================================

/// Display monitor geometry for multi-monitor window grid tiling.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MonitorInfo {
    pub id: String,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub work_x: i32,
    pub work_y: i32,
    pub work_width: u32,
    pub work_height: u32,
    #[serde(default = "default_dpr")]
    pub scale: f64,
    pub is_primary: bool,
}

/// Response payload for `GET /api/windows/monitors`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorsResponse {
    pub os: String,
    pub desktop_env: String,
    pub tiling_supported: bool,
    pub warning: Option<String>,
    pub monitors: Vec<MonitorInfo>,
}

/// Request payload for `POST /api/windows/arrange`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ArrangeWindowsReq {
    /// Empty means arrange all currently running profiles.
    #[serde(default)]
    pub profile_ids: Vec<String>,
    #[serde(default)]
    pub cols: Option<u32>,
    #[serde(default)]
    pub rows: Option<u32>,
    #[serde(default)]
    pub gap: u32,
    #[serde(default)]
    pub monitor_id: Option<String>,
}

/// Outcome of a window arrangement operation.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ArrangeWindowsResult {
    pub arranged: Vec<String>,
    pub failed: Vec<String>,
    pub warning: Option<String>,
}

// ============================================================================
// Action Synchronizer
// ============================================================================

/// Request payload for `POST /api/sync/start`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncStartReq {
    pub master_id: String,
    pub slave_ids: Vec<String>,
    #[serde(default = "default_jitter_min")]
    pub jitter_min_ms: u64,
    #[serde(default = "default_jitter_max")]
    pub jitter_max_ms: u64,
    #[serde(default = "default_click_jitter")]
    pub click_jitter_px: i32,
}

/// Live status payload returned by `GET /api/sync/status`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SyncStatus {
    pub active: bool,
    pub master_id: Option<String>,
    pub slave_ids: Vec<String>,
    pub connected_slaves: Vec<String>,
    pub jitter_min_ms: u64,
    pub jitter_max_ms: u64,
    pub click_jitter_px: i32,
    pub events_forwarded: u64,
    pub started_at: Option<String>,
    pub last_error: Option<String>,
}

/// Request payload for `POST /api/sync/navigate`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncNavigateReq {
    pub url: String,
}

// ============================================================================
// Backup & Restore + Cookies
// ============================================================================

/// Scope of a backup archive.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackupMode {
    #[default]
    Full,
    Selected,
}

impl BackupMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Selected => "selected",
        }
    }
}

impl fmt::Display for BackupMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for BackupMode {
    type Err = AppError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "full" => Ok(Self::Full),
            "selected" => Ok(Self::Selected),
            other => Err(AppError::BadRequest(format!(
                "unknown backup mode: {other}"
            ))),
        }
    }
}

/// Mode used when restoring from a backup archive.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RestoreMode {
    #[default]
    Full,
    Merge,
}

/// Persisted backup archive metadata returned by `GET /api/backups`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupInfo {
    pub id: String,
    pub filename: String,
    pub mode: BackupMode,
    pub profile_count: usize,
    pub size_bytes: u64,
    pub encrypted: bool,
    pub exclude_cache: bool,
    pub cross_os_cookies: bool,
    pub source_os: String,
    pub sha256: String,
    pub notes: String,
    pub created_at: String,
}

/// Request payload for `POST /api/backups/create`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateBackupReq {
    #[serde(default)]
    pub mode: BackupMode,
    #[serde(default)]
    pub profile_ids: Vec<String>,
    #[serde(default = "default_true")]
    pub exclude_cache: bool,
    #[serde(default)]
    pub cross_os_cookies: bool,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
}

/// Request payload for `POST /api/backups/restore`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreBackupReq {
    pub filename: String,
    #[serde(default)]
    pub mode: RestoreMode,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub confirm: bool,
}

/// Manifest JSON embedded inside every backup archive (`manifest.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupManifest {
    pub schema_version: u32,
    pub app_version: String,
    pub source_os: OsTarget,
    pub mode: BackupMode,
    pub exclude_cache: bool,
    pub cross_os_cookies: bool,
    pub profile_ids: Vec<String>,
    pub db_included: bool,
    pub created_at: String,
}

/// Portable cookie item used by Cookies Import/Export and Cross-OS Backup Bundles.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CookieItem {
    pub name: String,
    pub value: String,
    pub domain: String,
    #[serde(default = "default_cookie_path")]
    pub path: String,
    #[serde(default)]
    pub secure: bool,
    #[serde(default)]
    pub http_only: bool,
    #[serde(default)]
    pub same_site: Option<String>,
    #[serde(default)]
    pub expires: Option<i64>,
}

fn default_cookie_path() -> String {
    "/".to_string()
}

/// Request payload for `POST /api/profiles/:id/cookies`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ImportCookiesReq {
    pub cookies: Vec<CookieItem>,
}

// ============================================================================
// Self-Diagnostics & Structured Logging
// ============================================================================

/// Single redacted log entry retained in memory for diagnostics.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogEntry {
    pub timestamp: String,
    pub level: String,
    pub target: String,
    pub message: String,
}

/// Running profile snapshot exposed in `GET /api/diagnostics`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunningProfileDiag {
    pub profile_id: String,
    pub name: String,
    pub engine: EngineType,
    pub pid: u32,
    pub core_version: String,
    pub debug_port: Option<u16>,
    pub relay_port: Option<u16>,
    pub started_at: String,
}

/// Active local proxy relay snapshot exposed in `GET /api/diagnostics` (credentials redacted).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayDiag {
    pub profile_id: String,
    pub listen_port: u16,
    pub upstream_protocol: ProxyProtocol,
    pub upstream_host: String,
    pub upstream_port: u16,
    pub has_auth: bool,
    pub active_connections: usize,
}

/// Full self-diagnostics payload returned by `GET /api/diagnostics` and MCP `get_diagnostics`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticsResponse {
    pub app_version: String,
    pub os: String,
    pub arch: String,
    pub desktop_env: String,
    pub tiling_supported: bool,
    pub data_dir: String,
    pub geoip_available: bool,
    pub active_cores: HashMap<String, String>,
    pub running_profiles: Vec<RunningProfileDiag>,
    pub active_relays: Vec<RelayDiag>,
    pub sync_status: SyncStatus,
    pub recent_logs: Vec<LogEntry>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_profile_req_distinguishes_absent_null_and_value() {
        let absent: UpdateProfileReq = serde_json::from_str(r#"{"name":"A"}"#).expect("parse");
        assert_eq!(absent.proxy_id, None);

        let cleared: UpdateProfileReq =
            serde_json::from_str(r#"{"proxy_id":null}"#).expect("parse");
        assert_eq!(cleared.proxy_id, Some(None));

        let set: UpdateProfileReq = serde_json::from_str(r#"{"proxy_id":"p-1"}"#).expect("parse");
        assert_eq!(set.proxy_id, Some(Some("p-1".to_string())));
    }

    #[test]
    fn enum_roundtrips() {
        assert_eq!(
            EngineType::from_str("camoucat").expect("parse"),
            EngineType::Camoucat
        );
        assert_eq!(
            EngineType::from_str("chromium").expect("parse"),
            EngineType::Chromium
        );
        assert_eq!(CorePolicy::from_str("pin").expect("parse"), CorePolicy::Pin);
        assert_eq!(
            ProxyProtocol::from_str("socks5").expect("parse"),
            ProxyProtocol::Socks5
        );
        assert_eq!(
            ProxyStatus::from_str("live").expect("parse"),
            ProxyStatus::Live
        );
    }
}
