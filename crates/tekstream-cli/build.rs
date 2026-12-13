// Lists every crate linked into tekstream-cli for the target being built (target-filtered cargo
// metadata, never Cargo.lock), so "tekstream-cli diagnose" can prove no network crate is inside.
include!("../tekstream-core/src/linked_names.rs");

fn main() {
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("linked-crates.txt");
    let manifest = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("Cargo.toml");
    let target = std::env::var("TARGET").unwrap();
    println!("cargo:rerun-if-changed=../../Cargo.lock");
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=../tekstream-core/src/linked_names.rs");
    let names = build_linked_names(&manifest, &target, "tekstream-cli");
    std::fs::write(out, names.join("\n")).unwrap();
}
