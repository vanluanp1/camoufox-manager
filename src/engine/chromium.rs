use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::engine::{validate_extra_args, validate_start_url};
use crate::error::AppResult;
use crate::models::EngineType;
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

        // Fingerprint-chromium native C++ CLI switches.
        if let Some(chrom) = &fp.chromium {
            args.push(format!("--fingerprint={}", chrom.seed));
            let platform = if chrom.platform.trim().is_empty() {
                fp.os.as_str()
            } else {
                chrom.platform.trim()
            };
            args.push(format!("--fingerprint-platform={platform}"));

            if !chrom.platform_version.trim().is_empty() {
                args.push(format!(
                    "--fingerprint-platform-version={}",
                    chrom.platform_version.trim()
                ));
            }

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

            let lang = if chrom.lang.trim().is_empty() {
                fp.locale.trim()
            } else {
                chrom.lang.trim()
            };
            if !lang.is_empty() {
                args.push(format!("--lang={lang}"));
            }

            if !chrom.accept_lang.trim().is_empty() {
                args.push(format!("--accept-lang={}", chrom.accept_lang.trim()));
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
            if !fp.locale.trim().is_empty() {
                args.push(format!("--lang={}", fp.locale.trim()));
            }
            if !fp.timezone.trim().is_empty() {
                args.push(format!("--timezone={}", fp.timezone.trim()));
            }
        }

        if fp.screen_width > 0 && fp.screen_height > 0 {
            args.push(format!(
                "--window-size={},{}",
                fp.screen_width, fp.screen_height
            ));
        }

        // Local proxy relay + mandatory DNS and WebRTC leak prevention flags.
        if let Some(relay_port) = ctx.relay_port {
            args.push(format!("--proxy-server=http://127.0.0.1:{relay_port}"));
            args.push("--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1".to_string());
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

        Ok(LaunchSpec {
            executable,
            args,
            env: HashMap::new(),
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
        assert!(spec
            .args
            .contains(&"--timezone=America/New_York".to_string()));
        assert!(spec.args.contains(&"--window-size=1920,1080".to_string()));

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
}
