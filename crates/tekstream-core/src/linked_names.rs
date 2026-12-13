// Shared by crates/tekstream-cli/build.rs, src-tauri/build.rs (through include!) and by the
// tekstream-core library itself (pub mod linked_names), so the tests run the exact code the
// builds use. Plain comments only: this file is pasted into build scripts.
//
// It reads "cargo metadata --format-version 1 --filter-platform <target-triple>" JSON and lists
// the crates that are normal (runtime) dependencies of one root package ON THAT TARGET. It never
// reads Cargo.lock: the lock file lists every platform's crates (Android HTTP clients, macOS-only
// crates and so on), which made the old TekWave offline check report crates that are not built.

/// Crates that would let TekStream phone home, ship telemetry, or pull an HTTP stack.
/// (TekStream's only network traffic is the user's own RTMP stream, made by FFmpeg.)
pub const FORBIDDEN_CRATES: [&str; 22] = [
    "reqwest", "hyper", "hyper-util", "ureq", "surf", "curl", "curl-sys", "isahc", "attohttpc", "minreq", "ehttp",
    "tokio-tungstenite", "tungstenite", "sentry", "posthog-rs", "opentelemetry", "tauri-plugin-http", "tauri-plugin-shell",
    "tauri-plugin-updater", "tauri-plugin-websocket", "tauri-plugin-upload", "asio-sys",
];

/// The forbidden names found in a linked-crate list (empty when clean).
pub fn forbidden_in(names: &[String]) -> Vec<String> {
    names.iter().filter(|n| FORBIDDEN_CRATES.contains(&n.as_str())).cloned().collect()
}

/// Sorted crate names linked into root_name, from target-filtered cargo metadata JSON.
pub fn linked_names(json: &[u8], root_name: &str) -> Result<Vec<String>, String> {
    use std::collections::{HashMap, HashSet};
    let v: serde_json::Value = serde_json::from_slice(json).map_err(|e| format!("cargo metadata output is not JSON: {e}"))?;
    let packages = v["packages"].as_array().ok_or("cargo metadata output has no packages")?;
    let names: HashMap<&str, &str> = packages.iter().filter_map(|p| Some((p["id"].as_str()?, p["name"].as_str()?))).collect();
    let root = names
        .iter()
        .find(|(_, n)| **n == root_name)
        .map(|(id, _)| *id)
        .ok_or_else(|| format!("package {root_name} not found in cargo metadata output"))?;
    let node_list = v["resolve"]["nodes"].as_array().ok_or("cargo metadata output has no resolved dependency graph")?;
    let nodes: HashMap<&str, &serde_json::Value> = node_list.iter().filter_map(|n| Some((n["id"].as_str()?, n))).collect();
    let mut seen: HashSet<&str> = HashSet::new();
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        // --filter-platform drops nodes and edges that are not built for the target.
        let Some(node) = nodes.get(id) else { continue };
        let Some(deps) = node["deps"].as_array() else { continue };
        for d in deps {
            // dep_kinds kind = null is a normal dependency; "dev" and "build" are not linked.
            let normal = d["dep_kinds"].as_array().is_some_and(|ks| ks.iter().any(|k| k["kind"].is_null()));
            if normal {
                if let Some(p) = d["pkg"].as_str() {
                    stack.push(p);
                }
            }
        }
    }
    let mut out: Vec<String> = seen.iter().filter_map(|id| names.get(id).map(|n| n.to_string())).collect();
    out.sort();
    out.dedup();
    if out.len() < 2 {
        return Err(format!("no dependencies found for {root_name}"));
    }
    Ok(out)
}

/// Runs cargo metadata for manifest, filtered to target (offline first, then online).
#[allow(dead_code)]
pub fn metadata_linked_names(manifest: &std::path::Path, target: &str, root_name: &str) -> Result<Vec<String>, String> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let mut errors = Vec::new();
    for offline in [true, false] {
        let mut cmd = std::process::Command::new(&cargo);
        cmd.args(["metadata", "--format-version", "1", "--filter-platform", target, "--manifest-path"]).arg(manifest);
        if offline {
            cmd.arg("--offline");
        }
        cmd.env_remove("CARGO_MAKEFLAGS");
        cmd.env_remove("MAKEFLAGS");
        match cmd.output() {
            Ok(o) if o.status.success() => match linked_names(&o.stdout, root_name) {
                Ok(names) => return Ok(names),
                Err(e) => errors.push(format!("cargo metadata (offline={offline}) ran but {e}")),
            },
            Ok(o) => errors.push(format!("cargo metadata (offline={offline}) exited with {}: {}", o.status, String::from_utf8_lossy(&o.stderr).trim())),
            Err(e) => errors.push(format!("could not start {cargo} metadata (offline={offline}): {e}")),
        }
    }
    Err(errors.join(" | "))
}

/// For build scripts. TEKSTREAM_METADATA_JSON may point at a saved
/// "cargo metadata --format-version 1 --filter-platform <target>" file made by CI for this same
/// target (TEKSTREAM_METADATA_TARGET); otherwise cargo metadata is run here. Panics with the
/// reason rather than guessing from Cargo.lock.
#[allow(dead_code)]
pub fn build_linked_names(manifest: &std::path::Path, target: &str, root_name: &str) -> Vec<String> {
    println!("cargo:rerun-if-env-changed=TEKSTREAM_METADATA_JSON");
    println!("cargo:rerun-if-env-changed=TEKSTREAM_METADATA_TARGET");
    if let Ok(path) = std::env::var("TEKSTREAM_METADATA_JSON") {
        if !path.is_empty() {
            println!("cargo:rerun-if-changed={path}");
            let saved_target = std::env::var("TEKSTREAM_METADATA_TARGET").unwrap_or_default();
            if saved_target == target {
                match std::fs::read(&path).map_err(|e| format!("cannot read {path}: {e}")).and_then(|j| linked_names(&j, root_name)) {
                    Ok(names) => return names,
                    Err(e) => println!("cargo:warning=saved metadata {path} unusable: {e}; running cargo metadata instead"),
                }
            } else {
                println!("cargo:warning=saved metadata is for '{saved_target}', this build is '{target}'; running cargo metadata instead");
            }
        }
    }
    match metadata_linked_names(manifest, target, root_name) {
        Ok(names) => names,
        Err(e) => panic!("cannot list the crates linked into {root_name} for {target}: {e}"),
    }
}
