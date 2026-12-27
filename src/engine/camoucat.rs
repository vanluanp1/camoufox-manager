use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::engine::{validate_extra_args, validate_start_url};
use crate::error::AppResult;
use crate::models::{EngineType, FingerprintConfig};
use crate::{BrowserEngine, LaunchContext, LaunchSpec};

/// Maximum UTF-8 byte length per `CAMOU_CONFIG_*` / `CAMOU_PREFS_*` environment variable chunk.
pub const CAMOU_ENV_CHUNK_BYTES: usize = 2048;

/// Soft warning threshold for combined Camoucat env vars to stay safely within Windows' 32 KiB
/// process environment block limit.
const WINDOWS_SAFE_ENV_BYTES: usize = 28 * 1024;

/// Camoucat (Firefox) cache directories safely excluded during backup when `exclude_cache == true`.
pub const CAMOUCAT_CACHE_DIRS: &[&str] = &[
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

/// Browser engine implementation for Camoucat (Firefox-based anti-detect browser).
#[derive(Debug, Default, Clone, Copy)]
pub struct CamoucatEngine;

impl CamoucatEngine {
    /// Directories inside a Camoucat profile folder safe to exclude from backups.
    pub fn cache_dirs(&self) -> &'static [&'static str] {
        CAMOUCAT_CACHE_DIRS
    }
}

impl BrowserEngine for CamoucatEngine {
    fn engine_type(&self) -> EngineType {
        EngineType::Camoucat
    }

    fn binary_path(&self, core_dir: &Path) -> PathBuf {
        if core_dir.is_file() {
            return core_dir.to_path_buf();
        }

        #[cfg(windows)]
        let candidates: &[&str] = &["camoucat.exe", "camoufox.exe", "firefox.exe"];

        #[cfg(not(windows))]
        let candidates: &[&str] = &["camoucat", "camoufox", "firefox"];

        for name in candidates {
            let direct = core_dir.join(name);
            if direct.is_file() {
                return direct;
            }
        }

        // Check one nested level (for archives that wrap contents inside a single directory).
        if let Ok(entries) = std::fs::read_dir(core_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    for name in candidates {
                        let nested = path.join(name);
                        if nested.is_file() {
                            return nested;
                        }
                    }
                    #[cfg(target_os = "macos")]
                    {
                        for name in candidates {
                            let app_bin = path.join("Contents").join("MacOS").join(name);
                            if app_bin.is_file() {
                                return app_bin;
                            }
                        }
                    }
                }
            }
        }

        core_dir.join(candidates[0])
    }

    fn build_launch_spec(&self, ctx: &LaunchContext) -> AppResult<LaunchSpec> {
        let executable = self.binary_path(&ctx.core_dir);
        let working_dir = executable.parent().map(Path::to_path_buf);

        let mut args = vec![
            "-profile".to_string(),
            ctx.user_data_dir.to_string_lossy().into_owned(),
            "-no-remote".to_string(),
            "-new-instance".to_string(),
        ];

        #[cfg(target_os = "linux")]
        if !ctx.window_class.trim().is_empty() {
            // Pass both --class (X11 WM_CLASS) and --name (GTK3/Wayland app_id);
            // MOZ_APP_REMOTINGNAME is also set in env below for Gecko Wayland xdg_toplevel.app_id.
            args.push("--class".to_string());
            args.push(ctx.window_class.clone());
            args.push("--name".to_string());
            args.push(ctx.window_class.clone());
        }

        // Opt-in debugging ONLY (ADR-0002): never open WebDriver BiDi port unless requested.
        if let Some(debug_port) = ctx.debug_port {
            args.push("--remote-debugging-port".to_string());
            args.push(debug_port.to_string());
        }

        validate_extra_args(&ctx.extra_args, ctx.debug_port.is_some())?;
        for extra in &ctx.extra_args {
            if !extra.trim().is_empty() {
                args.push(extra.clone());
            }
        }

        if let Some(url) = ctx.start_url.as_deref().map(str::trim) {
            if !url.is_empty() {
                args.push(validate_start_url(url)?);
            }
        }

        // Build CAMOU_CONFIG and CAMOU_PREFS maps.
        let config_map = build_camou_config_map(&ctx.profile.fingerprint);
        let mut prefs_map = ctx
            .profile
            .fingerprint
            .camoucat
            .as_ref()
            .map(|c| c.prefs.clone())
            .unwrap_or_default();

        if let Some(relay_port) = ctx.relay_port {
            let proxy_prefs = crate::fingerprint::build_camoucat_proxy_prefs(
                relay_port,
                ctx.profile.proxy_id.is_some(),
            );
            for (k, v) in proxy_prefs {
                prefs_map.insert(k, v);
            }
        }

        // Validate every CAMOU_PREFS entry strictly so camoucat.cfg never hits eForceQuit.
        validate_camou_prefs(&prefs_map)?;

        let mut env = HashMap::new();
        let mut total_env_bytes = 0usize;

        #[cfg(target_os = "linux")]
        if !ctx.window_class.trim().is_empty() {
            env.insert("MOZ_APP_REMOTINGNAME".to_string(), ctx.window_class.clone());
        }

        if !config_map.is_empty() {
            let chunks = crate::fingerprint::chunk_camou_env(
                "CAMOU_CONFIG",
                &Value::Object(config_map),
                CAMOU_ENV_CHUNK_BYTES,
            );
            for (k, v) in chunks {
                total_env_bytes += k.len() + v.len() + 2;
                env.insert(k, v);
            }
        }

        if !prefs_map.is_empty() {
            let chunks = crate::fingerprint::chunk_camou_env(
                "CAMOU_PREFS",
                &Value::Object(prefs_map),
                CAMOU_ENV_CHUNK_BYTES,
            );
            for (k, v) in chunks {
                total_env_bytes += k.len() + v.len() + 2;
                env.insert(k, v);
            }
        }

        if total_env_bytes > WINDOWS_SAFE_ENV_BYTES {
            tracing::warn!(
                profile_id = %ctx.profile.id,
                total_env_bytes,
                "CAMOU_CONFIG + CAMOU_PREFS env payload approaches Windows 32 KiB environment limit"
            );
        }

        Ok(LaunchSpec {
            executable,
            args,
            env,
            working_dir,
        })
    }

    fn cache_exclude_dirs(&self) -> &'static [&'static str] {
        CAMOUCAT_CACHE_DIRS
    }
}

/// Populate a Camoucat C++ `properties.json`-compatible map from `FingerprintConfig`, preserving
/// any explicit per-property overrides already stored in `fp.camoucat.config`.
fn build_camou_config_map(fp: &FingerprintConfig) -> Map<String, Value> {
    let mut map = fp
        .camoucat
        .as_ref()
        .map(|c| c.config.clone())
        .unwrap_or_default();

    insert_str_if_absent(&mut map, "navigator.userAgent", &fp.user_agent);
    insert_str_if_absent(&mut map, "headers.User-Agent", &fp.user_agent);
    insert_str_if_absent(&mut map, "navigator.platform", &fp.platform);
    if let Some(oscpu) = fp.oscpu.as_deref() {
        insert_str_if_absent(&mut map, "navigator.oscpu", oscpu);
    }
    insert_str_if_absent(&mut map, "navigator.language", &fp.locale);

    map.entry("navigator.hardwareConcurrency".to_string())
        .or_insert_with(|| Value::from(fp.hardware_concurrency));
    map.entry("navigator.maxTouchPoints".to_string())
        .or_insert_with(|| Value::from(fp.max_touch_points));

    map.entry("screen.width".to_string())
        .or_insert_with(|| Value::from(fp.screen_width));
    map.entry("screen.height".to_string())
        .or_insert_with(|| Value::from(fp.screen_height));
    map.entry("screen.availWidth".to_string())
        .or_insert_with(|| Value::from(fp.avail_width));
    map.entry("screen.availHeight".to_string())
        .or_insert_with(|| Value::from(fp.avail_height));
    map.entry("screen.colorDepth".to_string())
        .or_insert_with(|| Value::from(fp.color_depth));
    map.entry("screen.pixelDepth".to_string())
        .or_insert_with(|| Value::from(fp.color_depth));
    map.entry("window.devicePixelRatio".to_string())
        .or_insert_with(|| Value::from(fp.device_pixel_ratio));

    insert_str_if_absent(&mut map, "timezone", &fp.timezone);
    insert_str_if_absent(&mut map, "webGl:vendor", &fp.webgl_vendor);
    insert_str_if_absent(&mut map, "webGl:renderer", &fp.webgl_renderer);

    if !fp.languages.is_empty() {
        let accept_lang = build_accept_language(&fp.languages);
        insert_str_if_absent(&mut map, "headers.Accept-Language", &accept_lang);
    }

    if !fp.locale.trim().is_empty() {
        let (lang, region) = split_locale(&fp.locale);
        insert_str_if_absent(&mut map, "locale:language", lang);
        if let Some(reg) = region {
            insert_str_if_absent(&mut map, "locale:region", reg);
        }
        insert_str_if_absent(&mut map, "locale:all", &fp.locale);
    }

    if !fp.fonts.is_empty() {
        map.entry("fonts".to_string())
            .or_insert_with(|| Value::Array(fp.fonts.iter().cloned().map(Value::String).collect()));
    }

    if let Some(geo) = &fp.geolocation {
        map.entry("geolocation:latitude".to_string())
            .or_insert_with(|| Value::from(geo.latitude));
        map.entry("geolocation:longitude".to_string())
            .or_insert_with(|| Value::from(geo.longitude));
        map.entry("geolocation:accuracy".to_string())
            .or_insert_with(|| Value::from(geo.accuracy));
    }

    if let Some(ipv4) = fp.webrtc_ipv4.as_deref() {
        insert_str_if_absent(&mut map, "webrtc:ipv4", ipv4);
    }
    if let Some(ipv6) = fp.webrtc_ipv6.as_deref() {
        insert_str_if_absent(&mut map, "webrtc:ipv6", ipv6);
    }

    map
}

fn insert_str_if_absent(map: &mut Map<String, Value>, key: &str, value: &str) {
    if !value.trim().is_empty() {
        map.entry(key.to_string())
            .or_insert_with(|| Value::String(value.to_string()));
    }
}

fn split_locale(locale: &str) -> (&str, Option<&str>) {
    let normalized = locale.trim();
    if let Some((lang, rest)) = normalized
        .split_once('-')
        .or_else(|| normalized.split_once('_'))
    {
        (lang, Some(rest))
    } else {
        (normalized, None)
    }
}

fn build_accept_language(languages: &[String]) -> String {
    let mut parts = Vec::with_capacity(languages.len());
    for (idx, lang) in languages.iter().enumerate() {
        let trimmed = lang.trim();
        if trimmed.is_empty() {
            continue;
        }
        if idx == 0 {
            parts.push(trimmed.to_string());
        } else {
            let q = 9usize.saturating_sub(idx.saturating_sub(1)).max(1);
            parts.push(format!("{trimmed};q=0.{q}"));
        }
    }
    parts.join(",")
}

/// Enforce Camoucat `camoucat.cfg`'s strict value-type contract (`string | 32-bit int | bool` only).
/// Any other JSON type or out-of-range integer would trigger `Services.startup.quit(eForceQuit)`.
pub fn validate_camou_prefs(prefs: &Map<String, Value>) -> AppResult<()> {
    crate::fingerprint::validate_camou_prefs(prefs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{now_rfc3339, CorePolicy, OsTarget, Profile};

    fn sample_context(debug_port: Option<u16>, relay_port: Option<u16>) -> LaunchContext {
        let now = now_rfc3339();
        let fp = FingerprintConfig::baseline(EngineType::Camoucat, OsTarget::Windows);
        let profile = Profile {
            id: "prof-camou-1".to_string(),
            name: "Camou Test".to_string(),
            engine: EngineType::Camoucat,
            os_target: OsTarget::Windows,
            core_policy: CorePolicy::Auto,
            pinned_core_version: None,
            fingerprint: fp,
            proxy_id: relay_port.map(|_| "proxy-1".to_string()),
            group_name: "default".to_string(),
            tags: Vec::new(),
            notes: String::new(),
            user_data_rel_path: "profiles/prof-camou-1".to_string(),
            last_launched_at: None,
            created_at: now.clone(),
            updated_at: now,
        };
        LaunchContext {
            profile,
            core_dir: PathBuf::from("/cores/camoucat/159.0-beta.48"),
            user_data_dir: PathBuf::from("/data/profiles/prof-camou-1"),
            relay_port,
            debug_port,
            window_class: "camou-prof-prof-camou-1".to_string(),
            start_url: None,
            extra_args: Vec::new(),
        }
    }

    #[test]
    fn normal_launch_omits_remote_debugging_port() {
        let engine = CamoucatEngine;
        let ctx = sample_context(None, None);
        let spec = engine.build_launch_spec(&ctx).expect("build spec");

        assert!(spec.args.contains(&"-profile".to_string()));
        assert!(spec.args.contains(&"-no-remote".to_string()));
        assert!(spec.args.contains(&"-new-instance".to_string()));
        assert!(!spec
            .args
            .iter()
            .any(|arg| arg.contains("remote-debugging-port")));
    }

    #[test]
    fn opt_in_debug_port_is_emitted_when_requested() {
        let engine = CamoucatEngine;
        let ctx = sample_context(Some(9222), None);
        let spec = engine.build_launch_spec(&ctx).expect("build spec");

        let pos = spec
            .args
            .iter()
            .position(|arg| arg == "--remote-debugging-port")
            .expect("flag present");
        assert_eq!(spec.args.get(pos + 1).map(String::as_str), Some("9222"));
    }

    #[test]
    fn proxy_relay_populates_camou_prefs_and_chunks_within_limit() {
        let engine = CamoucatEngine;
        let mut ctx = sample_context(None, Some(34567));
        // Add a large font list so CAMOU_CONFIG spans multiple chunks.
        ctx.profile.fingerprint.fonts = (0..180)
            .map(|i| format!("Custom Unicode Font Family №{i} — Regular"))
            .collect();

        let spec = engine.build_launch_spec(&ctx).expect("build spec");

        let mut cfg_chunks = Vec::new();
        for idx in 1.. {
            let key = format!("CAMOU_CONFIG_{idx}");
            match spec.env.get(&key) {
                Some(val) => {
                    assert!(
                        val.len() <= CAMOU_ENV_CHUNK_BYTES,
                        "{key} exceeded 2048 bytes: {}",
                        val.len()
                    );
                    cfg_chunks.push(val.as_str());
                }
                None => break,
            }
        }
        assert!(cfg_chunks.len() >= 2, "expected multi-chunk CAMOU_CONFIG");
        let reassembled_cfg: Value =
            serde_json::from_str(&cfg_chunks.concat()).expect("valid config json");
        assert_eq!(
            reassembled_cfg["navigator.platform"],
            Value::String("Win32".to_string())
        );

        let mut pref_chunks = Vec::new();
        for idx in 1.. {
            let key = format!("CAMOU_PREFS_{idx}");
            match spec.env.get(&key) {
                Some(val) => {
                    assert!(val.len() <= CAMOU_ENV_CHUNK_BYTES);
                    pref_chunks.push(val.as_str());
                }
                None => break,
            }
        }
        assert!(!pref_chunks.is_empty());
        let reassembled_prefs: Value =
            serde_json::from_str(&pref_chunks.concat()).expect("valid prefs json");
        assert_eq!(reassembled_prefs["network.proxy.type"], Value::from(1));
        assert_eq!(
            reassembled_prefs["network.proxy.socks_remote_dns"],
            Value::Bool(true)
        );
    }

    #[test]
    fn rejects_invalid_camou_pref_types() {
        use crate::error::AppError;

        let engine = CamoucatEngine;
        let mut ctx = sample_context(None, None);
        if let Some(camou) = ctx.profile.fingerprint.camoucat.as_mut() {
            camou
                .prefs
                .insert("bad.float.pref".to_string(), serde_json::json!(1.5));
        }
        let err = engine.build_launch_spec(&ctx).err();
        assert!(matches!(err, Some(AppError::BadRequest(_))));

        // 64-bit integer overflowing 32-bit setIntPref must also be rejected.
        let mut overflow_ctx = sample_context(None, None);
        if let Some(camou) = overflow_ctx.profile.fingerprint.camoucat.as_mut() {
            camou.prefs.insert(
                "test.overflow.int".to_string(),
                serde_json::json!(9_999_999_999i64),
            );
        }
        let overflow_err = engine.build_launch_spec(&overflow_ctx).err();
        assert!(matches!(overflow_err, Some(AppError::BadRequest(_))));
    }

    #[test]
    fn rejects_flag_injection_and_bad_schemes_in_start_url() {
        use crate::error::AppError;

        let engine = CamoucatEngine;
        for bad in [
            "--remote-debugging-port=19222",
            "-profile",
            "javascript:alert(1)",
            "file:///etc/passwd",
        ] {
            let mut ctx = sample_context(None, None);
            ctx.start_url = Some(bad.to_string());
            let err = engine.build_launch_spec(&ctx).err();
            assert!(
                matches!(err, Some(AppError::BadRequest(_))),
                "expected BadRequest for start_url={bad}"
            );
        }

        let mut ok_ctx = sample_context(None, None);
        ok_ctx.start_url = Some("https://example.com/path".to_string());
        let spec = engine.build_launch_spec(&ok_ctx).expect("valid https url");
        assert_eq!(
            spec.args.last().map(String::as_str),
            Some("https://example.com/path")
        );

        let mut blank_ctx = sample_context(None, None);
        blank_ctx.start_url = Some("about:blank".to_string());
        let blank_spec = engine.build_launch_spec(&blank_ctx).expect("about:blank");
        assert_eq!(
            blank_spec.args.last().map(String::as_str),
            Some("about:blank")
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_launch_sets_class_name_and_remotingname_for_wayland_and_x11() {
        let engine = CamoucatEngine;
        let ctx = sample_context(None, None);
        let spec = engine.build_launch_spec(&ctx).expect("build spec");

        let class_idx = spec
            .args
            .iter()
            .position(|a| a == "--class")
            .expect("--class present");
        assert_eq!(
            spec.args.get(class_idx + 1).map(String::as_str),
            Some("camou-prof-prof-camou-1")
        );

        let name_idx = spec
            .args
            .iter()
            .position(|a| a == "--name")
            .expect("--name present");
        assert_eq!(
            spec.args.get(name_idx + 1).map(String::as_str),
            Some("camou-prof-prof-camou-1")
        );

        assert_eq!(
            spec.env.get("MOZ_APP_REMOTINGNAME").map(String::as_str),
            Some("camou-prof-prof-camou-1")
        );
    }

    #[test]
    fn cache_dirs_include_required_firefox_caches() {
        let engine = CamoucatEngine;
        let dirs = engine.cache_exclude_dirs();
        for required in [
            "cache2",
            "startupCache",
            "shader-cache",
            "OfflineCache",
            "thumbnails",
        ] {
            assert!(dirs.contains(&required), "missing cache dir: {required}");
        }
    }
}
