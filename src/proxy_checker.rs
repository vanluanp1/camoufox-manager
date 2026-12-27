use std::collections::{BTreeMap, HashSet};
use std::net::{IpAddr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::Client;
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;
use tracing::{debug, warn};
use uuid::Uuid;

use crate::db::ProxyCheckUpdate;
use crate::error::{AppError, AppResult};
use crate::models::{now_rfc3339, Proxy, ProxyProtocol, ProxyStatus};

const PROXY_CHECK_TIMEOUT: Duration = Duration::from_secs(10);
const PRIMARY_IP_ENDPOINT: &str = "https://api.ipify.org?format=json";
const FALLBACK_IP_ENDPOINT: &str = "https://ifconfig.me/ip";

/// Parsed proxy entry ready to be persisted into SQLite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedProxy {
    pub protocol: ProxyProtocol,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
}

impl ParsedProxy {
    /// Convert into a full `Proxy` model ready for database insertion.
    pub fn to_proxy(&self, name: Option<String>) -> Proxy {
        let now = now_rfc3339();
        let formatted_host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        let display_name = name
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| format!("{}://{formatted_host}:{}", self.protocol, self.port));

        Proxy {
            id: Uuid::new_v4().to_string(),
            name: display_name,
            protocol: self.protocol,
            host: self.host.clone(),
            port: self.port,
            username: self.username.clone(),
            password: self.password.clone(),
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

    /// Credential-safe URL representation for logs.
    pub fn redacted_url(&self) -> String {
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        if self.username.is_some() || self.password.is_some() {
            format!("{}://***@{host}:{}", self.protocol, self.port)
        } else {
            format!("{}://{host}:{}", self.protocol, self.port)
        }
    }
}

/// Structured GeoIP metadata extracted from a MaxMind `.mmdb` database (GeoIP2 / GeoLite2 / daijro AIO).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GeoLookupResult {
    pub country: Option<String>,
    pub country_name: Option<String>,
    pub region: Option<String>,
    pub city: Option<String>,
    pub timezone: Option<String>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
}

/// Parse a single proxy line in any common format:
/// - `http://user:pass@host:port`, `https://...`, `socks5://user:pass@host:port`, `socks5h://...`
/// - `user:pass@host:port` (defaults to HTTP)
/// - `host:port:user:pass` (defaults to HTTP)
/// - `host:port` or `[ipv6]:port` (defaults to HTTP)
pub fn parse_proxy_line(line: &str) -> AppResult<ParsedProxy> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Err(AppError::BadRequest("empty proxy line".to_string()));
    }

    if trimmed.contains("://") {
        return parse_scheme_proxy(trimmed);
    }

    // Prefer `host:port:user:pass` and `[ipv6]:port[:user:pass]` BEFORE `rsplit_once('@')`
    // when the leading host + numeric port are valid, so passwords containing `@`
    // (e.g. `1.2.3.4:8080:alice:p@ssword` or `[::1]:8081:u:p@ss`) are never misparsed as
    // `user:pass@host:port`.
    if let Some(rest) = trimmed.strip_prefix('[') {
        if let Some((ipv6, tail)) = rest.split_once(']') {
            if let Some(after_colon) = tail.strip_prefix(':') {
                if let Ok(host) = validate_ipv6_host(ipv6) {
                    let parts: Vec<&str> = after_colon.splitn(3, ':').collect();
                    if matches!(parts.len(), 1 | 3) {
                        if let Ok(port) = parse_valid_port(parts[0]) {
                            let (username, password) = if parts.len() == 3 {
                                (non_empty_opt(parts[1]), non_empty_opt(parts[2]))
                            } else {
                                (None, None)
                            };
                            return Ok(ParsedProxy {
                                protocol: ProxyProtocol::Http,
                                host,
                                port,
                                username,
                                password,
                            });
                        }
                    }
                }
            }
        }
    } else {
        let parts: Vec<&str> = trimmed.splitn(4, ':').collect();
        if parts.len() == 4 && !parts[0].contains('@') {
            if let (Ok(host), Ok(port)) = (validate_host(parts[0]), parse_valid_port(parts[1])) {
                return Ok(ParsedProxy {
                    protocol: ProxyProtocol::Http,
                    host,
                    port,
                    username: non_empty_opt(parts[2]),
                    password: non_empty_opt(parts[3]),
                });
            }
        }
    }

    if let Some((creds, host_port)) = trimmed.rsplit_once('@') {
        let (username, password) = split_credentials(creds)?;
        let (host, port) = parse_host_port(host_port)?;
        return Ok(ParsedProxy {
            protocol: ProxyProtocol::Http,
            host,
            port,
            username,
            password,
        });
    }

    // Handle bracketed IPv6 without scheme: `[::1]:8080` or `[::1]:8080:user:pass`
    if let Some(rest) = trimmed.strip_prefix('[') {
        let Some((ipv6, tail)) = rest.split_once(']') else {
            return Err(AppError::BadRequest("malformed IPv6 proxy host".into()));
        };
        let host = validate_ipv6_host(ipv6)?;
        let Some(after_colon) = tail.strip_prefix(':') else {
            return Err(AppError::BadRequest("IPv6 proxy missing :port".into()));
        };
        let parts: Vec<&str> = after_colon.splitn(3, ':').collect();
        let port = parse_valid_port(parts[0])?;
        let (username, password) = match parts.len() {
            1 => (None, None),
            3 => (non_empty_opt(parts[1]), non_empty_opt(parts[2])),
            _ => {
                return Err(AppError::BadRequest(
                    "invalid IPv6 proxy auth format (expected [ipv6]:port:user:pass)".into(),
                ));
            }
        };
        return Ok(ParsedProxy {
            protocol: ProxyProtocol::Http,
            host,
            port,
            username,
            password,
        });
    }

    // Colon-separated formats: `host:port` or `host:port:user:pass`
    let parts: Vec<&str> = trimmed.splitn(4, ':').collect();
    match parts.len() {
        2 => {
            let host = validate_host(parts[0])?;
            let port = parse_valid_port(parts[1])?;
            Ok(ParsedProxy {
                protocol: ProxyProtocol::Http,
                host,
                port,
                username: None,
                password: None,
            })
        }
        4 => {
            let host = validate_host(parts[0])?;
            let port = parse_valid_port(parts[1])?;
            let username = non_empty_opt(parts[2]);
            let password = non_empty_opt(parts[3]);
            Ok(ParsedProxy {
                protocol: ProxyProtocol::Http,
                host,
                port,
                username,
                password,
            })
        }
        _ => Err(AppError::BadRequest(
            "unrecognized proxy format (expected scheme://[user:pass@]host:port, user:pass@host:port, host:port:user:pass, or host:port)"
                .to_string(),
        )),
    }
}

/// Bulk-parse newline-separated proxy entries, ignoring blank lines and `#` comments,
/// and deduplicating identical `(protocol, host, port, username, password)` entries.
/// Returns `(parsed_proxies, error_messages)`.
pub fn parse_proxy_bulk(raw: &str) -> (Vec<ParsedProxy>, Vec<String>) {
    let mut parsed = Vec::new();
    let mut errors = Vec::new();
    let mut seen = HashSet::new();

    for (idx, raw_line) in raw.lines().enumerate() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        match parse_proxy_line(trimmed) {
            Ok(proxy) => {
                let dedup_key = (
                    proxy.protocol,
                    proxy.host.to_ascii_lowercase(),
                    proxy.port,
                    proxy.username.clone(),
                    proxy.password.clone(),
                );
                if seen.insert(dedup_key) {
                    parsed.push(proxy);
                }
            }
            Err(err) => errors.push(format!("line {}: {err}", idx + 1)),
        }
    }

    (parsed, errors)
}

fn authority_has_explicit_port(remainder: &str) -> bool {
    let authority = remainder.split(['/', '?', '#']).next().unwrap_or(remainder);
    let host_port = authority
        .rsplit_once('@')
        .map(|(_, hp)| hp)
        .unwrap_or(authority);
    if let Some(rest) = host_port.strip_prefix('[') {
        rest.split_once(']').is_some_and(|(_, tail)| {
            tail.strip_prefix(':')
                .is_some_and(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
        })
    } else {
        host_port
            .rsplit_once(':')
            .is_some_and(|(_, p)| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
    }
}

fn parse_scheme_proxy(raw: &str) -> AppResult<ParsedProxy> {
    let Some((scheme_raw, remainder)) = raw.split_once("://") else {
        return Err(AppError::BadRequest("missing proxy scheme".into()));
    };
    let protocol = ProxyProtocol::from_str(scheme_raw)?;

    // Detect raw unencoded URL delimiter characters (`#`, `?`, `/`) inside credentials before `@`
    // (e.g. `socks5://bob:p#ss@10.0.0.2:1080`). `url::Url::parse` would truncate at `#`/`?` into
    // fragment/query and misparse the password as a port! Skip straight to the fallback parser.
    let creds_have_raw_delims = remainder
        .rsplit_once('@')
        .is_some_and(|(creds, _)| creds.contains(['#', '?', '/']));

    // First try standard RFC 3986 URL parsing (handles percent-encoded credentials & IPv6 cleanly).
    if !creds_have_raw_delims {
        if let Ok(url) = url::Url::parse(raw) {
            if let Some(host_raw) = url.host_str() {
                let port_opt = url.port().or_else(|| {
                    // `url::Url::port()` returns `None` when the port equals the scheme's default
                    // (e.g. `:80`, `:443`). Only accept the default when `:port` was explicitly written.
                    if matches!(protocol, ProxyProtocol::Http | ProxyProtocol::Https)
                        && authority_has_explicit_port(remainder)
                    {
                        url.port_or_known_default()
                    } else {
                        None
                    }
                });
                if let Some(port) = port_opt {
                    if port == 0 {
                        return Err(AppError::BadRequest("proxy port must be > 0".into()));
                    }
                    let host = if let Some(inner) =
                        host_raw.strip_prefix('[').and_then(|s| s.strip_suffix(']'))
                    {
                        validate_ipv6_host(inner)?
                    } else {
                        validate_host(host_raw)?
                    };
                    let username = non_empty_opt(url.username()).map(percent_decode_simple);
                    let password = url
                        .password()
                        .and_then(non_empty_opt)
                        .map(percent_decode_simple);
                    return Ok(ParsedProxy {
                        protocol,
                        host,
                        port,
                        username,
                        password,
                    });
                }
                return Err(AppError::BadRequest("proxy missing :port".into()));
            }
        }
    }

    // Fallback parser for raw unencoded special characters (e.g. `@`, `#`, `?`, `/`) in passwords.
    // Split on the LAST `@` FIRST so `#`/`?`/`/` inside the password are preserved intact, then
    // strip any trailing path/query/fragment only from `host_port`.
    let (username, password, raw_host_port) = if let Some((creds, hp)) = remainder.rsplit_once('@')
    {
        let (u, p) = split_credentials(creds)?;
        (u, p, hp)
    } else {
        (None, None, remainder)
    };
    let host_port = raw_host_port
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(raw_host_port);
    let (host, port) = parse_host_port(host_port)?;

    Ok(ParsedProxy {
        protocol,
        host,
        port,
        username,
        password,
    })
}

fn split_credentials(creds: &str) -> AppResult<(Option<String>, Option<String>)> {
    if creds.is_empty() {
        return Err(AppError::BadRequest(
            "empty proxy credentials before @".into(),
        ));
    }
    if let Some((user, pass)) = creds.split_once(':') {
        Ok((non_empty_opt(user), non_empty_opt(pass)))
    } else {
        Ok((non_empty_opt(creds), None))
    }
}

fn parse_host_port(raw: &str) -> AppResult<(String, u16)> {
    let trimmed = raw.trim().trim_end_matches('/');
    if let Some(rest) = trimmed.strip_prefix('[') {
        let Some((ipv6, tail)) = rest.split_once(']') else {
            return Err(AppError::BadRequest("malformed bracketed IPv6 host".into()));
        };
        let host = validate_ipv6_host(ipv6)?;
        let Some(port_str) = tail.strip_prefix(':') else {
            return Err(AppError::BadRequest("missing :port after IPv6 host".into()));
        };
        let port = parse_valid_port(port_str)?;
        return Ok((host, port));
    }

    let Some((host_raw, port_raw)) = trimmed.rsplit_once(':') else {
        return Err(AppError::BadRequest("proxy missing :port".into()));
    };
    let host = validate_host(host_raw)?;
    let port = parse_valid_port(port_raw)?;
    Ok((host, port))
}

fn validate_ipv6_host(raw: &str) -> AppResult<String> {
    if raw.is_empty() || raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(AppError::BadRequest("invalid IPv6 proxy host".into()));
    }
    let addr = raw
        .parse::<Ipv6Addr>()
        .map_err(|_| AppError::BadRequest("invalid IPv6 proxy host".into()))?;
    Ok(addr.to_string())
}

fn validate_host(raw: &str) -> AppResult<String> {
    let host = raw.trim();
    if host.is_empty()
        || host
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '[' || c == ']')
    {
        return Err(AppError::BadRequest("invalid proxy host".into()));
    }
    Ok(host.to_string())
}

fn parse_valid_port(raw: &str) -> AppResult<u16> {
    let port = raw
        .trim()
        .parse::<u16>()
        .map_err(|_| AppError::BadRequest("invalid proxy port".into()))?;
    if port == 0 {
        return Err(AppError::BadRequest(
            "proxy port must be in 1..=65535".into(),
        ));
    }
    Ok(port)
}

fn non_empty_opt(s: &str) -> Option<String> {
    if s.is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}

fn percent_decode_simple(input: String) -> String {
    if !input.contains('%') {
        return input;
    }
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or(input)
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

// ============================================================================
// GeoIP Lookup (MaxMind .mmdb — GeoIP2 / GeoLite2 / daijro AIO)
// ============================================================================

/// Flexible serde model matching standard MaxMind GeoIP2-City, GeoLite2-City,
/// GeoLite2-Country, and `geoip aio by daijro-combined.mmdb` records.
#[derive(Debug, Default, Deserialize)]
struct FlexibleGeoRecord {
    #[serde(default)]
    country: Option<FlexibleCountry>,
    #[serde(default)]
    registered_country: Option<FlexibleCountry>,
    #[serde(default)]
    subdivisions: Vec<FlexibleSubdivision>,
    #[serde(default)]
    city: Option<FlexibleCity>,
    #[serde(default)]
    location: Option<FlexibleLocation>,
}

#[derive(Debug, Default, Deserialize)]
struct FlexibleCountry {
    #[serde(default)]
    iso_code: Option<String>,
    #[serde(default)]
    names: BTreeMap<String, String>,
}

#[derive(Debug, Default, Deserialize)]
struct FlexibleSubdivision {
    #[serde(default)]
    iso_code: Option<String>,
    #[serde(default)]
    names: BTreeMap<String, String>,
}

#[derive(Debug, Default, Deserialize)]
struct FlexibleCity {
    #[serde(default)]
    names: BTreeMap<String, String>,
}

#[derive(Debug, Default, Deserialize)]
struct FlexibleLocation {
    #[serde(default)]
    latitude: Option<f64>,
    #[serde(default)]
    longitude: Option<f64>,
    #[serde(default)]
    time_zone: Option<String>,
}

fn pick_localized_name(names: &BTreeMap<String, String>) -> Option<String> {
    names
        .get("en")
        .or_else(|| names.values().next())
        .cloned()
        .filter(|s| !s.is_empty())
}

/// Look up GeoIP metadata for `ip` using a MaxMind `.mmdb` file on disk.
/// Returns `None` safely if the IP is invalid/private, the file does not exist, or the record is missing.
pub fn lookup_geoip(ip: &str, geoip_path: &Path) -> Option<GeoLookupResult> {
    if !geoip_path.is_file() {
        return None;
    }
    let ip_addr = IpAddr::from_str(ip.trim()).ok()?;
    let reader = match maxminddb::Reader::open_readfile(geoip_path) {
        Ok(r) => r,
        Err(err) => {
            warn!(path = %geoip_path.display(), error = %err, "failed to open GeoIP mmdb");
            return None;
        }
    };
    lookup_geoip_with_reader(ip_addr, &reader)
}

/// Look up GeoIP metadata using a pre-loaded `maxminddb::Reader`.
pub fn lookup_geoip_with_reader(
    ip: IpAddr,
    reader: &maxminddb::Reader<Vec<u8>>,
) -> Option<GeoLookupResult> {
    let record: FlexibleGeoRecord = match reader.lookup(ip) {
        Ok(r) => r,
        Err(maxminddb::MaxMindDBError::AddressNotFoundError(_)) => return None,
        Err(err) => {
            debug!(ip = %ip, error = %err, "GeoIP lookup failed");
            return None;
        }
    };

    let primary_country = record
        .country
        .as_ref()
        .or(record.registered_country.as_ref());
    let country = primary_country
        .and_then(|c| c.iso_code.clone())
        .filter(|s| !s.is_empty());
    let country_name = primary_country.and_then(|c| pick_localized_name(&c.names));

    let region = record
        .subdivisions
        .first()
        .and_then(|sub| pick_localized_name(&sub.names).or_else(|| sub.iso_code.clone()));
    let city = record
        .city
        .as_ref()
        .and_then(|c| pick_localized_name(&c.names));
    let timezone = record
        .location
        .as_ref()
        .and_then(|l| l.time_zone.clone())
        .filter(|s| !s.is_empty());
    let latitude = record.location.as_ref().and_then(|l| l.latitude);
    let longitude = record.location.as_ref().and_then(|l| l.longitude);

    if country.is_none()
        && country_name.is_none()
        && region.is_none()
        && city.is_none()
        && timezone.is_none()
        && latitude.is_none()
        && longitude.is_none()
    {
        return None;
    }

    Some(GeoLookupResult {
        country,
        country_name,
        region,
        city,
        timezone,
        latitude,
        longitude,
    })
}

// ============================================================================
// Live Proxy Checking (Single & Bounded Concurrent Batch)
// ============================================================================

#[derive(Deserialize)]
struct IpifyJson {
    ip: String,
}

/// Check a single proxy's connectivity, exit IP, latency, and optional GeoIP metadata.
pub async fn check_proxy(proxy: &Proxy, geoip_path: Option<&Path>) -> ProxyCheckUpdate {
    let geo_reader = match geoip_path {
        Some(path) if path.is_file() => {
            let owned = path.to_path_buf();
            tokio::task::spawn_blocking(move || maxminddb::Reader::open_readfile(&owned).ok())
                .await
                .ok()
                .flatten()
                .map(Arc::new)
        }
        _ => None,
    };

    check_proxy_with_reader(
        proxy,
        &[PRIMARY_IP_ENDPOINT, FALLBACK_IP_ENDPOINT],
        geo_reader.as_deref(),
    )
    .await
}

/// Check a batch of proxies concurrently with a bounded Tokio `Semaphore` (reusing one shared `.mmdb` reader).
pub async fn check_proxies_concurrent(
    proxies: Vec<Proxy>,
    geoip_path: Option<PathBuf>,
    concurrency: usize,
) -> Vec<(String, ProxyCheckUpdate)> {
    if proxies.is_empty() {
        return Vec::new();
    }

    let geo_reader: Option<Arc<maxminddb::Reader<Vec<u8>>>> = match geoip_path {
        Some(path) if path.is_file() => {
            tokio::task::spawn_blocking(move || maxminddb::Reader::open_readfile(&path).ok())
                .await
                .ok()
                .flatten()
                .map(Arc::new)
        }
        _ => None,
    };

    let semaphore = Arc::new(Semaphore::new(concurrency.max(1)));
    let mut handles = Vec::with_capacity(proxies.len());

    for proxy in proxies {
        let sem = Arc::clone(&semaphore);
        let reader = geo_reader.clone();
        handles.push(tokio::spawn(async move {
            let proxy_id = proxy.id.clone();
            let Ok(_permit) = sem.acquire_owned().await else {
                return (proxy_id, dead_proxy_update(now_rfc3339()));
            };
            let result = check_proxy_with_reader(
                &proxy,
                &[PRIMARY_IP_ENDPOINT, FALLBACK_IP_ENDPOINT],
                reader.as_deref(),
            )
            .await;
            (proxy_id, result)
        }));
    }

    let mut results = Vec::with_capacity(handles.len());
    for handle in handles {
        if let Ok(item) = handle.await {
            results.push(item);
        }
    }
    results
}

fn build_reqwest_client_for_proxy(proxy: &Proxy) -> AppResult<Client> {
    let scheme = match proxy.protocol {
        ProxyProtocol::Http => "http",
        ProxyProtocol::Https => "https",
        // Use socks5h so reqwest resolves target domains remotely through the SOCKS5 proxy.
        ProxyProtocol::Socks5 => "socks5h",
    };

    let host = if proxy.host.contains(':') && !proxy.host.starts_with('[') {
        format!("[{}]", proxy.host)
    } else {
        proxy.host.clone()
    };

    let base_url = format!("{scheme}://{host}:{}", proxy.port);
    let mut reqwest_proxy = reqwest::Proxy::all(&base_url)?;
    if proxy.has_auth() {
        let user = proxy.username.as_deref().unwrap_or("");
        let pass = proxy.password.as_deref().unwrap_or("");
        reqwest_proxy = reqwest_proxy.basic_auth(user, pass);
    }

    let client = Client::builder()
        .proxy(reqwest_proxy)
        .timeout(PROXY_CHECK_TIMEOUT)
        .connect_timeout(PROXY_CHECK_TIMEOUT)
        .build()?;
    Ok(client)
}

async fn check_proxy_with_reader(
    proxy: &Proxy,
    endpoints: &[&str],
    geo_reader: Option<&maxminddb::Reader<Vec<u8>>>,
) -> ProxyCheckUpdate {
    let checked_at = now_rfc3339();
    let client = match build_reqwest_client_for_proxy(proxy) {
        Ok(c) => c,
        Err(err) => {
            warn!(
                proxy_id = %proxy.id,
                host = %proxy.host,
                port = proxy.port,
                error = %err,
                "failed to configure HTTP client for proxy check"
            );
            return dead_proxy_update(checked_at);
        }
    };

    let started = Instant::now();
    let mut exit_ip: Option<IpAddr> = None;

    for endpoint in endpoints {
        match fetch_exit_ip(&client, endpoint).await {
            Some(ip) => {
                exit_ip = Some(ip);
                break;
            }
            None => {
                debug!(
                    proxy_id = %proxy.id,
                    host = %proxy.host,
                    port = proxy.port,
                    endpoint = %endpoint,
                    "proxy check endpoint failed, trying fallback if available"
                );
            }
        }
    }

    let Some(ip) = exit_ip else {
        return dead_proxy_update(checked_at);
    };

    let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let geo = geo_reader.and_then(|r| lookup_geoip_with_reader(ip, r));

    ProxyCheckUpdate {
        status: ProxyStatus::Live,
        exit_ip: Some(ip.to_string()),
        country: geo.as_ref().and_then(|g| g.country.clone()),
        region: geo.as_ref().and_then(|g| g.region.clone()),
        city: geo.as_ref().and_then(|g| g.city.clone()),
        timezone: geo.as_ref().and_then(|g| g.timezone.clone()),
        latitude: geo.as_ref().and_then(|g| g.latitude),
        longitude: geo.as_ref().and_then(|g| g.longitude),
        latency_ms: Some(latency_ms),
        checked_at,
    }
}

async fn fetch_exit_ip(client: &Client, endpoint: &str) -> Option<IpAddr> {
    let resp = client.get(endpoint).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body = resp.text().await.ok()?;
    parse_ip_response(&body)
}

fn parse_ip_response(body: &str) -> Option<IpAddr> {
    let trimmed = body.trim();
    if trimmed.starts_with('{') {
        let parsed: IpifyJson = serde_json::from_str(trimmed).ok()?;
        IpAddr::from_str(parsed.ip.trim()).ok()
    } else {
        IpAddr::from_str(trimmed).ok()
    }
}

fn dead_proxy_update(checked_at: String) -> ProxyCheckUpdate {
    ProxyCheckUpdate {
        status: ProxyStatus::Dead,
        exit_ip: None,
        country: None,
        region: None,
        city: None,
        timezone: None,
        latitude: None,
        longitude: None,
        latency_ms: None,
        checked_at,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn parses_all_supported_proxy_formats() {
        let p1 = parse_proxy_line("http://alice:secret@1.2.3.4:8080").expect("http auth");
        assert_eq!(p1.protocol, ProxyProtocol::Http);
        assert_eq!(p1.host, "1.2.3.4");
        assert_eq!(p1.port, 8080);
        assert_eq!(p1.username.as_deref(), Some("alice"));
        assert_eq!(p1.password.as_deref(), Some("secret"));

        let p2 = parse_proxy_line("https://proxy.example.com:443").expect("https default port");
        assert_eq!(p2.protocol, ProxyProtocol::Https);
        assert_eq!(p2.host, "proxy.example.com");
        assert_eq!(p2.port, 443);
        assert!(p2.username.is_none());

        let p3 = parse_proxy_line("socks5://bob:p@ss@10.0.0.2:1080").expect("socks5 raw @");
        assert_eq!(p3.protocol, ProxyProtocol::Socks5);
        assert_eq!(p3.host, "10.0.0.2");
        assert_eq!(p3.port, 1080);
        assert_eq!(p3.username.as_deref(), Some("bob"));
        assert_eq!(p3.password.as_deref(), Some("p@ss"));

        let p4 = parse_proxy_line("192.168.1.5:3128:u1:p1").expect("host:port:user:pass");
        assert_eq!(p4.protocol, ProxyProtocol::Http);
        assert_eq!(p4.host, "192.168.1.5");
        assert_eq!(p4.port, 3128);
        assert_eq!(p4.username.as_deref(), Some("u1"));
        assert_eq!(p4.password.as_deref(), Some("p1"));

        let p5 = parse_proxy_line("192.168.1.6:8000").expect("host:port");
        assert_eq!(p5.protocol, ProxyProtocol::Http);
        assert_eq!(p5.host, "192.168.1.6");
        assert_eq!(p5.port, 8000);
        assert!(p5.username.is_none());

        let p6 = parse_proxy_line("u2:p2@203.0.113.10:9090").expect("user:pass@host:port");
        assert_eq!(p6.protocol, ProxyProtocol::Http);
        assert_eq!(p6.host, "203.0.113.10");
        assert_eq!(p6.port, 9090);
        assert_eq!(p6.username.as_deref(), Some("u2"));
        assert_eq!(p6.password.as_deref(), Some("p2"));

        let p7 = parse_proxy_line("socks5h://[::1]:1080").expect("ipv6 socks5h");
        assert_eq!(p7.protocol, ProxyProtocol::Socks5);
        assert_eq!(p7.host, "::1");
        assert_eq!(p7.port, 1080);
        assert_eq!(p7.to_proxy(None).name, "socks5://[::1]:1080");

        let p8 = parse_proxy_line("http://proxy.example.com:80").expect("explicit :80");
        assert_eq!(p8.protocol, ProxyProtocol::Http);
        assert_eq!(p8.port, 80);

        let p9 = parse_proxy_line("[2001:db8::1]:8080:u:p").expect("bracketed ipv6 auth");
        assert_eq!(p9.host, "2001:db8::1");
        assert_eq!(p9.port, 8080);
        assert_eq!(p9.username.as_deref(), Some("u"));
        assert_eq!(p9.password.as_deref(), Some("p"));
        assert_eq!(p9.to_proxy(None).name, "http://[2001:db8::1]:8080");

        let p9b = parse_proxy_line("[::1]:8081:u:p@ss").expect("bracketed ipv6 @ in pass");
        assert_eq!(p9b.protocol, ProxyProtocol::Http);
        assert_eq!(p9b.host, "::1");
        assert_eq!(p9b.port, 8081);
        assert_eq!(p9b.username.as_deref(), Some("u"));
        assert_eq!(p9b.password.as_deref(), Some("p@ss"));

        let p9c = parse_proxy_line("[2001:db8::1]:8082:u:p@ss:123")
            .expect("bracketed ipv6 @ and : in pass");
        assert_eq!(p9c.host, "2001:db8::1");
        assert_eq!(p9c.port, 8082);
        assert_eq!(p9c.username.as_deref(), Some("u"));
        assert_eq!(p9c.password.as_deref(), Some("p@ss:123"));

        let p9d = parse_proxy_line("u2:p2@[::1]:8080").expect("user:pass@[ipv6]:port");
        assert_eq!(p9d.host, "::1");
        assert_eq!(p9d.port, 8080);
        assert_eq!(p9d.username.as_deref(), Some("u2"));
        assert_eq!(p9d.password.as_deref(), Some("p2"));

        // Passwords containing `@`, `#`, `?`, `:` across colon-separated and scheme formats
        let p10 = parse_proxy_line("1.2.3.4:8080:alice:p@ssword").expect("colon format @ in pass");
        assert_eq!(p10.protocol, ProxyProtocol::Http);
        assert_eq!(p10.host, "1.2.3.4");
        assert_eq!(p10.port, 8080);
        assert_eq!(p10.username.as_deref(), Some("alice"));
        assert_eq!(p10.password.as_deref(), Some("p@ssword"));

        let p11 =
            parse_proxy_line("1.2.3.5:8080:bob:p@ss:1234").expect("colon format @ and : in pass");
        assert_eq!(p11.host, "1.2.3.5");
        assert_eq!(p11.port, 8080);
        assert_eq!(p11.username.as_deref(), Some("bob"));
        assert_eq!(p11.password.as_deref(), Some("p@ss:1234"));

        let p12 = parse_proxy_line("socks5://bob:p#ss@10.0.0.2:1080").expect("socks5 raw #");
        assert_eq!(p12.protocol, ProxyProtocol::Socks5);
        assert_eq!(p12.host, "10.0.0.2");
        assert_eq!(p12.port, 1080);
        assert_eq!(p12.username.as_deref(), Some("bob"));
        assert_eq!(p12.password.as_deref(), Some("p#ss"));

        let p13 = parse_proxy_line("http://bob:1234#pass@10.0.0.2:8080").expect("http numeric+#");
        assert_eq!(p13.protocol, ProxyProtocol::Http);
        assert_eq!(p13.host, "10.0.0.2");
        assert_eq!(p13.port, 8080);
        assert_eq!(p13.username.as_deref(), Some("bob"));
        assert_eq!(p13.password.as_deref(), Some("1234#pass"));

        let p14 = parse_proxy_line("http://bob:p?ss/1@10.0.0.3:8080/").expect("http raw ? and /");
        assert_eq!(p14.host, "10.0.0.3");
        assert_eq!(p14.port, 8080);
        assert_eq!(p14.username.as_deref(), Some("bob"));
        assert_eq!(p14.password.as_deref(), Some("p?ss/1"));

        assert!(parse_proxy_line("").is_err());
        assert!(parse_proxy_line("host-without-port").is_err());
        assert!(parse_proxy_line("http://no-port-http-host").is_err());
        assert!(parse_proxy_line("https://no-port-https-host").is_err());
        assert!(parse_proxy_line("http://user:pass@no-port-http-host").is_err());
        assert!(parse_proxy_line("http://[::1]").is_err());
        assert!(parse_proxy_line("socks5://no-port-socks5-host").is_err());
        assert!(parse_proxy_line("[bad host with spaces]:8080").is_err());
        assert!(parse_proxy_line("[]:8080").is_err());
        assert!(parse_proxy_line("http://[bad host]:8080").is_err());
        assert!(parse_proxy_line("host:0").is_err());
        assert!(parse_proxy_line("host:99999").is_err());
        assert!(parse_proxy_line("ftp://1.2.3.4:21").is_err());
    }

    #[test]
    fn bulk_parse_skips_comments_deduplicates_and_reports_invalid_lines() {
        let raw = "\n# comment line\n1.2.3.4:8080\nhttp://1.2.3.4:8080\nbad-line\nsocks5://u:p@5.6.7.8:1080\nsocks5://u:p@5.6.7.8:1080\n";
        let (ok, errs) = parse_proxy_bulk(raw);
        assert_eq!(ok.len(), 2);
        assert_eq!(ok[0].host, "1.2.3.4");
        assert_eq!(ok[1].protocol, ProxyProtocol::Socks5);
        assert_eq!(errs.len(), 1);
        assert!(errs[0].contains("line 5"));
    }

    #[test]
    fn ip_response_parser_handles_json_and_plain_text() {
        assert_eq!(
            parse_ip_response(r#"{"ip":"203.0.113.42"}"#),
            Some(IpAddr::from_str("203.0.113.42").expect("ip"))
        );
        assert_eq!(
            parse_ip_response("  2001:4860:4860::8888 \n"),
            Some(IpAddr::from_str("2001:4860:4860::8888").expect("ipv6"))
        );
        assert_eq!(parse_ip_response("<html>error</html>"), None);
    }

    #[test]
    fn geoip_lookup_handles_missing_file_and_local_mmdb_if_present() {
        assert_eq!(
            lookup_geoip("8.8.8.8", Path::new("/nonexistent/path/geoip.mmdb")),
            None
        );

        let local_mmdb = Path::new(
            "/home/goodwin/.cache/camoucore/geoip/mmdb/geoip aio by daijro-combined.mmdb",
        );
        if local_mmdb.is_file() {
            let res = lookup_geoip("8.8.8.8", local_mmdb).expect("8.8.8.8 in local mmdb");
            assert_eq!(res.country.as_deref(), Some("US"));
            assert!(res.timezone.is_some());
            assert!(res.latitude.is_some());
            assert!(res.longitude.is_some());

            // Private loopback IP should safely return None.
            assert_eq!(lookup_geoip("127.0.0.1", local_mmdb), None);
        }
    }

    #[tokio::test]
    async fn offline_proxy_check_against_local_mock_http_proxy() {
        // Spin up a local mock HTTP proxy serving a fake ipify JSON response.
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.expect("accept");
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf).await;
            let body = r#"{"ip":"8.8.8.8"}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            sock.write_all(resp.as_bytes()).await.expect("write");
        });

        let parsed = parse_proxy_line(&format!("http://127.0.0.1:{port}")).expect("parse");
        let proxy = parsed.to_proxy(Some("Mock Local".to_string()));
        let update = check_proxy_with_reader(&proxy, &["http://mock-ipify.invalid/"], None).await;

        assert_eq!(update.status, ProxyStatus::Live);
        assert_eq!(update.exit_ip.as_deref(), Some("8.8.8.8"));
        assert!(update.latency_ms.is_some());
        server.await.expect("server ok");
    }

    #[tokio::test]
    async fn concurrent_proxy_check_handles_dead_proxy_and_empty_input() {
        let empty = check_proxies_concurrent(Vec::new(), None, 4).await;
        assert!(empty.is_empty());

        // Bind and immediately drop a local listener so the port refuses connections immediately.
        let closed_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let closed_port = closed_listener.local_addr().expect("addr").port();
        drop(closed_listener);

        let dead_proxy = parse_proxy_line(&format!("http://127.0.0.1:{closed_port}"))
            .expect("parse")
            .to_proxy(Some("Closed Local".to_string()));
        let dead_id = dead_proxy.id.clone();

        let results = check_proxies_concurrent(vec![dead_proxy], None, 2).await;
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].0, dead_id);
        assert_eq!(results[0].1.status, ProxyStatus::Dead);
        assert!(results[0].1.exit_ip.is_none());
    }
}
