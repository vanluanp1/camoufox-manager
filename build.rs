#![allow(clippy::print_stdout)]

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.ico");

    #[cfg(windows)]
    {
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
            let mut res = winresource::WindowsResource::new();
            res.set_icon("assets/icon.ico");
            res.set("ProductName", "Camoufox Manager");
            res.set("FileDescription", "Dual-Engine Antidetect Profile Manager");
            compile_windows_resource(&res)?;
        }
    }

    Ok(())
}

#[cfg(windows)]
fn compile_windows_resource(
    res: &winresource::WindowsResource,
) -> Result<(), Box<dyn std::error::Error>> {
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let out_dir = std::env::var("OUT_DIR").unwrap_or_default();

    // GNU binutils `windres` invokes `gcc -E` via a shell command line and splits `-I<dir>` /
    // input paths containing spaces. When building on `windows-gnu` inside a path with spaces,
    // compile the generated `.rc` using manifest-relative paths (zero spaces) from `manifest_dir`.
    if target_env == "gnu"
        && (manifest_dir.chars().any(char::is_whitespace)
            || out_dir.chars().any(char::is_whitespace))
    {
        let manifest_path = std::path::PathBuf::from(&manifest_dir);
        let out_path = std::path::PathBuf::from(&out_dir);
        if let Ok(rel_out) = out_path.strip_prefix(&manifest_path) {
            let rel_out_str = rel_out.to_string_lossy();
            if !rel_out_str.chars().any(char::is_whitespace) {
                let rc_abs = out_path.join("main_res.rc");
                let obj_abs = out_path.join("main_res.o");
                res.write_resource_file(&rc_abs)?;

                let rel_rc = rel_out.join("main_res.rc");
                let rel_obj = rel_out.join("main_res.o");
                let target_arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
                let bfd_target: &[&str] = match target_arch.as_str() {
                    "x86_64" => &["--target", "pe-x86-64"],
                    "x86" => &["--target", "pe-i386"],
                    _ => &[],
                };

                let status = std::process::Command::new("windres")
                    .current_dir(&manifest_path)
                    .arg("--use-temp-file")
                    .arg("-I.")
                    .args(bfd_target)
                    .arg(&rel_rc)
                    .arg(&rel_obj)
                    .status()?;
                if !status.success() {
                    return Err("GNU windres failed to compile Windows resource file".into());
                }

                println!("cargo:rustc-link-arg={}", obj_abs.display());
                return Ok(());
            }
        }
    }

    res.compile()?;
    Ok(())
}
