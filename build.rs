use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=icon.rc");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");

    let Ok(target) = env::var("TARGET") else {
        return;
    };
    if !target.contains("windows") {
        return;
    }
    let Ok(out_dir) = env::var("OUT_DIR") else {
        return;
    };
    let manifest_dir =
        env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".to_string());
    let rc_file = Path::new(&manifest_dir).join("icon.rc");
    let out_dir = PathBuf::from(out_dir);

    if target.contains("windows-gnu") {
        // GNU: windres genera el objeto COFF con la sección .rsrc y se lo
        // pasamos al linker solo para el binario principal. (No usamos el
        // crate embed-resource: a esta versión de windres le pasa `-C`,
        // opción que GNU windres no acepta y la compilación falla.)
        let obj = out_dir.join("rustyclipper-icon.o");
        let windres = env::var("WINDRES").unwrap_or_else(|_| "windres".to_string());
        let status = Command::new(&windres)
            .arg(format!("--input={}", rc_file.display()))
            .arg(format!("--output={}", obj.display()))
            .args(["--output-format=coff", "--target=pe-x86-64", "-c", "65001"])
            .status();
        match status {
            Ok(s) if s.success() => {
                println!("cargo:rustc-link-arg-bin=RustyClipper={}", obj.display());
            }
            Ok(s) => {
                println!("cargo:warning=windres termino con estado {s}; icono no incrustado");
            }
            Err(e) => {
                println!("cargo:warning=No se pudo ejecutar windres ({windres}): {e}");
            }
        }
    } else if target.contains("windows-msvc") {
        // MSVC: rc.exe genera el .res y se lo pasamos al linker.
        let res = out_dir.join("rustyclipper-icon.res");
        let rc_exe = env::var("RC").unwrap_or_else(|_| "rc.exe".to_string());
        let status = Command::new(&rc_exe)
            .arg(format!("/fo{}", res.display()))
            .arg(&rc_file)
            .status();
        match status {
            Ok(s) if s.success() => {
                println!("cargo:rustc-link-arg-bin=RustyClipper={}", res.display());
            }
            Ok(s) => {
                println!("cargo:warning=rc.exe termino con estado {s}; icono no incrustado");
            }
            Err(e) => {
                println!("cargo:warning=No se pudo ejecutar rc.exe ({rc_exe}): {e}");
            }
        }
    }
}
