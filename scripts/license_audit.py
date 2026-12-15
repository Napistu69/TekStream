#!/usr/bin/env python3
"""License audit for TekStream.

Every npm package and every Rust crate is checked. The rules:
  * Shipped in the app: only MIT, Apache-2.0, BSD, ISC, Zlib or Unicode licences
    (when a package offers a choice, the most permissive choice is used),
    No MPL-2.0 code may ship: option-ext is replaced by patches/option-ext (MIT); Tauri's MPL HTML crates run only at compile time.
  * Anywhere (shipped, build or dev tools): no GPL, AGPL, LGPL, SSPL, no proprietary,
    no unknown licence.
"Shipped" npm packages are the ones Vite actually bundled into the app
(dist/bundled-packages.json, written by vite.config.ts), so run "npm run build" first.
Without that file every non-dev npm package counts as shipped (stricter).
TekStream extras:
  * Refuses GPL/AGPL/LGPL image stacks outright by name (libvips/sharp, ImageMagick, GraphicsMagick,
    GIMP, tldraw, libheif, x265, FFmpeg, LibRaw/dcraw) and the real node-canvas package (LGPL Cairo
    binaries): "canvas" must be the local empty stub in scripts/no-canvas.
  * Refuses any network or telemetry crate/package in the shipped app (strict offline).
Writes docs/license-audit.txt and THIRD_PARTY_NOTICES.md (every shipped package).
Exit 0 = clean, 1 = problem.
Usage: python3 scripts/license_audit.py
"""
import json
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
OURS = {"tekstream", "tekstream-core", "tekstream-cli"}
ROOT_PKG = "tekstream"
FENCE = chr(96) * 3
# Copyleft image stacks that must never be pulled in, by exact name or name prefix.
FORBIDDEN_EXACT = {"sharp", "canvas-prebuilt", "node-canvas", "tldraw", "gm", "imagemagick", "magick-wasm", "wasm-vips", "ffmpeg", "dcraw", "asio-sys", "jack", "jack-sys", "midir", "lame-sys", "fdk-aac-sys", "ffmpeg-sys-next", "ffmpeg-next"}
FORBIDDEN_PREFIX = ("libvips", "vips", "magick", "imagemagick", "graphicsmagick", "gimp", "@tldraw", "libheif", "x265", "ffmpeg", "libraw", "@img/sharp", "@imagemagick")
# Network or telemetry code that must never ship inside the app.
NETWORK = {"reqwest", "hyper", "ureq", "isahc", "curl", "curl-sys", "attohttpc", "surf", "tauri-plugin-http", "tauri-plugin-updater",
           "tauri-plugin-shell", "tauri-plugin-websocket", "tauri-plugin-upload", "sentry", "sentry-core", "posthog-rs", "axios", "@sentry/browser", "posthog-js"}
ALLOWED = {
    "MIT", "MIT-0", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "0BSD", "ISC", "Zlib",
    "Unicode-3.0", "Unicode-DFS-2016",
}
# Permissive but outside the shipped allow-list: fine for build/dev tools only.
OTHER_PERMISSIVE = {"Unlicense", "CC0-1.0", "BSL-1.0", "CC-BY-4.0", "BlueOak-1.0.0", "Python-2.0", "PSF-2.0", "CDLA-Permissive-2.0"}
# Packages whose metadata names a licence family instead of an SPDX id. Each was checked by
# reading the package's LICENSE file; the override is the exact licence that file contains.
OVERRIDES = {}
WEAK = {"MPL-2.0"}
COPYLEFT = re.compile(r"\b(A?GPL|LGPL|SSPL|EUPL|CDDL|OSL|BUSL|Commons-Clause)", re.I)
RANK = {"ok": 0, "permissive": 1, "mpl": 2, "unknown": 3, "copyleft": 4}


def classify(expr):
    """Best way to take an SPDX expression: ok, permissive, mpl, unknown or copyleft."""
    if not expr:
        return "unknown"
    e = re.sub(r"\s+", " ", expr.replace("/", " OR ").replace("(", " ").replace(")", " ")).strip()
    best = "copyleft"
    for alt in re.split(r" OR ", e, flags=re.I):
        worst = "ok"
        for ident in re.split(r" AND ", alt, flags=re.I):
            ident = re.sub(r" WITH .*", "", ident, flags=re.I).strip().rstrip("+")
            if ident in ALLOWED:
                c = "ok"
            elif ident in OTHER_PERMISSIVE:
                c = "permissive"
            elif ident in WEAK:
                c = "mpl"
            elif COPYLEFT.search(ident):
                c = "copyleft"
            else:
                c = "unknown"
            if RANK[c] > RANK[worst]:
                worst = c
        if RANK[worst] < RANK[best]:
            best = worst
    return best


def bundled_npm():
    f = ROOT / "dist" / "bundled-packages.json"
    if not f.exists():
        return None
    return set(json.loads(f.read_text(encoding="utf8")))


def npm_packages():
    lock = json.loads((ROOT / "package-lock.json").read_text(encoding="utf8"))
    bundled = bundled_npm()
    out = []
    for path, info in lock["packages"].items():
        if not path:
            continue
        name = info.get("name") or path.split("node_modules/")[-1]
        lic = info.get("license")
        if not lic:
            try:
                pj = json.loads((ROOT / path / "package.json").read_text(encoding="utf8"))
                lic = pj.get("license") or " OR ".join(l.get("type", "") if isinstance(l, dict) else str(l) for l in pj.get("licenses", []))
            except OSError:
                pass
        if isinstance(lic, dict):
            lic = lic.get("type")
        out.append({"eco": "npm", "name": name, "version": info.get("version"), "license": lic or None,
                    "shipped": (name in bundled) if bundled is not None else (not info.get("dev") and not info.get("optional") and not info.get("devOptional"))})
    return out


TREE_LINE = re.compile(r"^(\S+) v(\S+)")


def shipped_closure(target, root_pkg):
    """Crates compiled into the app for one target, as name@version (TekWave 0.2's method).

    "cargo tree" resolves features the way the build does: build scripts, dev dependencies and proc-macros (with
    everything below them) are left out. "cargo metadata" merged those, which wrongly counted Tauri's compile-time
    HTML crates (cssparser, selectors, ...) and proc-macros as shipped."""
    r = subprocess.run(["cargo", "tree", "--locked", "-p", root_pkg, "--target", target, "-e", "normal,no-proc-macro",
                        "--prefix", "none", "--format", "{p}"], cwd=ROOT, check=True, capture_output=True, text=True)
    out = set()
    for line in r.stdout.splitlines():
        m = TREE_LINE.match(line.strip())
        if m:
            out.add(m.group(1) + "@" + m.group(2))
    return out


def cargo_packages():
    def run(extra):
        r = subprocess.run(["cargo", "metadata", "--format-version", "1", "--locked", *extra], cwd=ROOT, check=True, capture_output=True)
        return json.loads(r.stdout)

    allm = run([])
    shipped = set()
    for target in ["x86_64-pc-windows-msvc", "x86_64-unknown-linux-gnu", "aarch64-apple-darwin"]:
        shipped |= shipped_closure(target, ROOT_PKG)
    out = []
    for p in allm["packages"]:
        if p["name"] in OURS and not p.get("source"):
            continue
        lic = p.get("license") or ("file:" + p["license_file"] if p.get("license_file") else None)
        out.append({"eco": "cargo", "name": p["name"], "version": p["version"], "license": lic,
                    "shipped": (p["name"] + "@" + p["version"]) in shipped})
    return out


def forbidden(pkgs):
    hits = []
    for p in pkgs:
        n = p["name"].lower()
        if n in FORBIDDEN_EXACT or n.startswith(FORBIDDEN_PREFIX):
            hits.append(f"  {p['eco']} {p['name']}@{p['version']} (copyleft image stack)")
    for path, info in json.loads((ROOT / "package-lock.json").read_text(encoding="utf8"))["packages"].items():
        if path.endswith("node_modules/canvas") and not str(info.get("resolved", "")).startswith("scripts/no-canvas") and not info.get("link"):
            hits.append(f"  npm canvas@{info.get('version')} is the real node-canvas (LGPL Cairo), not the scripts/no-canvas stub")
    return hits


def network(pkgs):
    return [f"  {p['eco']} {p['name']}@{p['version']}" for p in pkgs if p["shipped"] and p["name"].lower() in NETWORK]


def main():
    pkgs = npm_packages() + cargo_packages()
    overridden = []
    for p in pkgs:
        o = OVERRIDES.get((p["eco"], p["name"], p["version"]))
        if o:
            overridden.append(f"  {p['eco']} {p['name']}@{p['version']}  {p['license']} -> {o[0]}  ({o[1]})")
            p["license"] = o[0]
        p["class"] = classify(p["license"])
    bad = [p for p in pkgs if p["class"] in ("copyleft", "unknown") or (p["shipped"] and p["class"] == "permissive") or (p["shipped"] and p["class"] == "mpl")]
    forbid = forbidden(pkgs)
    net = network(pkgs)
    mpl = [p for p in pkgs if p["class"] == "mpl" and not p["shipped"]]   # build tools only; shipped MPL is a problem above
    tools_only = [p for p in pkgs if p["class"] == "permissive" and not p["shipped"]]
    counts = {}
    for p in pkgs:
        k = p["license"] or "(none)"
        counts[k] = counts.get(k, 0) + 1

    tag = lambda p: "  [shipped]" if p["shipped"] else "  [build/dev only]"
    lines = ["TekStream license audit", ""]
    for eco in ("npm", "cargo"):
        e = [p for p in pkgs if p["eco"] == eco]
        lines.append(f"{eco}: {len(e)} packages ({sum(p['shipped'] for p in e)} shipped in the app)")
    if bundled_npm() is None:
        lines += ["", "NOTE: dist/bundled-packages.json not found; every non-dev npm package counted as shipped."]
    lines += ["", f"Licence metadata corrected after reading the LICENSE file: {len(overridden)}"] + overridden
    lines += ["", f"Problems (GPL/AGPL/LGPL/SSPL, unknown, or a shipped licence outside the allow-list): {len(bad)}"]
    lines += [f"  {p['eco']} {p['name']}@{p['version']}  {p['license'] or '(no license field)'}{tag(p)}" for p in bad]
    lines += ["", f"Forbidden copyleft image stacks (libvips/sharp, ImageMagick, GraphicsMagick, GIMP, tldraw, libheif, x265, FFmpeg, LibRaw, real node-canvas) found: {len(forbid)}"] + forbid
    lines += ["", f"Network or telemetry packages shipped in the app: {len(net)}"] + net
    lines += ["", f"MPL-2.0 in build tools only (not in the app; shipped MPL counts as a problem): {len(mpl)}"]
    lines += [f"  {p['eco']} {p['name']}@{p['version']}  {p['license']}{tag(p)}" for p in mpl]
    lines += ["", f"Other permissive licences, build/dev tools only (not in the app): {len(tools_only)}"]
    lines += [f"  {p['eco']} {p['name']}@{p['version']}  {p['license']}" for p in tools_only]
    lines += ["", "License expressions seen:"]
    lines += [f"  {n:4d}  {l}" for l, n in sorted(counts.items(), key=lambda x: -x[1])]
    failed = bool(bad or forbid or net)
    lines += ["", "RESULT: FAIL" if failed else "RESULT: PASS - zero GPL/AGPL/LGPL/SSPL, zero unknown, no forbidden image stack, no network or telemetry code, shipped parts all on the allow-list"]
    text = "\n".join(lines)
    print(text)
    (ROOT / "docs").mkdir(exist_ok=True)
    (ROOT / "docs" / "license-audit.txt").write_text(text + "\n", encoding="utf8")
    write_third_party(pkgs)
    return 1 if failed else 0


def write_third_party(pkgs):
    shipped = sorted((p for p in pkgs if p["shipped"]), key=lambda p: (p["eco"], p["name"].lower(), p["version"]))
    out = [
        "# Third-party notices",
        "",
        "TekStream is MIT licensed (see LICENSE). It is built from the open-source packages below,",
        "each under its own licence. This list holds only what ships inside the app; build and",
        "test tools are in docs/license-audit.txt. It is generated by scripts/license_audit.py,",
        "so do not edit it by hand.",
        "",
        "Where a package offers a choice of licences, TekStream uses it under the permissive one.",
        "No MPL-2.0 code ships in the app (see NOTICE).",
        "",
    ]
    for eco, title in (("npm", "JavaScript (bundled into the app window)"), ("cargo", "Rust (compiled into the app on Windows, macOS or Linux)")):
        rows = [p for p in shipped if p["eco"] == eco]
        out += [f"## {title}: {len(rows)} packages", "", "| Package | Version | Licence |", "|---|---|---|"]
        out += [f"| {p['name']} | {p['version']} | {p['license']} |" for p in rows]
        out.append("")
    (ROOT / "THIRD_PARTY_NOTICES.md").write_text("\n".join(out), encoding="utf8")


if __name__ == "__main__":
    sys.exit(main())
