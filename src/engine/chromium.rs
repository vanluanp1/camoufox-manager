use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::engine::{validate_extra_args, validate_start_url};
use crate::error::AppResult;
use crate::models::{EngineType, OsTarget};
use crate::{BrowserEngine, LaunchContext, LaunchSpec};

/// Chromium cache directories safely excluded during backup when `exclude_cache == true`.
pub const CHROMIUM_CACHE_DIRS: &[&str] = &[
    "Cache",
    "Code Cache",
    "GPUCache",
    "GrShaderCache",
    "ShaderCache",
    "Default/Cache",
    "Default/Code Cache",
    "Default/GPUCache",
    "Default/Service Worker/CacheStorage",
    "Default/Service Worker/ScriptCache",
    "Default/DawnCache",
    "Default/DawnGraphiteCache",
    "Default/DawnWebGPUCache",
    "GraphiteDawnCache",
    "Crashpad",
    "BrowserMetrics",
];

/// Browser engine implementation for `adryfish/fingerprint-chromium`.
#[derive(Debug, Default, Clone, Copy)]
pub struct ChromiumEngine;

impl ChromiumEngine {
    /// Directories inside a Chromium profile folder safe to exclude from backups.
    pub fn cache_dirs(&self) -> &'static [&'static str] {
        CHROMIUM_CACHE_DIRS
    }
}

impl BrowserEngine for ChromiumEngine {
    fn engine_type(&self) -> EngineType {
        EngineType::Chromium
    }

    fn binary_path(&self, core_dir: &Path) -> PathBuf {
        if core_dir.is_file() {
            return core_dir.to_path_buf();
        }

        #[cfg(windows)]
        let candidates: &[&str] = &["chrome.exe", "chromium.exe"];

        #[cfg(not(windows))]
        let candidates: &[&str] = &["chrome", "chromium", "chromium-browser", "google-chrome"];

        for name in candidates {
            let direct = core_dir.join(name);
            if direct.is_file() {
                return direct;
            }
        }

        // Handle common archive top-level directories (e.g. `chrome-linux/`, `chrome-win64/`, etc.).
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
                        for app_bin in [
                            "Contents/MacOS/Chromium",
                            "Contents/MacOS/Google Chrome",
                            "Contents/MacOS/Chrome",
                        ] {
                            let candidate = path.join(app_bin);
                            if candidate.is_file() {
                                return candidate;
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
        let fp = &ctx.profile.fingerprint;

        let mut args = vec![
            format!("--user-data-dir={}", ctx.user_data_dir.to_string_lossy()),
            "--no-first-run".to_string(),
            "--no-default-browser-check".to_string(),
        ];

        #[cfg(target_os = "linux")]
        if !ctx.window_class.trim().is_empty() {
            args.push(format!("--class={}", ctx.window_class));
        }

        let mut effective_lang = String::new();

        // Fingerprint-chromium native C++ CLI switches.
        if let Some(chrom) = &fp.chromium {
            args.push(format!("--fingerprint={}", chrom.seed));
            let platform = if chrom.platform.trim().is_empty() {
                fp.os.as_str()
            } else {
                chrom.platform.trim()
            };
            args.push(format!("--fingerprint-platform={platform}"));

            let plat_ver = if chrom.platform_version.trim().is_empty() {
                default_platform_version(fp.os)
            } else {
                chrom.platform_version.trim()
            };
            args.push(format!("--fingerprint-platform-version={plat_ver}"));

            let brand = if chrom.brand.trim().is_empty() {
                "Chrome"
            } else {
                chrom.brand.trim()
            };
            args.push(format!("--fingerprint-brand={brand}"));

            if !chrom.brand_version.trim().is_empty() {
                args.push(format!(
                    "--fingerprint-brand-version={}",
                    chrom.brand_version.trim()
                ));
            }

            let hw = if chrom.hardware_concurrency > 0 {
                chrom.hardware_concurrency
            } else {
                fp.hardware_concurrency.max(2)
            };
            args.push(format!("--fingerprint-hardware-concurrency={hw}"));

            if fp.device_memory > 0 {
                args.push(format!("--fingerprint-memory={}", fp.device_memory));
            }

            let lang = if chrom.lang.trim().is_empty() {
                fp.locale.trim()
            } else {
                chrom.lang.trim()
            };
            if !lang.is_empty() {
                effective_lang = lang.to_string();
                args.push(format!("--lang={lang}"));
            }

            let accept_lang = {
                let cleaned = sanitize_chromium_accept_lang(&chrom.accept_lang);
                if !cleaned.is_empty() {
                    cleaned
                } else {
                    let from_langs = sanitize_chromium_accept_lang(&fp.languages.join(","));
                    if !from_langs.is_empty() {
                        from_langs
                    } else {
                        sanitize_chromium_accept_lang(lang)
                    }
                }
            };
            if !accept_lang.is_empty() {
                args.push(format!("--accept-lang={accept_lang}"));
            }

            let tz = if chrom.timezone.trim().is_empty() {
                fp.timezone.trim()
            } else {
                chrom.timezone.trim()
            };
            if !tz.is_empty() {
                args.push(format!("--timezone={tz}"));
            }

            validate_extra_args(&chrom.extra_args, ctx.debug_port.is_some())?;
            for extra in &chrom.extra_args {
                if !extra.trim().is_empty() {
                    args.push(extra.clone());
                }
            }
        } else {
            // Fallback when a profile has only unified FingerprintConfig fields populated.
            args.push(format!(
                "--fingerprint={}",
                deterministic_seed(&ctx.profile.id)
            ));
            args.push(format!("--fingerprint-platform={}", fp.os.as_str()));
            args.push(format!(
                "--fingerprint-platform-version={}",
                default_platform_version(fp.os)
            ));
            args.push("--fingerprint-brand=Chrome".to_string());
            if fp.browser_major_version > 0 {
                args.push(format!(
                    "--fingerprint-brand-version={}.0.0.0",
                    fp.browser_major_version
                ));
            }
            args.push(format!(
                "--fingerprint-hardware-concurrency={}",
                fp.hardware_concurrency.max(2)
            ));
            if fp.device_memory > 0 {
                args.push(format!("--fingerprint-memory={}", fp.device_memory));
            }
            if !fp.locale.trim().is_empty() {
                effective_lang = fp.locale.trim().to_string();
                args.push(format!("--lang={effective_lang}"));
            }
            let accept_lang = {
                let from_langs = sanitize_chromium_accept_lang(&fp.languages.join(","));
                if !from_langs.is_empty() {
                    from_langs
                } else {
                    sanitize_chromium_accept_lang(&effective_lang)
                }
            };
            if !accept_lang.is_empty() {
                args.push(format!("--accept-lang={accept_lang}"));
            }
            if !fp.timezone.trim().is_empty() {
                args.push(format!("--timezone={}", fp.timezone.trim()));
            }
        }

        // Clamp initial window size so window.outerWidth/outerHeight never exceed host/spoofed screen.
        let avail_w = if fp.avail_width > 0 {
            fp.avail_width
        } else {
            fp.screen_width
        };
        let avail_h = if fp.avail_height > 0 {
            fp.avail_height
        } else {
            fp.screen_height
        };
        if avail_w > 0 && avail_h > 0 {
            let win_w = avail_w.min(1280);
            let win_h = avail_h.min(720);
            args.push(format!("--window-size={win_w},{win_h}"));
        }

        // Local proxy relay + mandatory DNS and WebRTC leak prevention flags.
        // Emit both `--webrtc-ip-handling-policy` (Chromium 150+) and legacy
        // `--force-webrtc-ip-handling-policy` (Chromium 132-149) for full version coverage.
        if let Some(relay_port) = ctx.relay_port {
            args.push(format!("--proxy-server=http://127.0.0.1:{relay_port}"));
            args.push("--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1".to_string());
            args.push("--webrtc-ip-handling-policy=disable_non_proxied_udp".to_string());
            args.push("--force-webrtc-ip-handling-policy=disable_non_proxied_udp".to_string());
        }

        // Opt-in debugging ONLY (ADR-0002): never open CDP port unless explicitly requested.
        if let Some(debug_port) = ctx.debug_port {
            args.push(format!("--remote-debugging-port={debug_port}"));
            args.push("--remote-debugging-address=127.0.0.1".to_string());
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

        let env = {
            #[cfg(target_os = "linux")]
            {
                let mut map = HashMap::new();
                if let Some(posix_locale) = bcp47_to_posix_utf8(&effective_lang) {
                    // Sync ICU/Intl locale on Linux so Intl.DateTimeFormat / NumberFormat / Date().toString()
                    // match `--lang` instead of leaking host LANG / LC_TIME.
                    map.insert("LANG".to_string(), posix_locale.clone());
                    map.insert("LC_ALL".to_string(), posix_locale);
                }
                map
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = effective_lang;
                HashMap::new()
            }
        };

        Ok(LaunchSpec {
            executable,
            args,
            env,
            working_dir,
        })
    }

    fn cache_exclude_dirs(&self) -> &'static [&'static str] {
        CHROMIUM_CACHE_DIRS
    }
}

fn deterministic_seed(profile_id: &str) -> u32 {
    let mut hash: u32 = 2_166_136_261;
    for byte in profile_id.as_bytes() {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(16_777_619);
    }
    hash.max(1)
}

fn default_platform_version(os: OsTarget) -> &'static str {
    match os {
        OsTarget::Windows => "15.0.0",
        OsTarget::Macos => "14.5.0",
        OsTarget::Linux => "6.8.0",
    }
}

/// Strip HTTP quality weights (`;q=0.9`) from `--accept-lang` values because Chromium expects
/// plain comma-separated BCP47 language tags and automatically assigns `q=` weights itself.
fn sanitize_chromium_accept_lang(raw: &str) -> String {
    let mut seen: Vec<String> = Vec::new();
    for item in raw.split(',') {
        let code = item.split(';').next().unwrap_or("").trim();
        if code.is_empty() {
            continue;
        }
        if !seen.iter().any(|s| s.eq_ignore_ascii_case(code)) {
            seen.push(code.to_string());
        }
    }
    seen.join(",")
}

#[cfg(target_os = "linux")]
fn bcp47_to_posix_utf8(lang: &str) -> Option<String> {
    let base = lang
        .trim()
        .split('.')
        .next()
        .unwrap_or("")
        .split('@')
        .next()
        .unwrap_or("")
        .trim();
    if base.is_empty() {
        return None;
    }
    let normalized = base.replace('-', "_");
    if !normalized
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return None;
    }
    Some(format!("{normalized}.UTF-8"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{now_rfc3339, CorePolicy, FingerprintConfig, OsTarget, Profile};

    fn sample_context(debug_port: Option<u16>, relay_port: Option<u16>) -> LaunchContext {
        let now = now_rfc3339();
        let fp = FingerprintConfig::baseline(EngineType::Chromium, OsTarget::Windows);
        let profile = Profile {
            id: "prof-chrom-1".to_string(),
            name: "Chromium Test".to_string(),
            engine: EngineType::Chromium,
            os_target: OsTarget::Windows,
            core_policy: CorePolicy::Auto,
            pinned_core_version: None,
            fingerprint: fp,
            proxy_id: relay_port.map(|_| "proxy-1".to_string()),
            group_name: "default".to_string(),
            tags: Vec::new(),
            notes: String::new(),
            user_data_rel_path: "profiles/prof-chrom-1".to_string(),
            last_launched_at: None,
            created_at: now.clone(),
            updated_at: now,
        };
        LaunchContext {
            profile,
            core_dir: PathBuf::from("/cores/chromium/136.0.7103.48"),
            user_data_dir: PathBuf::from("/data/profiles/prof-chrom-1"),
            relay_port,
            debug_port,
            window_class: "camou-prof-prof-chrom-1".to_string(),
            start_url: None,
            extra_args: Vec::new(),
        }
    }

    #[test]
    fn normal_launch_omits_remote_debugging_flags() {
        let engine = ChromiumEngine;
        let ctx = sample_context(None, None);
        let spec = engine.build_launch_spec(&ctx).expect("build spec");

        assert!(spec
            .args
            .contains(&"--user-data-dir=/data/profiles/prof-chrom-1".to_string()));
        assert!(spec.args.contains(&"--no-first-run".to_string()));
        assert!(spec
            .args
            .contains(&"--no-default-browser-check".to_string()));
        assert!(spec.args.contains(&"--fingerprint=100001".to_string()));
        assert!(spec
            .args
            .contains(&"--fingerprint-platform=windows".to_string()));
        assert!(spec
            .args
            .contains(&"--fingerprint-brand=Chrome".to_string()));
        assert!(spec
            .args
            .contains(&"--fingerprint-hardware-concurrency=8".to_string()));
        assert!(spec.args.contains(&"--lang=en-US".to_string()));
        assert!(spec.args.contains(&"--accept-lang=en-US,en".to_string()));
        assert!(!spec.args.iter().any(|a| a.contains(";q=")));
        assert!(spec.args.contains(&"--fingerprint-memory=8".to_string()));
        assert!(spec
            .args
            .contains(&"--timezone=America/New_York".to_string()));
        assert!(spec.args.contains(&"--window-size=1280,720".to_string()));

        #[cfg(target_os = "linux")]
        {
            assert_eq!(
                spec.env.get("LANG").map(String::as_str),
                Some("en_US.UTF-8")
            );
            assert_eq!(
                spec.env.get("LC_ALL").map(String::as_str),
                Some("en_US.UTF-8")
            );
        }

        assert!(!spec.args.iter().any(|arg| arg.contains("remote-debugging")));
        assert!(!spec.args.iter().any(|arg| arg.contains("proxy-server")));
    }

    #[test]
    fn opt_in_debug_port_emits_loopback_cdp_flags() {
        let engine = ChromiumEngine;
        let ctx = sample_context(Some(9333), None);
        let spec = engine.build_launch_spec(&ctx).expect("build spec");

        assert!(spec
            .args
            .contains(&"--remote-debugging-port=9333".to_string()));
        assert!(spec
            .args
            .contains(&"--remote-debugging-address=127.0.0.1".to_string()));
    }

    #[test]
    fn proxy_relay_adds_proxy_dns_block_and_webrtc_flags() {
        let engine = ChromiumEngine;
        let ctx = sample_context(None, Some(41234));
        let spec = engine.build_launch_spec(&ctx).expect("build spec");

        assert!(spec
            .args
            .contains(&"--proxy-server=http://127.0.0.1:41234".to_string()));
        assert!(spec
            .args
            .contains(&"--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1".to_string()));
        assert!(spec
            .args
            .contains(&"--webrtc-ip-handling-policy=disable_non_proxied_udp".to_string()));
        assert!(spec
            .args
            .contains(&"--force-webrtc-ip-handling-policy=disable_non_proxied_udp".to_string()));
    }

    #[test]
    fn cache_dirs_include_required_chromium_caches() {
        let engine = ChromiumEngine;
        let dirs = engine.cache_exclude_dirs();
        for required in [
            "Cache",
            "Code Cache",
            "GPUCache",
            "GrShaderCache",
            "ShaderCache",
            "Default/Cache",
            "Default/Code Cache",
            "Default/GPUCache",
            "Default/Service Worker/CacheStorage",
        ] {
            assert!(dirs.contains(&required), "missing cache dir: {required}");
        }
    }

    #[test]
    fn rejects_flag_injection_and_bad_schemes_in_start_url() {
        use crate::error::AppError;

        let engine = ChromiumEngine;
        for bad in [
            "--remote-debugging-port=19222",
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
        ok_ctx.start_url = Some("https://browserscan.net/".to_string());
        let spec = engine.build_launch_spec(&ok_ctx).expect("valid url");
        assert_eq!(
            spec.args.last().map(String::as_str),
            Some("https://browserscan.net/")
        );
    }

    #[test]
    fn stored_chromium_extra_args_cannot_bypass_adr0002_or_isolation() {
        use crate::error::AppError;

        let engine = ChromiumEngine;
        for bad_flag in [
            "--remote-debugging-port=19222",
            "--remote-debugging-address=0.0.0.0",
            "--user-data-dir=/tmp/hijack",
            "--no-proxy-server",
            "--proxy-server=http://1.2.3.4:8080",
            "--host-resolver-rules=MAP * 1.2.3.4",
            "--webrtc-ip-handling-policy=default",
            "--disable-non-proxied-udp",
        ] {
            let mut ctx = sample_context(None, Some(41234));
            ctx.profile
                .fingerprint
                .chromium
                .as_mut()
                .expect("chromium fp")
                .extra_args = vec![bad_flag.to_string()];
            let err = engine.build_launch_spec(&ctx).err();
            assert!(
                matches!(err, Some(AppError::BadRequest(_))),
                "stored chrom.extra_args={bad_flag} must be rejected"
            );
        }
    }

    #[test]
    fn sanitizes_legacy_accept_lang_clamps_window_and_syncs_linux_locale() {
        let engine = ChromiumEngine;
        let mut ctx = sample_context(None, None);
        ctx.profile.fingerprint.screen_width = 2560;
        ctx.profile.fingerprint.screen_height = 1440;
        ctx.profile.fingerprint.avail_width = 2560;
        ctx.profile.fingerprint.avail_height = 1400;
        ctx.profile.fingerprint.device_memory = 16;
        if let Some(chrom) = ctx.profile.fingerprint.chromium.as_mut() {
            chrom.lang = "en-GB".to_string();
            chrom.accept_lang = "en-GB,en;q=0.9,en-US;q=0.8".to_string();
        }

        let spec = engine.build_launch_spec(&ctx).expect("build spec");
        assert!(spec
            .args
            .contains(&"--accept-lang=en-GB,en,en-US".to_string()));
        assert!(spec.args.contains(&"--window-size=1280,720".to_string()));
        assert!(spec.args.contains(&"--fingerprint-memory=16".to_string()));
        #[cfg(target_os = "linux")]
        {
            assert_eq!(
                spec.env.get("LANG").map(String::as_str),
                Some("en_GB.UTF-8")
            );
            assert_eq!(
                spec.env.get("LC_ALL").map(String::as_str),
                Some("en_GB.UTF-8")
            );
        }

        // Fallback branch (`chromium: None`) must still emit platform-version, memory, and accept-lang.
        let mut fallback_ctx = sample_context(None, None);
        fallback_ctx.profile.fingerprint.chromium = None;
        fallback_ctx.profile.fingerprint.avail_width = 1024;
        fallback_ctx.profile.fingerprint.avail_height = 600;
        fallback_ctx.profile.fingerprint.languages = vec!["de-DE".to_string(), "de".to_string()];
        let fb_spec = engine
            .build_launch_spec(&fallback_ctx)
            .expect("fallback spec");
        assert!(fb_spec
            .args
            .contains(&"--fingerprint-platform-version=15.0.0".to_string()));
        assert!(fb_spec.args.contains(&"--accept-lang=de-DE,de".to_string()));
        assert!(fb_spec.args.contains(&"--fingerprint-memory=8".to_string()));
        assert!(fb_spec.args.contains(&"--window-size=1024,600".to_string()));
    }
}
