use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=flowpkg.rc");
    println!("cargo:rerun-if-changed=pkg-removebg-preview.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();

    if target_env == "gnu" {
        let res_obj = out_dir.join("flowpkg_res.o");
        for tool in ["x86_64-w64-mingw32-windres", "windres"] {
            if let Ok(status) = Command::new(tool)
                .args(["flowpkg.rc", "-O", "coff", "-o"])
                .arg(&res_obj)
                .status()
            {
                if status.success() {
                    println!("cargo:rustc-link-arg={}", res_obj.display());
                    return;
                }
            }
        }
    } else if let Some(rc) = find_rc_exe() {
        let res_file = out_dir.join("flowpkg.res");
        if let Ok(status) = Command::new(rc)
            .arg("/nologo")
            .arg("/fo")
            .arg(&res_file)
            .arg("flowpkg.rc")
            .status()
        {
            if status.success() {
                println!("cargo:rustc-link-arg={}", res_file.display());
            }
        }
    }
}

fn find_rc_exe() -> Option<PathBuf> {
    if Command::new("rc.exe").arg("/?").output().is_ok() {
        return Some(PathBuf::from("rc.exe"));
    }
    let pf86 = env::var_os("ProgramFiles(x86)")?;
    let kits_bin = Path::new(&pf86).join("Windows Kits").join("10").join("bin");
    let entries = std::fs::read_dir(kits_bin).ok()?;
    let mut best: Option<PathBuf> = None;
    for entry in entries.flatten() {
        let candidate = entry.path().join("x64").join("rc.exe");
        if candidate.is_file() {
            best = Some(candidate);
        }
    }
    best
}
