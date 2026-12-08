//! Embute o ícone do programa no executável (Windows), com o `windres` do
//! compilador C. Sem `windres`, a compilação segue e o executável fica sem ícone.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    let ico = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../assets/vfsa.ico");
    println!("cargo:rerun-if-changed={}", ico.display());
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let (rc, obj) = (out.join("icone.rc"), out.join("icone.o"));
    let caminho = ico.display().to_string().replace('\\', "/");
    if std::fs::write(&rc, format!("1 ICON \"{caminho}\"\n")).is_err() {
        return;
    }
    match Command::new("windres").arg(&rc).arg("-O").arg("coff").arg("-o").arg(&obj).status() {
        Ok(s) if s.success() => println!("cargo:rustc-link-arg-bins={}", obj.display()),
        _ => println!("cargo:warning=windres indisponível: o executável ficará sem ícone"),
    }
}
