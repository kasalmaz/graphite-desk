use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn find_windres() -> Option<PathBuf> {
    if let Ok(profile) = env::var("USERPROFILE") {
        let local_wr = Path::new(&profile)
            .join(".local")
            .join("llvm-mingw")
            .join("bin")
            .join("windres.exe");
        if local_wr.is_file() {
            return Some(local_wr);
        }
    }
    for name in ["windres.exe", "x86_64-w64-mingw32-windres.exe"] {
        if Command::new(name).arg("--version").output().is_ok() {
            return Some(PathBuf::from(name));
        }
    }
    None
}

fn main() {
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=app.manifest");

    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let manifest_abs = env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("app.manifest");
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
            manifest_abs.display()
        );
        println!("cargo:rustc-link-arg-bins=/MANIFESTUAC:NO");
        return;
    }

    let out_dir = match env::var("OUT_DIR") {
        Ok(d) => PathBuf::from(d),
        Err(_) => return,
    };
    let obj_path = out_dir.join("app_res.o");

    if let Some(windres) = find_windres() {
        let status = Command::new(windres)
            .args(["app.rc", "-O", "coff", "-o"])
            .arg(&obj_path)
            .status();
        match status {
            Ok(st) if st.success() => {
                println!("cargo:rustc-link-arg-bins={}", obj_path.display());
            }
            _ => {
                println!("cargo:warning=windres failed to compile app.rc, continuing without embedded manifest");
            }
        }
    } else {
        println!("cargo:warning=windres not found, continuing without embedded manifest");
    }
}
