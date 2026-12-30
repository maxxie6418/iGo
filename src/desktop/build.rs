//! Embed the V2 application icon without adding a runtime file or Cargo dependency.
use std::{env, fs, path::PathBuf, process::Command};

fn resource_compiler() -> PathBuf {
    for name in [
        "RC",
        "WindowsSdkVerBinPath",
        "WindowsSdkDir",
        "ProgramFiles(x86)",
    ] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    if let Some(rc) = env::var_os("RC").filter(|rc| !rc.is_empty()) {
        return rc.into();
    }
    let arch = match env::consts::ARCH {
        "aarch64" => "arm64",
        "x86" => "x86",
        _ => "x64",
    };
    let compiler = |bin: PathBuf| bin.join(arch).join("rc.exe");
    if let Some(bin) = env::var_os("WindowsSdkVerBinPath") {
        let rc = compiler(bin.into());
        if rc.is_file() {
            return rc;
        }
    }
    // Cargo launched outside a VS developer shell often has no SDK on PATH.
    let sdk = env::var_os("WindowsSdkDir").map(PathBuf::from).or_else(|| {
        env::var_os("ProgramFiles(x86)").map(|dir| PathBuf::from(dir).join("Windows Kits/10"))
    });
    if let Some(root) = sdk
        && let Ok(versions) = fs::read_dir(root.join("bin"))
    {
        let latest = versions
            .flatten()
            .filter_map(|entry| {
                let version = entry
                    .file_name()
                    .to_str()?
                    .split('.')
                    .map(str::parse::<u32>)
                    .collect::<Result<Vec<_>, _>>()
                    .ok()?;
                let rc = compiler(entry.path());
                rc.is_file().then_some((version, rc))
            })
            .max();
        if let Some((_, rc)) = latest {
            return rc;
        }
    }
    "rc.exe".into()
}

fn main() {
    println!("cargo:rerun-if-env-changed=IGO_BUNDLED_INDEXER");
    let payload = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("igo-indexer.bin");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && let Some(exe) = env::var_os("IGO_BUNDLED_INDEXER")
    {
        let exe = PathBuf::from(exe);
        assert!(exe.is_absolute() && exe.file_name().is_some_and(|n| n == "igo-indexer.exe"));
        println!("cargo:rerun-if-changed={}", exe.display());
        fs::copy(exe, payload).unwrap();
    } else {
        fs::write(payload, []).unwrap();
    }
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-changed=assets/iGo.manifest");
    println!("cargo:rerun-if-changed=assets/iGo.ico");
    println!("cargo:rerun-if-changed=assets/iGo.rc");
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("iGo.res");
    let rc = resource_compiler();
    let status = Command::new(&rc)
        .current_dir("assets")
        .args(["/nologo", "/fo"])
        .arg(&output)
        .arg("iGo.rc")
        .status()
        .unwrap_or_else(|err| {
            panic!(
                "Run {}: {err}. Install the Windows SDK or set RC.",
                rc.display()
            )
        });
    assert!(status.success(), "Cannot compile iGo.rc: {status}");
    // The integration runner renames the binary and the UI tests also own
    // native windows. Link the same resources into every desktop executable.
    println!("cargo:rustc-link-arg={}", output.display());
}
