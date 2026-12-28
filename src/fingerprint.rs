use std::net::IpAddr;
use std::sync::OnceLock;

use rand::Rng;
use regex::Regex;
use serde_json::{Map, Value};

use crate::error::{AppError, AppResult};
use crate::models::{
    CamoucatFingerprint, ChromiumFingerprint, EngineType, FingerprintConfig, GeoLocation, OsTarget,
};

/// Safe chunk size per `CAMOU_CONFIG_*` / `CAMOU_PREFS_*` environment variable (Windows 32 KB env safe).
pub const DEFAULT_CAMOU_CHUNK_BYTES: usize = 2048;

/// Default Firefox/Camoucat major version when no core version is provided.
pub const DEFAULT_CAMOUCAT_MAJOR: u32 = 159;

/// Default Chromium major version when no core version is provided.
pub const DEFAULT_CHROMIUM_MAJOR: u32 = 150;

#[derive(Clone, Copy)]
struct ScreenPreset {
    width: u32,
    height: u32,
    avail_top: u32,
    avail_bottom_margin: u32,
    dpr: f64,
}

#[derive(Clone, Copy)]
struct LocalePreset {
    locale: &'static str,
    languages: &'static [&'static str],
    timezone: &'static str,
}

const WINDOWS_SCREENS: &[ScreenPreset] = &[
    ScreenPreset {
        width: 1920,
        height: 1080,
        avail_top: 0,
        avail_bottom_margin: 40,
        dpr: 1.0,
    },
    ScreenPreset {
        width: 2560,
        height: 1440,
        avail_top: 0,
        avail_bottom_margin: 40,
        dpr: 1.0,
    },
    ScreenPreset {
        width: 1536,
        height: 864,
        avail_top: 0,
        avail_bottom_margin: 40,
        dpr: 1.25,
    },
    ScreenPreset {
        width: 1366,
        height: 768,
        avail_top: 0,
        avail_bottom_margin: 40,
        dpr: 1.0,
    },
];

const MACOS_SCREENS: &[ScreenPreset] = &[
    ScreenPreset {
        width: 1440,
        height: 900,
        avail_top: 25,
        avail_bottom_margin: 25,
        dpr: 2.0,
    },
    ScreenPreset {
        width: 1920,
        height: 1080,
        avail_top: 25,
        avail_bottom_margin: 25,
        dpr: 2.0,
    },
    ScreenPreset {
        width: 2560,
        height: 1440,
        avail_top: 25,
        avail_bottom_margin: 25,
        dpr: 2.0,
    },
    ScreenPreset {
        width: 1536,
        height: 864,
        avail_top: 25,
        avail_bottom_margin: 25,
        dpr: 2.0,
    },
];

const LINUX_SCREENS: &[ScreenPreset] = &[
    ScreenPreset {
        width: 1920,
        height: 1080,
        avail_top: 0,
        avail_bottom_margin: 36,
        dpr: 1.0,
    },
    ScreenPreset {
        width: 2560,
        height: 1440,
        avail_top: 0,
        avail_bottom_margin: 36,
        dpr: 1.0,
    },
    ScreenPreset {
        width: 1440,
        height: 900,
        avail_top: 0,
        avail_bottom_margin: 36,
        dpr: 1.0,
    },
    ScreenPreset {
        width: 1366,
        height: 768,
        avail_top: 0,
        avail_bottom_margin: 36,
        dpr: 1.0,
    },
];

const HW_CONCURRENCY_POOL: &[u32] = &[4, 8, 12, 16];
const MACOS_HW_CONCURRENCY_POOL: &[u32] = &[8, 10, 12, 16];
const DEVICE_MEMORY_POOL: &[u32] = &[8, 16];

const WINDOWS_WEBGL_POOL: &[(&str, &str)] = &[
    (
        "Google Inc. (NVIDIA)",
        "ANGLE (NVIDIA, NVIDIA GeForce RTX 3060 Direct3D11 vs_5_0 ps_5_0, D3D11)",
    ),
    (
        "Google Inc. (NVIDIA)",
        "ANGLE (NVIDIA, NVIDIA GeForce RTX 4060 Direct3D11 vs_5_0 ps_5_0, D3D11)",
    ),
    (
        "Google Inc. (NVIDIA)",
        "ANGLE (NVIDIA, NVIDIA GeForce GTX 1660 SUPER Direct3D11 vs_5_0 ps_5_0, D3D11)",
    ),
    (
        "Google Inc. (AMD)",
        "ANGLE (AMD, AMD Radeon RX 6700 XT Direct3D11 vs_5_0 ps_5_0, D3D11)",
    ),
    (
        "Google Inc. (Intel)",
        "ANGLE (Intel, Intel(R) UHD Graphics 770 Direct3D11 vs_5_0 ps_5_0, D3D11)",
    ),
    (
        "Google Inc. (Intel)",
        "ANGLE (Intel, Intel(R) Iris(R) Xe Graphics Direct3D11 vs_5_0 ps_5_0, D3D11)",
    ),
];

const MACOS_CAMOUCAT_WEBGL_POOL: &[(&str, &str)] = &[
    ("Apple", "Apple M1"),
    ("Apple", "Apple M2"),
    ("Apple", "Apple M3"),
    ("Apple", "Apple M1 Pro"),
    (
        "Intel Inc.",
        "Intel(R) Iris(TM) Plus Graphics OpenGL Engine",
    ),
];

const MACOS_CHROMIUM_WEBGL_POOL: &[(&str, &str)] = &[
    (
        "Google Inc. (Apple)",
        "ANGLE (Apple, ANGLE Metal Renderer: Apple M1, Unspecified Version)",
    ),
    (
        "Google Inc. (Apple)",
        "ANGLE (Apple, ANGLE Metal Renderer: Apple M2, Unspecified Version)",
    ),
    (
        "Google Inc. (Apple)",
        "ANGLE (Apple, ANGLE Metal Renderer: Apple M3, Unspecified Version)",
    ),
    (
        "Google Inc. (Intel)",
        "ANGLE (Intel Inc., Intel(R) Iris(TM) Plus Graphics 645, OpenGL 4.1)",
    ),
];

const LINUX_WEBGL_POOL: &[(&str, &str)] = &[
    ("Mesa", "Mesa Intel(R) UHD Graphics 770 (ADL-S GT1)"),
    ("Mesa", "Mesa Intel(R) Xe Graphics (TGL GT2)"),
    (
        "AMD",
        "AMD Radeon RX 6600 (radeonsi, navi23, LLVM 18.1.8, DRM 3.57)",
    ),
    (
        "AMD",
        "AMD Radeon Graphics (radeonsi, renoir, LLVM 17.0.6, DRM 3.54)",
    ),
    ("NVIDIA Corporation", "NVIDIA GeForce RTX 3060/PCIe/SSE2"),
];

const WINDOWS_FONTS: &[&str] = &[
    "Arial",
    "Calibri",
    "Cambria",
    "Consolas",
    "Courier New",
    "Georgia",
    "Impact",
    "Lucida Console",
    "Microsoft Sans Serif",
    "Segoe UI",
    "Tahoma",
    "Times New Roman",
    "Trebuchet MS",
    "Verdana",
];

const MACOS_FONTS: &[&str] = &[
    "American Typewriter",
    "Arial",
    "Avenir",
    "Baskerville",
    "Courier New",
    "Futura",
    "Geneva",
    "Georgia",
    "Helvetica",
    "Helvetica Neue",
    "Lucida Grande",
    "Menlo",
    "Monaco",
    "Optima",
    "Palatino",
    "SF Pro Display",
    "Times New Roman",
    "Trebuchet MS",
    "Verdana",
];

const LINUX_FONTS: &[&str] = &[
    "Cantarell",
    "DejaVu Sans",
    "DejaVu Sans Mono",
    "DejaVu Serif",
    "Liberation Mono",
    "Liberation Sans",
    "Liberation Serif",
    "Noto Sans",
    "Noto Serif",
    "Ubuntu",
    "Ubuntu Mono",
];

const DEFAULT_LOCALES: &[LocalePreset] = &[
    LocalePreset {
        locale: "en-US",
        languages: &["en-US", "en"],
        timezone: "America/New_York",
    },
    LocalePreset {
        locale: "en-US",
        languages: &["en-US", "en"],
        timezone: "America/Chicago",
    },
    LocalePreset {
        locale: "en-US",
        languages: &["en-US", "en"],
        timezone: "America/Los_Angeles",
    },
    LocalePreset {
        locale: "en-GB",
        languages: &["en-GB", "en"],
        timezone: "Europe/London",
    },
];

const WINDOWS_PLATFORM_VERSIONS: &[&str] = &["10.0.0", "15.0.0", "19.0.0"];
const MACOS_PLATFORM_VERSIONS: &[&str] = &["13.6.7", "14.5.0", "14.6.1", "15.1.0", "15.2.0"];
const LINUX_PLATFORM_VERSIONS: &[&str] = &["6.6.0", "6.8.0", "6.11.0"];

fn choose<'a, T>(rng: &mut impl Rng, slice: &'a [T]) -> &'a T {
    let idx = rng.gen_range(0..slice.len());
    &slice[idx]
}

/// Parsed browser core version components (e.g., `"159.0-beta.48"` -> `(159, 0, "159.0")`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedCoreVersion {
    major: u32,
    minor: u32,
    numeric_prefix: String,
}

fn parse_core_version(raw: &str) -> Option<ParsedCoreVersion> {
    static VER_RE: OnceLock<Regex> = OnceLock::new();
    let re = VER_RE.get_or_init(|| {
        Regex::new(r"(\d+)(?:\.(\d+))?(?:\.(\d+))?(?:\.(\d+))?")
            .unwrap_or_else(|_| unreachable!("static version regex is valid"))
    });
    let caps = re.captures(raw.trim())?;
    let major = caps.get(1)?.as_str().parse::<u32>().ok()?;
    let minor = caps
        .get(2)
        .and_then(|m| m.as_str().parse::<u32>().ok())
        .unwrap_or(0);
    let numeric_prefix = caps.get(0)?.as_str().to_string();
    Some(ParsedCoreVersion {
        major,
        minor,
        numeric_prefix,
    })
}

fn format_accept_language(languages: &[String]) -> String {
    if languages.is_empty() {
        return "en-US,en;q=0.9".to_string();
    }
    let mut parts = Vec::with_capacity(languages.len());
    for (idx, lang) in languages.iter().enumerate() {
        if idx == 0 {
            parts.push(lang.clone());
        } else {
            let q = (10u32.saturating_sub(u32::try_from(idx).unwrap_or(9))).max(1);
            parts.push(format!("{lang};q=0.{q}"));
        }
    }
    parts.join(",")
}

/// Format a plain comma-separated BCP-47 language list for Chromium's `--accept-lang` switch
/// (Chromium automatically assigns `;q=` weights; embedding `;q=` corrupts `navigator.languages`).
pub fn format_chromium_accept_lang(languages: &[String]) -> String {
    let mut cleaned = Vec::with_capacity(languages.len());
    for raw in languages {
        let token = raw.split(';').next().unwrap_or("").trim();
        if !token.is_empty() && !cleaned.iter().any(|existing: &String| existing == token) {
            cleaned.push(token.to_string());
        }
    }
    if cleaned.is_empty() {
        "en-US,en".to_string()
    } else {
        cleaned.join(",")
    }
}

/// Sanitize a stored Chromium `accept_lang` value by stripping any `;q=...` quality weights
/// (e.g. legacy `"en-US,en;q=0.9"` -> `"en-US,en"`).
pub fn sanitize_chromium_accept_lang(raw: &str) -> String {
    let mut cleaned = Vec::new();
    for segment in raw.split(',') {
        let token = segment.split(';').next().unwrap_or("").trim();
        if !token.is_empty() && !cleaned.iter().any(|existing: &String| existing == token) {
            cleaned.push(token.to_string());
        }
    }
    cleaned.join(",")
}

fn split_bcp47(locale: &str) -> (String, Option<String>) {
    if let Some((lang, region)) = locale.split_once('-') {
        (lang.to_ascii_lowercase(), Some(region.to_ascii_uppercase()))
    } else {
        (locale.to_ascii_lowercase(), None)
    }
}

fn firefox_app_version_for_os(os: OsTarget) -> &'static str {
    match os {
        OsTarget::Windows => "5.0 (Windows)",
        OsTarget::Macos => "5.0 (Macintosh)",
        OsTarget::Linux => "5.0 (X11)",
    }
}

/// Generate a realistic, internally coherent OS-matched browser fingerprint for `engine` and `os`.
pub fn generate_fingerprint(
    engine: EngineType,
    os: OsTarget,
    core_version: Option<&str>,
) -> FingerprintConfig {
    let mut rng = rand::thread_rng();

    let parsed_ver = core_version.and_then(parse_core_version);
    let (major, minor, full_chromium_ver) = match engine {
        EngineType::Camoucat => match parsed_ver {
            Some(v) => (v.major, v.minor, format!("{}.0.0.0", v.major)),
            None => (
                DEFAULT_CAMOUCAT_MAJOR,
                0,
                format!("{DEFAULT_CAMOUCAT_MAJOR}.0.0.0"),
            ),
        },
        EngineType::Chromium => match parsed_ver {
            Some(v) => {
                let full = if v.numeric_prefix.matches('.').count() >= 3 {
                    v.numeric_prefix
                } else {
                    format!("{}.0.0.0", v.major)
                };
                (v.major, v.minor, full)
            }
            None => (
                DEFAULT_CHROMIUM_MAJOR,
                0,
                format!("{DEFAULT_CHROMIUM_MAJOR}.0.0.0"),
            ),
        },
    };

    let (platform, oscpu, user_agent) = match (engine, os) {
        (EngineType::Camoucat, OsTarget::Windows) => (
            "Win32".to_string(),
            Some("Windows NT 10.0; Win64; x64".to_string()),
            format!(
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:{major}.{minor}) Gecko/20100101 Firefox/{major}.{minor}"
            ),
        ),
        (EngineType::Camoucat, OsTarget::Macos) => (
            "MacIntel".to_string(),
            Some("Intel Mac OS X 10.15".to_string()),
            format!(
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:{major}.{minor}) Gecko/20100101 Firefox/{major}.{minor}"
            ),
        ),
        (EngineType::Camoucat, OsTarget::Linux) => (
            "Linux x86_64".to_string(),
            Some("Linux x86_64".to_string()),
            format!(
                "Mozilla/5.0 (X11; Linux x86_64; rv:{major}.{minor}) Gecko/20100101 Firefox/{major}.{minor}"
            ),
        ),
        (EngineType::Chromium, OsTarget::Windows) => (
            "Win32".to_string(),
            None,
            format!(
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{major}.0.0.0 Safari/537.36"
            ),
        ),
        (EngineType::Chromium, OsTarget::Macos) => (
            "MacIntel".to_string(),
            None,
            format!(
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{major}.0.0.0 Safari/537.36"
            ),
        ),
        (EngineType::Chromium, OsTarget::Linux) => (
            "Linux x86_64".to_string(),
            None,
            format!(
                "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{major}.0.0.0 Safari/537.36"
            ),
        ),
    };

    let screen = *choose(
        &mut rng,
        match os {
            OsTarget::Windows => WINDOWS_SCREENS,
            OsTarget::Macos => MACOS_SCREENS,
            OsTarget::Linux => LINUX_SCREENS,
        },
    );

    let avail_width = screen.width;
    let avail_height = screen.height.saturating_sub(screen.avail_bottom_margin);
    let hardware_concurrency = *choose(
        &mut rng,
        match os {
            OsTarget::Macos => MACOS_HW_CONCURRENCY_POOL,
            OsTarget::Windows | OsTarget::Linux => HW_CONCURRENCY_POOL,
        },
    );
    let device_memory = *choose(&mut rng, DEVICE_MEMORY_POOL);

    let (webgl_vendor, webgl_renderer) = *choose(
        &mut rng,
        match (engine, os) {
            (_, OsTarget::Windows) => WINDOWS_WEBGL_POOL,
            (EngineType::Camoucat, OsTarget::Macos) => MACOS_CAMOUCAT_WEBGL_POOL,
            (EngineType::Chromium, OsTarget::Macos) => MACOS_CHROMIUM_WEBGL_POOL,
            (_, OsTarget::Linux) => LINUX_WEBGL_POOL,
        },
    );

    let fonts: Vec<String> = match os {
        OsTarget::Windows => WINDOWS_FONTS,
        OsTarget::Macos => MACOS_FONTS,
        OsTarget::Linux => LINUX_FONTS,
    }
    .iter()
    .map(|f| (*f).to_string())
    .collect();

    let locale_preset = *choose(&mut rng, DEFAULT_LOCALES);
    let locale = locale_preset.locale.to_string();
    let languages: Vec<String> = locale_preset
        .languages
        .iter()
        .map(|l| (*l).to_string())
        .collect();
    let timezone = locale_preset.timezone.to_string();

    let camoucat = if engine == EngineType::Camoucat {
        let mut config = Map::new();
        config.insert(
            "navigator.userAgent".into(),
            Value::String(user_agent.clone()),
        );
        config.insert(
            "navigator.appVersion".into(),
            Value::String(firefox_app_version_for_os(os).to_string()),
        );
        if let Some(ref osc) = oscpu {
            config.insert("navigator.oscpu".into(), Value::String(osc.clone()));
        }
        config.insert("navigator.platform".into(), Value::String(platform.clone()));
        config.insert("navigator.language".into(), Value::String(locale.clone()));
        config.insert(
            "navigator.hardwareConcurrency".into(),
            Value::from(hardware_concurrency),
        );
        config.insert("navigator.maxTouchPoints".into(), Value::from(0u32));
        config.insert(
            "headers.User-Agent".into(),
            Value::String(user_agent.clone()),
        );
        config.insert(
            "headers.Accept-Language".into(),
            Value::String(format_accept_language(&languages)),
        );
        config.insert("screen.width".into(), Value::from(screen.width));
        config.insert("screen.height".into(), Value::from(screen.height));
        config.insert("screen.availWidth".into(), Value::from(avail_width));
        config.insert("screen.availHeight".into(), Value::from(avail_height));
        config.insert("screen.availTop".into(), Value::from(screen.avail_top));
        config.insert("screen.availLeft".into(), Value::from(0u32));
        config.insert("screen.colorDepth".into(), Value::from(24u32));
        config.insert("screen.pixelDepth".into(), Value::from(24u32));
        config.insert("window.devicePixelRatio".into(), Value::from(screen.dpr));
        config.insert(
            "webGl:vendor".into(),
            Value::String(webgl_vendor.to_string()),
        );
        config.insert(
            "webGl:renderer".into(),
            Value::String(webgl_renderer.to_string()),
        );
        config.insert(
            "fonts".into(),
            Value::Array(fonts.iter().cloned().map(Value::String).collect()),
        );
        config.insert("timezone".into(), Value::String(timezone.clone()));

        let (lang_code, region_code) = split_bcp47(&locale);
        config.insert("locale:language".into(), Value::String(lang_code));
        if let Some(reg) = region_code {
            config.insert("locale:region".into(), Value::String(reg));
        }
        config.insert("locale:all".into(), Value::String(languages.join(",")));
        config.insert(
            "input:windowsKeyboard".into(),
            Value::Bool(os == OsTarget::Windows),
        );

        Some(CamoucatFingerprint {
            config,
            prefs: Map::new(),
        })
    } else {
        None
    };

    let chromium = if engine == EngineType::Chromium {
        let seed: i64 = rng.gen_range(100_000i64..=2_147_483_647i64);
        let platform_version = (*choose(
            &mut rng,
            match os {
                OsTarget::Windows => WINDOWS_PLATFORM_VERSIONS,
                OsTarget::Macos => MACOS_PLATFORM_VERSIONS,
                OsTarget::Linux => LINUX_PLATFORM_VERSIONS,
            },
        ))
        .to_string();

        Some(ChromiumFingerprint {
            seed,
            platform: os.as_str().to_string(),
            platform_version,
            brand: "Chrome".to_string(),
            brand_version: full_chromium_ver,
            hardware_concurrency,
            timezone: timezone.clone(),
            lang: locale.clone(),
            accept_lang: format_chromium_accept_lang(&languages),
            extra_args: Vec::new(),
        })
    } else {
        None
    };

    FingerprintConfig {
        os,
        user_agent,
        browser_major_version: major,
        platform,
        oscpu,
        locale,
        languages,
        timezone,
        screen_width: screen.width,
        screen_height: screen.height,
        avail_width,
        avail_height,
        color_depth: 24,
        device_pixel_ratio: screen.dpr,
        hardware_concurrency,
        device_memory,
        max_touch_points: 0,
        webgl_vendor: webgl_vendor.to_string(),
        webgl_renderer: webgl_renderer.to_string(),
        fonts,
        geolocation: None,
        webrtc_ipv4: None,
        webrtc_ipv6: None,
        camoucat,
        chromium,
    }
}

/// Synchronize geolocation coordinates, timezone, and country-aligned locale/languages
/// into a profile's fingerprint (including engine-specific Camoucat/Chromium maps).
pub fn apply_geoip_to_fingerprint(
    fp: &mut FingerprintConfig,
    geo: &GeoLocation,
    country: Option<&str>,
    timezone: Option<&str>,
) {
    apply_proxy_geo_to_fingerprint(fp, Some(geo), country, timezone, None);
}

/// Synchronize partial or full proxy GeoIP metadata (`geo`, `country`, `timezone`, and `exit_ip`
/// for `webrtc:ipv4`/`webrtc:ipv6`) into a profile's unified fingerprint and engine-specific maps.
pub fn apply_proxy_geo_to_fingerprint(
    fp: &mut FingerprintConfig,
    geo: Option<&GeoLocation>,
    country: Option<&str>,
    timezone: Option<&str>,
    exit_ip: Option<&str>,
) {
    if let Some(g) = geo {
        fp.geolocation = Some(g.clone());
    }

    let tz_clean = timezone.map(str::trim).filter(|s| !s.is_empty());
    if let Some(tz) = tz_clean {
        fp.timezone = tz.to_string();
    }

    let country_clean = country.map(str::trim).filter(|s| !s.is_empty());
    if let Some(cc) = country_clean {
        let (locale, langs) = locale_for_country(cc);
        fp.locale = locale.to_string();
        fp.languages = langs.iter().map(|s| (*s).to_string()).collect();
    }

    let parsed_ip = exit_ip
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|raw| raw.parse::<IpAddr>().ok());
    if let Some(ip) = parsed_ip {
        match ip {
            IpAddr::V4(v4) => {
                fp.webrtc_ipv4 = Some(v4.to_string());
                fp.webrtc_ipv6 = None;
            }
            IpAddr::V6(v6) => {
                fp.webrtc_ipv6 = Some(v6.to_string());
                fp.webrtc_ipv4 = None;
            }
        }
    }

    let http_accept_lang = format_accept_language(&fp.languages);
    let chromium_accept_lang = format_chromium_accept_lang(&fp.languages);

    if let Some(ref mut camou) = fp.camoucat {
        if let Some(g) = geo {
            camou
                .config
                .insert("geolocation:latitude".into(), Value::from(g.latitude));
            camou
                .config
                .insert("geolocation:longitude".into(), Value::from(g.longitude));
            camou
                .config
                .insert("geolocation:accuracy".into(), Value::from(g.accuracy));
        }

        if tz_clean.is_some() || geo.is_some() {
            camou
                .config
                .insert("timezone".into(), Value::String(fp.timezone.clone()));
        }

        if country_clean.is_some() || geo.is_some() {
            camou.config.insert(
                "navigator.language".into(),
                Value::String(fp.locale.clone()),
            );
            camou.config.insert(
                "headers.Accept-Language".into(),
                Value::String(http_accept_lang),
            );

            let (lang_code, region_code) = split_bcp47(&fp.locale);
            camou
                .config
                .insert("locale:language".into(), Value::String(lang_code));
            if let Some(reg) = region_code {
                camou
                    .config
                    .insert("locale:region".into(), Value::String(reg));
            } else {
                camou.config.remove("locale:region");
            }
            let locale_all = if fp.languages.is_empty() {
                fp.locale.clone()
            } else {
                fp.languages.join(",")
            };
            camou
                .config
                .insert("locale:all".into(), Value::String(locale_all));
        }

        if let Some(ip) = parsed_ip {
            match ip {
                IpAddr::V4(v4) => {
                    camou
                        .config
                        .insert("webrtc:ipv4".into(), Value::String(v4.to_string()));
                    camou.config.remove("webrtc:ipv6");
                }
                IpAddr::V6(v6) => {
                    camou
                        .config
                        .insert("webrtc:ipv6".into(), Value::String(v6.to_string()));
                    camou.config.remove("webrtc:ipv4");
                }
            }
        }
    }

    if let Some(ref mut chr) = fp.chromium {
        if tz_clean.is_some() || geo.is_some() {
            chr.timezone = fp.timezone.clone();
        }
        if country_clean.is_some() || geo.is_some() {
            chr.lang = fp.locale.clone();
            chr.accept_lang = chromium_accept_lang;
        }
    }
}

/// Clear proxy-derived WebRTC exit IP spoofing fields when a proxy is unassigned from a profile.
pub fn clear_proxy_network_fp(fp: &mut FingerprintConfig) {
    fp.webrtc_ipv4 = None;
    fp.webrtc_ipv6 = None;
    if let Some(ref mut camou) = fp.camoucat {
        camou.config.remove("webrtc:ipv4");
        camou.config.remove("webrtc:ipv6");
    }
}

fn locale_for_country(country_code: &str) -> (&'static str, &'static [&'static str]) {
    match country_code.to_ascii_uppercase().as_str() {
        "US" => ("en-US", &["en-US", "en"]),
        "GB" | "UK" => ("en-GB", &["en-GB", "en"]),
        "CA" => ("en-CA", &["en-CA", "en"]),
        "AU" => ("en-AU", &["en-AU", "en"]),
        "NZ" => ("en-NZ", &["en-NZ", "en"]),
        "IE" => ("en-IE", &["en-IE", "en"]),
        "SG" => ("en-SG", &["en-SG", "en"]),
        "DE" => ("de-DE", &["de-DE", "de", "en-US", "en"]),
        "AT" => ("de-AT", &["de-AT", "de", "en-US", "en"]),
        "CH" => ("de-CH", &["de-CH", "de", "en-US", "en"]),
        "FR" => ("fr-FR", &["fr-FR", "fr", "en-US", "en"]),
        "NL" => ("nl-NL", &["nl-NL", "nl", "en-US", "en"]),
        "BE" => ("nl-BE", &["nl-BE", "nl", "fr-BE", "en"]),
        "ES" => ("es-ES", &["es-ES", "es", "en-US", "en"]),
        "MX" => ("es-MX", &["es-MX", "es", "en-US", "en"]),
        "IT" => ("it-IT", &["it-IT", "it", "en-US", "en"]),
        "PT" => ("pt-PT", &["pt-PT", "pt", "en-US", "en"]),
        "BR" => ("pt-BR", &["pt-BR", "pt", "en-US", "en"]),
        "PL" => ("pl-PL", &["pl-PL", "pl", "en-US", "en"]),
        "SE" => ("sv-SE", &["sv-SE", "sv", "en-US", "en"]),
        "NO" => ("nb-NO", &["nb-NO", "nb", "en-US", "en"]),
        "DK" => ("da-DK", &["da-DK", "da", "en-US", "en"]),
        "FI" => ("fi-FI", &["fi-FI", "fi", "en-US", "en"]),
        "TR" => ("tr-TR", &["tr-TR", "tr", "en-US", "en"]),
        "RU" => ("ru-RU", &["ru-RU", "ru", "en-US", "en"]),
        "UA" => ("uk-UA", &["uk-UA", "uk", "en-US", "en"]),
        "JP" => ("ja-JP", &["ja-JP", "ja", "en-US", "en"]),
        "KR" => ("ko-KR", &["ko-KR", "ko", "en-US", "en"]),
        "CN" => ("zh-CN", &["zh-CN", "zh", "en-US", "en"]),
        "TW" => ("zh-TW", &["zh-TW", "zh", "en-US", "en"]),
        "HK" => ("zh-HK", &["zh-HK", "zh", "en-US", "en"]),
        "VN" => ("vi-VN", &["vi-VN", "vi", "en-US", "en"]),
        "TH" => ("th-TH", &["th-TH", "th", "en-US", "en"]),
        "ID" => ("id-ID", &["id-ID", "id", "en-US", "en"]),
        "IN" => ("en-IN", &["en-IN", "en"]),
        _ => ("en-US", &["en-US", "en"]),
    }
}

/// Update ONLY the browser version tokens in a profile's fingerprint when a browser core
/// upgrades, preserving 100% of hardware, OS, GPU, seed, screen, fonts, timezone, and locale.
///
/// Returns `true` if any version token was updated, or `false` if already matching or unparseable.
pub fn smart_ua_sync(
    fp: &mut FingerprintConfig,
    engine: EngineType,
    new_core_version: &str,
) -> bool {
    let Some(parsed) = parse_core_version(new_core_version) else {
        return false;
    };

    let mut changed = false;

    if fp.browser_major_version != parsed.major {
        fp.browser_major_version = parsed.major;
        changed = true;
    }

    match engine {
        EngineType::Camoucat => {
            let ff_token = format!("{}.{}", parsed.major, parsed.minor);
            let updated_ua = replace_firefox_ua_version(&fp.user_agent, &ff_token);
            if updated_ua != fp.user_agent {
                fp.user_agent = updated_ua;
                changed = true;
            }

            if let Some(ref mut camou) = fp.camoucat {
                for key in [
                    "navigator.userAgent",
                    "headers.User-Agent",
                    "navigator.appVersion",
                ] {
                    if let Some(Value::String(existing)) = camou.config.get(key) {
                        let replaced = replace_firefox_ua_version(existing, &ff_token);
                        if replaced != *existing {
                            camou
                                .config
                                .insert(key.to_string(), Value::String(replaced));
                            changed = true;
                        }
                    }
                }
            }
        }
        EngineType::Chromium => {
            let ua_ver = format!("{}.0.0.0", parsed.major);
            let updated_ua = replace_chromium_ua_version(&fp.user_agent, &ua_ver);
            if updated_ua != fp.user_agent {
                fp.user_agent = updated_ua;
                changed = true;
            }

            let brand_ver = if parsed.numeric_prefix.matches('.').count() >= 3 {
                parsed.numeric_prefix
            } else {
                ua_ver
            };

            if let Some(ref mut chr) = fp.chromium {
                if chr.brand_version != brand_ver {
                    chr.brand_version = brand_ver;
                    changed = true;
                }
            }
        }
    }

    changed
}

fn replace_firefox_ua_version(input: &str, ff_token: &str) -> String {
    static RV_RE: OnceLock<Regex> = OnceLock::new();
    static FF_RE: OnceLock<Regex> = OnceLock::new();

    let rv_re = RV_RE.get_or_init(|| {
        Regex::new(r"rv:\d+(?:\.\d+)*").unwrap_or_else(|_| unreachable!("static rv regex is valid"))
    });
    let ff_re = FF_RE.get_or_init(|| {
        Regex::new(r"Firefox/\d+(?:\.\d+)*")
            .unwrap_or_else(|_| unreachable!("static Firefox regex is valid"))
    });

    let step1 = rv_re.replace_all(input, format!("rv:{ff_token}"));
    ff_re
        .replace_all(&step1, format!("Firefox/{ff_token}"))
        .into_owned()
}

fn replace_chromium_ua_version(input: &str, chrome_ver: &str) -> String {
    static CHROME_RE: OnceLock<Regex> = OnceLock::new();
    let chrome_re = CHROME_RE.get_or_init(|| {
        Regex::new(r"Chrome/\d+(?:\.\d+){1,3}")
            .unwrap_or_else(|_| unreachable!("static Chrome regex is valid"))
    });
    chrome_re
        .replace_all(input, format!("Chrome/{chrome_ver}"))
        .into_owned()
}

/// Serialize `value` as compact JSON and split into 1-based contiguous environment variable chunks
/// (`<prefix>_1`, `<prefix>_2`, ...) where every chunk is `<= max_chunk_bytes` and split strictly
/// on valid UTF-8 `char` boundaries.
pub fn chunk_camou_env(
    prefix: &str,
    value: &Value,
    max_chunk_bytes: usize,
) -> Vec<(String, String)> {
    let Ok(compact) = serde_json::to_string(value) else {
        return Vec::new();
    };
    if compact.is_empty() {
        return Vec::new();
    }

    let limit = if max_chunk_bytes == 0 {
        DEFAULT_CAMOU_CHUNK_BYTES
    } else {
        max_chunk_bytes
    };

    let mut chunks = Vec::new();
    let mut remaining = compact.as_str();
    let mut index = 1usize;

    while !remaining.is_empty() {
        let split_at = if remaining.len() <= limit {
            remaining.len()
        } else {
            let mut end = limit;
            while end > 0 && !remaining.is_char_boundary(end) {
                end -= 1;
            }
            if end == 0 {
                // Edge case: `limit` is smaller than a single multi-byte UTF-8 codepoint.
                remaining.chars().next().map(char::len_utf8).unwrap_or(1)
            } else {
                end
            }
        };

        let (head, tail) = remaining.split_at(split_at);
        chunks.push((format!("{prefix}_{index}"), head.to_string()));
        remaining = tail;
        index += 1;
    }

    chunks
}

/// Validate that every entry in a `CAMOU_PREFS_*` map strictly obeys `camoucat.cfg`'s type rules:
/// ONLY `string`, `bool`, or integer `number` fitting in `i32` (`branch.setStringPref` /
/// `setIntPref` / `setBoolPref`). Any float, `null`, array, or object causes Camoucat to force-quit.
pub fn validate_camou_prefs(prefs: &Map<String, Value>) -> AppResult<()> {
    for (key, value) in prefs {
        match value {
            Value::String(_) | Value::Bool(_) => {}
            Value::Number(num) => {
                let valid_int = num.as_i64().is_some_and(|v| i32::try_from(v).is_ok());
                if !valid_int {
                    return Err(AppError::BadRequest(format!(
                        "CAMOU_PREFS key '{key}' must be a 32-bit integer, bool, or string (floats/out-of-range ints are rejected by camoucat.cfg)"
                    )));
                }
            }
            _ => {
                return Err(AppError::BadRequest(format!(
                    "CAMOU_PREFS key '{key}' has unsupported JSON type (only string, int, or bool allowed)"
                )));
            }
        }
    }
    Ok(())
}

/// Build strictly typed Firefox/Camoucat preferences (`CAMOU_PREFS_*`) routing traffic through
/// the local proxy relay on `127.0.0.1:<relay_port>` with remote SOCKS5 DNS (`socks_remote_dns`)
/// and stock-shaped WebRTC IP-leak hardening (matching `camoucat.cfg` FF142+/159 rules).
pub fn build_camoucat_proxy_prefs(relay_port: u16, has_upstream_proxy: bool) -> Map<String, Value> {
    let mut prefs = Map::new();

    if relay_port > 0 {
        prefs.insert("network.proxy.type".into(), Value::from(1i32));
        prefs.insert(
            "network.proxy.http".into(),
            Value::String("127.0.0.1".into()),
        );
        prefs.insert(
            "network.proxy.http_port".into(),
            Value::from(i32::from(relay_port)),
        );
        prefs.insert(
            "network.proxy.ssl".into(),
            Value::String("127.0.0.1".into()),
        );
        prefs.insert(
            "network.proxy.ssl_port".into(),
            Value::from(i32::from(relay_port)),
        );
        prefs.insert(
            "network.proxy.socks".into(),
            Value::String("127.0.0.1".into()),
        );
        prefs.insert(
            "network.proxy.socks_port".into(),
            Value::from(i32::from(relay_port)),
        );
        prefs.insert("network.proxy.socks_version".into(), Value::from(5i32));
        prefs.insert("network.proxy.socks_remote_dns".into(), Value::Bool(true));
        prefs.insert(
            "network.proxy.no_proxies_on".into(),
            Value::String(String::new()),
        );
        prefs.insert(
            "network.proxy.allow_hijacking_localhost".into(),
            Value::Bool(false),
        );
    } else {
        prefs.insert("network.proxy.type".into(), Value::from(0i32));
    }

    // WebRTC leak hardening (camoucat.cfg #538): keep host candidate with mDNS obfuscation
    // so ICE candidate shape matches stock Firefox while preventing WAN/LAN IP leaks.
    // Whenever a local relay is attached (`relay_port > 0`), keep proxy_only enabled so live
    // Direct -> Proxy hot-swaps never leak real WebRTC UDP traffic outside the proxy.
    let enforce_proxy_only = relay_port > 0 || has_upstream_proxy;
    prefs.insert(
        "media.peerconnection.ice.no_host".into(),
        Value::Bool(false),
    );
    prefs.insert(
        "media.peerconnection.ice.obfuscate_host_addresses".into(),
        Value::Bool(true),
    );
    prefs.insert(
        "media.peerconnection.ice.default_address_only".into(),
        Value::Bool(true),
    );
    prefs.insert(
        "media.peerconnection.ice.proxy_only_if_behind_proxy".into(),
        Value::Bool(enforce_proxy_only),
    );
    prefs.insert(
        "media.peerconnection.ice.proxy_only_if_pbmode".into(),
        Value::Bool(enforce_proxy_only),
    );

    prefs
}

/// Build the final `CAMOU_CONFIG` JSON object from a `FingerprintConfig`, ensuring all core
/// unified fields are projected onto active Camoucat `properties.json` keys while preserving
/// any extra overrides stored in `fp.camoucat.config`.
pub fn build_camoucat_config_value(fp: &FingerprintConfig) -> Value {
    let mut map = fp
        .camoucat
        .as_ref()
        .map(|c| c.config.clone())
        .unwrap_or_default();

    map.entry("navigator.userAgent".to_string())
        .or_insert_with(|| Value::String(fp.user_agent.clone()));
    map.entry("navigator.appVersion".to_string())
        .or_insert_with(|| Value::String(firefox_app_version_for_os(fp.os).to_string()));
    map.entry("navigator.platform".to_string())
        .or_insert_with(|| Value::String(fp.platform.clone()));
    if let Some(ref oscpu) = fp.oscpu {
        map.entry("navigator.oscpu".to_string())
            .or_insert_with(|| Value::String(oscpu.clone()));
    }
    map.entry("navigator.language".to_string())
        .or_insert_with(|| Value::String(fp.locale.clone()));
    map.entry("navigator.hardwareConcurrency".to_string())
        .or_insert_with(|| Value::from(fp.hardware_concurrency));
    map.entry("navigator.maxTouchPoints".to_string())
        .or_insert_with(|| Value::from(fp.max_touch_points));
    map.entry("headers.User-Agent".to_string())
        .or_insert_with(|| Value::String(fp.user_agent.clone()));
    map.entry("headers.Accept-Language".to_string())
        .or_insert_with(|| Value::String(format_accept_language(&fp.languages)));
    map.entry("screen.width".to_string())
        .or_insert_with(|| Value::from(fp.screen_width));
    map.entry("screen.height".to_string())
        .or_insert_with(|| Value::from(fp.screen_height));
    map.entry("screen.availWidth".to_string())
        .or_insert_with(|| Value::from(fp.avail_width));
    map.entry("screen.availHeight".to_string())
        .or_insert_with(|| Value::from(fp.avail_height));
    map.entry("screen.availTop".to_string()).or_insert_with(|| {
        Value::from(if fp.os == OsTarget::Macos {
            25u32
        } else {
            0u32
        })
    });
    map.entry("screen.availLeft".to_string())
        .or_insert_with(|| Value::from(0u32));
    map.entry("screen.colorDepth".to_string())
        .or_insert_with(|| Value::from(fp.color_depth));
    map.entry("screen.pixelDepth".to_string())
        .or_insert_with(|| Value::from(fp.color_depth));
    map.entry("window.devicePixelRatio".to_string())
        .or_insert_with(|| Value::from(fp.device_pixel_ratio));
    map.entry("webGl:vendor".to_string())
        .or_insert_with(|| Value::String(fp.webgl_vendor.clone()));
    map.entry("webGl:renderer".to_string())
        .or_insert_with(|| Value::String(fp.webgl_renderer.clone()));
    map.entry("timezone".to_string())
        .or_insert_with(|| Value::String(fp.timezone.clone()));

    let (lang_code, region_code) = split_bcp47(&fp.locale);
    map.entry("locale:language".to_string())
        .or_insert_with(|| Value::String(lang_code));
    if let Some(reg) = region_code {
        map.entry("locale:region".to_string())
            .or_insert_with(|| Value::String(reg));
    }
    let locale_all = if fp.languages.is_empty() {
        fp.locale.clone()
    } else {
        fp.languages.join(",")
    };
    map.entry("locale:all".to_string())
        .or_insert_with(|| Value::String(locale_all));
    map.entry("input:windowsKeyboard".to_string())
        .or_insert_with(|| Value::Bool(fp.os == OsTarget::Windows));

    if !fp.fonts.is_empty() {
        map.entry("fonts".to_string())
            .or_insert_with(|| Value::Array(fp.fonts.iter().cloned().map(Value::String).collect()));
    }
    if let Some(ref geo) = fp.geolocation {
        map.entry("geolocation:latitude".to_string())
            .or_insert_with(|| Value::from(geo.latitude));
        map.entry("geolocation:longitude".to_string())
            .or_insert_with(|| Value::from(geo.longitude));
        map.entry("geolocation:accuracy".to_string())
            .or_insert_with(|| Value::from(geo.accuracy));
    }
    if let Some(ref ipv4) = fp.webrtc_ipv4 {
        map.entry("webrtc:ipv4".to_string())
            .or_insert_with(|| Value::String(ipv4.clone()));
    }
    if let Some(ref ipv6) = fp.webrtc_ipv6 {
        map.entry("webrtc:ipv6".to_string())
            .or_insert_with(|| Value::String(ipv6.clone()));
    }

    Value::Object(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_coherent_os_fingerprints_for_both_engines() {
        for os in [OsTarget::Windows, OsTarget::Macos, OsTarget::Linux] {
            let camou = generate_fingerprint(EngineType::Camoucat, os, Some("159.0-beta.48"));
            assert_eq!(camou.os, os);
            assert_eq!(camou.browser_major_version, 159);
            assert!(camou.user_agent.contains("Firefox/159.0"));
            assert!(camou.user_agent.contains("rv:159.0"));
            assert!(camou.camoucat.is_some());
            assert!(camou.chromium.is_none());
            let expected_hw_pool = match os {
                OsTarget::Macos => MACOS_HW_CONCURRENCY_POOL,
                OsTarget::Windows | OsTarget::Linux => HW_CONCURRENCY_POOL,
            };
            assert!(expected_hw_pool.contains(&camou.hardware_concurrency));
            assert!(DEVICE_MEMORY_POOL.contains(&camou.device_memory));
            assert!(!camou.fonts.is_empty());

            match os {
                OsTarget::Windows => {
                    assert_eq!(camou.platform, "Win32");
                    assert!(camou.user_agent.contains("Windows NT 10.0"));
                    assert!(camou.webgl_renderer.contains("Direct3D11"));
                    assert!(camou.fonts.iter().any(|f| f == "Segoe UI"));
                }
                OsTarget::Macos => {
                    assert_eq!(camou.platform, "MacIntel");
                    assert!(camou.user_agent.contains("Macintosh"));
                    assert!(
                        camou.webgl_vendor == "Apple" || camou.webgl_vendor == "Intel Inc.",
                        "unexpected macOS vendor: {}",
                        camou.webgl_vendor
                    );
                    assert!(camou.fonts.iter().any(|f| f == "Helvetica Neue"));
                }
                OsTarget::Linux => {
                    assert_eq!(camou.platform, "Linux x86_64");
                    assert!(camou.user_agent.contains("X11; Linux x86_64"));
                    assert!(camou.fonts.iter().any(|f| f == "DejaVu Sans"));
                }
            }

            let chr = generate_fingerprint(EngineType::Chromium, os, Some("135.0.7049.41"));
            assert_eq!(chr.os, os);
            assert_eq!(chr.browser_major_version, 135);
            assert!(chr.user_agent.contains("Chrome/135.0.0.0"));
            assert!(chr.camoucat.is_none());
            let chr_cfg = chr.chromium.as_ref().expect("chromium config");
            assert!(chr_cfg.seed >= 100_000);
            assert_eq!(chr_cfg.platform, os.as_str());
            assert_eq!(chr_cfg.brand_version, "135.0.7049.41");
            assert!(
                !chr_cfg.accept_lang.contains(";q="),
                "chromium accept_lang must not embed ;q= weights: {}",
                chr_cfg.accept_lang
            );
            let cc_cfg = camou.camoucat.as_ref().expect("camoucat config");
            assert_eq!(
                cc_cfg
                    .config
                    .get("input:windowsKeyboard")
                    .and_then(Value::as_bool),
                Some(os == OsTarget::Windows)
            );
        }
    }

    #[test]
    fn smart_ua_sync_updates_only_version_and_preserves_hardware_identity() {
        // 1. Camoucat upgrade 158.0 -> 159.0-beta.48
        let mut camou =
            generate_fingerprint(EngineType::Camoucat, OsTarget::Windows, Some("158.0"));
        let orig_webgl_vendor = camou.webgl_vendor.clone();
        let orig_webgl_renderer = camou.webgl_renderer.clone();
        let orig_screen = (camou.screen_width, camou.screen_height);
        let orig_hw = (camou.hardware_concurrency, camou.device_memory);
        let orig_fonts = camou.fonts.clone();
        let orig_platform = camou.platform.clone();

        assert!(smart_ua_sync(
            &mut camou,
            EngineType::Camoucat,
            "159.0-beta.48"
        ));
        assert_eq!(camou.browser_major_version, 159);
        assert!(camou.user_agent.contains("rv:159.0"));
        assert!(camou.user_agent.contains("Firefox/159.0"));
        assert!(camou.user_agent.contains("Windows NT 10.0; Win64; x64"));
        assert!(camou.user_agent.contains("Gecko/20100101"));

        let cc = camou.camoucat.as_ref().expect("camoucat map");
        assert_eq!(
            cc.config.get("navigator.userAgent").and_then(Value::as_str),
            Some(camou.user_agent.as_str())
        );

        // Hardware invariants untouched
        assert_eq!(camou.webgl_vendor, orig_webgl_vendor);
        assert_eq!(camou.webgl_renderer, orig_webgl_renderer);
        assert_eq!((camou.screen_width, camou.screen_height), orig_screen);
        assert_eq!((camou.hardware_concurrency, camou.device_memory), orig_hw);
        assert_eq!(camou.fonts, orig_fonts);
        assert_eq!(camou.platform, orig_platform);

        // Idempotent second call
        assert!(!smart_ua_sync(
            &mut camou,
            EngineType::Camoucat,
            "159.0-beta.48"
        ));

        // 2. Chromium upgrade 134 -> 136.0.7103.92
        let mut chr =
            generate_fingerprint(EngineType::Chromium, OsTarget::Macos, Some("134.0.6998.88"));
        let orig_seed = chr.chromium.as_ref().expect("chr").seed;
        let orig_chr_gpu = chr.webgl_renderer.clone();

        assert!(smart_ua_sync(
            &mut chr,
            EngineType::Chromium,
            "136.0.7103.92"
        ));
        assert_eq!(chr.browser_major_version, 136);
        assert!(chr.user_agent.contains("Chrome/136.0.0.0"));
        assert!(chr.user_agent.contains("Macintosh; Intel Mac OS X 10_15_7"));
        assert_eq!(
            chr.chromium.as_ref().expect("chr").brand_version,
            "136.0.7103.92"
        );
        assert_eq!(chr.chromium.as_ref().expect("chr").seed, orig_seed);
        assert_eq!(chr.webgl_renderer, orig_chr_gpu);
    }

    #[test]
    fn apply_geoip_syncs_timezone_locale_and_coordinates() {
        let mut fp = generate_fingerprint(EngineType::Camoucat, OsTarget::Windows, Some("159.0"));
        let geo = GeoLocation {
            latitude: 35.6762,
            longitude: 139.6503,
            accuracy: 25.0,
        };
        apply_geoip_to_fingerprint(&mut fp, &geo, Some("JP"), Some("Asia/Tokyo"));

        assert_eq!(fp.timezone, "Asia/Tokyo");
        assert_eq!(fp.locale, "ja-JP");
        assert_eq!(fp.languages[0], "ja-JP");
        assert_eq!(fp.geolocation, Some(geo));

        let cc = fp.camoucat.as_ref().expect("camoucat");
        assert_eq!(
            cc.config.get("timezone").and_then(Value::as_str),
            Some("Asia/Tokyo")
        );
        assert_eq!(
            cc.config.get("locale:language").and_then(Value::as_str),
            Some("ja")
        );
        assert_eq!(
            cc.config.get("locale:region").and_then(Value::as_str),
            Some("JP")
        );
        assert_eq!(
            cc.config
                .get("geolocation:latitude")
                .and_then(Value::as_f64),
            Some(35.6762)
        );
    }

    #[test]
    fn chunk_camou_env_respects_utf8_boundaries_and_2048_byte_limit() {
        // Build a large payload with multi-byte UTF-8 characters (Vietnamese, Japanese, Emoji)
        // placed specifically across 2048-byte boundaries.
        let mut map = Map::new();
        map.insert(
            "notes_vn".into(),
            Value::String("Tiếng Việt có dấu rất dài — ".repeat(90)),
        );
        map.insert(
            "notes_jp".into(),
            Value::String("東京大阪京都ブラウザ指紋🔥".repeat(80)),
        );
        let original = Value::Object(map);

        let chunks = chunk_camou_env("CAMOU_CONFIG", &original, DEFAULT_CAMOU_CHUNK_BYTES);
        assert!(
            chunks.len() >= 3,
            "expected multiple chunks, got {}",
            chunks.len()
        );

        let mut reassembled = String::new();
        for (idx, (key, val)) in chunks.iter().enumerate() {
            assert_eq!(key, &format!("CAMOU_CONFIG_{}", idx + 1));
            assert!(
                val.len() <= DEFAULT_CAMOU_CHUNK_BYTES,
                "chunk {key} exceeded 2048 bytes: {}",
                val.len()
            );
            reassembled.push_str(val);
        }

        let parsed: Value = serde_json::from_str(&reassembled).expect("reassembled valid JSON");
        assert_eq!(parsed, original);
    }

    #[test]
    fn build_camoucat_proxy_prefs_is_strictly_typed_and_validator_rejects_bad_types() {
        let prefs = build_camoucat_proxy_prefs(41234, true);
        validate_camou_prefs(&prefs).expect("valid prefs");

        assert_eq!(
            prefs.get("network.proxy.type").and_then(Value::as_i64),
            Some(1)
        );
        assert_eq!(
            prefs.get("network.proxy.socks").and_then(Value::as_str),
            Some("127.0.0.1")
        );
        assert_eq!(
            prefs
                .get("network.proxy.socks_port")
                .and_then(Value::as_i64),
            Some(41234)
        );
        assert_eq!(
            prefs
                .get("network.proxy.socks_remote_dns")
                .and_then(Value::as_bool),
            Some(true)
        );
        assert_eq!(
            prefs
                .get("media.peerconnection.ice.proxy_only_if_behind_proxy")
                .and_then(Value::as_bool),
            Some(true)
        );
        assert_eq!(
            prefs
                .get("media.peerconnection.ice.no_host")
                .and_then(Value::as_bool),
            Some(false)
        );

        // Verify direct-with-relay keeps WebRTC proxy_only enabled for safe Direct -> Proxy hot-swap.
        let direct_relay_prefs = build_camoucat_proxy_prefs(41234, false);
        validate_camou_prefs(&direct_relay_prefs).expect("valid direct-with-relay prefs");
        assert_eq!(
            direct_relay_prefs
                .get("media.peerconnection.ice.proxy_only_if_behind_proxy")
                .and_then(Value::as_bool),
            Some(true)
        );
        assert_eq!(
            direct_relay_prefs
                .get("media.peerconnection.ice.proxy_only_if_pbmode")
                .and_then(Value::as_bool),
            Some(true)
        );

        // Verify direct mode without relay prefs are also strictly typed.
        let direct_prefs = build_camoucat_proxy_prefs(0, false);
        validate_camou_prefs(&direct_prefs).expect("valid direct prefs");
        assert_eq!(
            direct_prefs
                .get("network.proxy.type")
                .and_then(Value::as_i64),
            Some(0)
        );

        // Verify validator rejects float, null, array, and object values.
        for bad in [
            Value::from(1.5f64),
            Value::Null,
            Value::Array(vec![Value::from(1)]),
            Value::Object(Map::new()),
        ] {
            let mut bad_map = Map::new();
            bad_map.insert("bad.pref".into(), bad);
            assert!(validate_camou_prefs(&bad_map).is_err());
        }
    }

    #[test]
    fn chromium_accept_lang_helpers_strip_q_weights() {
        assert_eq!(
            format_chromium_accept_lang(&[
                "de-DE".into(),
                "de".into(),
                "en-US".into(),
                "en".into()
            ]),
            "de-DE,de,en-US,en"
        );
        assert_eq!(
            format_chromium_accept_lang(&["en-US".into(), "en;q=0.9".into(), "en".into()]),
            "en-US,en"
        );
        assert_eq!(sanitize_chromium_accept_lang("en-US,en;q=0.9"), "en-US,en");
        assert_eq!(
            sanitize_chromium_accept_lang("de-DE, de;q=0.9, en-US;q=0.8, en;q=0.7"),
            "de-DE,de,en-US,en"
        );
    }

    #[test]
    fn build_camoucat_config_projects_locale_avail_offsets_and_windows_keyboard() {
        let win_base = FingerprintConfig::baseline(EngineType::Camoucat, OsTarget::Windows);
        let win_val = build_camoucat_config_value(&win_base);
        let win_obj = win_val.as_object().expect("json object");
        assert_eq!(
            win_obj.get("locale:language").and_then(Value::as_str),
            Some("en")
        );
        assert_eq!(
            win_obj.get("locale:region").and_then(Value::as_str),
            Some("US")
        );
        assert_eq!(
            win_obj.get("locale:all").and_then(Value::as_str),
            Some("en-US,en")
        );
        assert_eq!(
            win_obj.get("screen.availTop").and_then(Value::as_u64),
            Some(0)
        );
        assert_eq!(
            win_obj.get("screen.availLeft").and_then(Value::as_u64),
            Some(0)
        );
        assert_eq!(
            win_obj
                .get("input:windowsKeyboard")
                .and_then(Value::as_bool),
            Some(true)
        );

        let mac_base = FingerprintConfig::baseline(EngineType::Camoucat, OsTarget::Macos);
        let mac_val = build_camoucat_config_value(&mac_base);
        let mac_obj = mac_val.as_object().expect("json object");
        assert_eq!(
            mac_obj.get("screen.availTop").and_then(Value::as_u64),
            Some(25)
        );
        assert_eq!(
            mac_obj
                .get("input:windowsKeyboard")
                .and_then(Value::as_bool),
            Some(false)
        );
    }

    #[test]
    fn apply_proxy_geo_and_clear_network_fp_handle_partial_geo_and_webrtc_ip_families() {
        let mut camou =
            generate_fingerprint(EngineType::Camoucat, OsTarget::Windows, Some("159.0"));
        apply_proxy_geo_to_fingerprint(
            &mut camou,
            None,
            Some("DE"),
            Some("Europe/Berlin"),
            Some("203.0.113.7"),
        );
        assert_eq!(camou.timezone, "Europe/Berlin");
        assert_eq!(camou.locale, "de-DE");
        assert_eq!(camou.webrtc_ipv4.as_deref(), Some("203.0.113.7"));
        assert!(camou.webrtc_ipv6.is_none());
        let cc = camou.camoucat.as_ref().expect("camoucat");
        assert_eq!(
            cc.config.get("timezone").and_then(Value::as_str),
            Some("Europe/Berlin")
        );
        assert_eq!(
            cc.config.get("locale:all").and_then(Value::as_str),
            Some("de-DE,de,en-US,en")
        );
        assert_eq!(
            cc.config.get("webrtc:ipv4").and_then(Value::as_str),
            Some("203.0.113.7")
        );
        assert!(cc.config.get("webrtc:ipv6").is_none());

        // Switching to IPv6 removes stale IPv4 in both unified fp and camoucat.config.
        apply_proxy_geo_to_fingerprint(&mut camou, None, None, None, Some("2001:db8::9"));
        assert!(camou.webrtc_ipv4.is_none());
        assert_eq!(camou.webrtc_ipv6.as_deref(), Some("2001:db8::9"));
        let cc = camou.camoucat.as_ref().expect("camoucat");
        assert!(cc.config.get("webrtc:ipv4").is_none());
        assert_eq!(
            cc.config.get("webrtc:ipv6").and_then(Value::as_str),
            Some("2001:db8::9")
        );

        // Clearing proxy removes WebRTC IPs cleanly.
        clear_proxy_network_fp(&mut camou);
        assert!(camou.webrtc_ipv4.is_none());
        assert!(camou.webrtc_ipv6.is_none());
        let cc = camou.camoucat.as_ref().expect("camoucat");
        assert!(cc.config.get("webrtc:ipv4").is_none());
        assert!(cc.config.get("webrtc:ipv6").is_none());

        // Chromium accept_lang stays plain BCP-47 CSV without `;q=`.
        let mut chr = generate_fingerprint(
            EngineType::Chromium,
            OsTarget::Windows,
            Some("150.0.7871.186"),
        );
        apply_proxy_geo_to_fingerprint(
            &mut chr,
            None,
            Some("DE"),
            Some("Europe/Berlin"),
            Some("198.51.100.2"),
        );
        let ch = chr.chromium.as_ref().expect("chromium");
        assert_eq!(ch.timezone, "Europe/Berlin");
        assert_eq!(ch.lang, "de-DE");
        assert_eq!(ch.accept_lang, "de-DE,de,en-US,en");
        assert!(!ch.accept_lang.contains(";q="));
    }

    #[test]
    fn default_chromium_major_is_modern_and_macos_cores_start_at_8() {
        let default_chr = generate_fingerprint(EngineType::Chromium, OsTarget::Windows, None);
        assert_eq!(default_chr.browser_major_version, DEFAULT_CHROMIUM_MAJOR);
        assert_eq!(DEFAULT_CHROMIUM_MAJOR, 150);
        assert!(default_chr.user_agent.contains("Chrome/150.0.0.0"));
        assert_eq!(
            default_chr.chromium.as_ref().expect("chr").brand_version,
            "150.0.0.0"
        );

        for _ in 0..50 {
            let mac_camou = generate_fingerprint(EngineType::Camoucat, OsTarget::Macos, None);
            assert!(
                mac_camou.hardware_concurrency >= 8
                    && MACOS_HW_CONCURRENCY_POOL.contains(&mac_camou.hardware_concurrency),
                "unexpected macOS core count: {}",
                mac_camou.hardware_concurrency
            );
            let mac_chr = generate_fingerprint(EngineType::Chromium, OsTarget::Macos, None);
            assert!(
                mac_chr.hardware_concurrency >= 8
                    && MACOS_HW_CONCURRENCY_POOL.contains(&mac_chr.hardware_concurrency),
                "unexpected macOS Chromium core count: {}",
                mac_chr.hardware_concurrency
            );
        }
    }
}
