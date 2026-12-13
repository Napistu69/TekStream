//! Build script: Tauri's own setup, plus the list of every crate linked into the app for THIS
//! target (target-filtered cargo metadata, never Cargo.lock), so "TekStream --diagnose" can prove
//! no network, telemetry or GPL crate is compiled in. The logic is shared with tekstream-cli.
include!("../crates/tekstream-core/src/linked_names.rs");

fn main() {
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("linked-crates.txt");
    let manifest = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("Cargo.toml");
    let target = std::env::var("TARGET").unwrap();
    println!("cargo:rerun-if-changed=../Cargo.lock");
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=../crates/tekstream-core/src/linked_names.rs");
    let names = build_linked_names(&manifest, &target, "tekstream");
    std::fs::write(out, names.join("\n")).unwrap();
    tauri_build::build()
}
