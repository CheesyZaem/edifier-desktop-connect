use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/edifier-icon.ico");
    println!("cargo:rerun-if-changed=assets/edifier-icon.svg");
    println!("cargo:rerun-if-changed=assets/edifier-icon.rgba");
    println!("cargo:rerun-if-changed=assets/edifier-mark.png");
    println!("cargo:rerun-if-changed=tools/generate-icon.ps1");
    println!("cargo:rerun-if-changed=assets/edifier-icon.rc");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let resource =
        PathBuf::from(env::var_os("OUT_DIR").expect("output dir")).join("edifier-icon.res");
    let result = Command::new(find_resource_compiler())
        .current_dir(&manifest_dir)
        .arg("/nologo")
        .arg(format!("/fo{}", resource.display()))
        .arg("assets/edifier-icon.rc")
        .status()
        .expect("Windows SDK rc.exe is required to embed the app icon");

    assert!(result.success(), "failed to compile Windows icon resource");
    println!("cargo:rustc-link-arg-bins={}", resource.display());
}

fn find_resource_compiler() -> PathBuf {
    if let Ok(path) = env::var("WindowsSdkVerBinPath") {
        let candidate = PathBuf::from(path).join("x64/rc.exe");
        if candidate.is_file() {
            return candidate;
        }
    }

    let sdk_root = env::var_os("ProgramFiles(x86)")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"))
        .join("Windows Kits/10/bin");
    let architecture = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("arm64") => "arm64",
        Ok("x86") => "x86",
        _ => "x64",
    };

    let mut versions: Vec<_> = std::fs::read_dir(sdk_root)
        .expect("Windows SDK bin directory is required")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    versions.sort();
    versions.reverse();

    versions
        .into_iter()
        .map(|version| version.join(architecture).join("rc.exe"))
        .find(|path| path.is_file())
        .expect("Windows SDK rc.exe is required to embed the app icon")
}
