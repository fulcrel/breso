fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icons/icon.ico");
    println!("cargo:rerun-if-changed=assets/windows/breso.manifest");
    println!("cargo:rerun-if-changed=assets/windows/breso.rc");

    #[cfg(target_os = "windows")]
    compile_windows_resources();
}

#[cfg(target_os = "windows")]
fn compile_windows_resources() {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    let out_dir = match std::env::var("OUT_DIR") {
        Ok(v) => PathBuf::from(v),
        Err(_) => return,
    };
    let manifest_dir = match std::env::var("CARGO_MANIFEST_DIR") {
        Ok(v) => PathBuf::from(v),
        Err(_) => return,
    };
    let rc_file = manifest_dir.join("assets").join("windows").join("breso.rc");
    if !rc_file.exists() {
        return;
    }

    let res_out = out_dir.join("breso.res");
    let rc_bin = find_windows_rc().unwrap_or_else(|| PathBuf::from("rc.exe"));

    let status = Command::new(&rc_bin)
        .current_dir(&manifest_dir)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res_out)
        .arg(&rc_file)
        .status();

    match status {
        Ok(st) if st.success() && res_out.exists() => {
            println!("cargo:rustc-link-arg-bin=Breso={}", res_out.display());
        }
        _ => {
            println!(
                "cargo:warning=Could not compile Windows icon/manifest resource with {} (continuing without embedded .res)",
                rc_bin.display()
            );
        }
    }
}

#[cfg(target_os = "windows")]
fn find_windows_rc() -> Option<std::path::PathBuf> {
    use std::path::{Path, PathBuf};

    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let cand = dir.join("rc.exe");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }

    let arch = match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        Ok("x86") => "x86",
        _ => "x64",
    };

    let kits_bin = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let entries = std::fs::read_dir(kits_bin).ok()?;
    let mut versions: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    versions.sort();
    for ver in versions.into_iter().rev() {
        let cand = ver.join(arch).join("rc.exe");
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}
