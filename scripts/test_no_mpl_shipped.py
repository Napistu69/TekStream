#!/usr/bin/env python3
"""No MPL-2.0 code ships: lists the crates really compiled into the app (cargo tree, normal deps, no proc-macros)
for the desktop targets and fails if any of them is MPL-licensed. Also checks option-ext comes from patches/.
Run from the repo root: python3 scripts/test_no_mpl_shipped.py
"""
import json, pathlib, re, subprocess, sys, unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
TARGETS = ["x86_64-pc-windows-msvc", "x86_64-unknown-linux-gnu", "aarch64-apple-darwin"]
LINE = re.compile(r"^(\S+) v(\S+)")


def app_package():
    t = (ROOT / "src-tauri" / "Cargo.toml").read_text(encoding="utf-8")
    return re.search(r'^name\s*=\s*"([^"]+)"', t, re.M).group(1)


def shipped(target):
    r = subprocess.run(["cargo", "tree", "--locked", "-p", app_package(), "--target", target, "-e", "normal,no-proc-macro",
                        "--prefix", "none", "--format", "{p}"], cwd=ROOT, check=True, capture_output=True, text=True)
    return {m.group(1) + "@" + m.group(2) for m in (LINE.match(l.strip()) for l in r.stdout.splitlines()) if m}


def metadata():
    r = subprocess.run(["cargo", "metadata", "--format-version", "1", "--locked"], cwd=ROOT, check=True, capture_output=True)
    return json.loads(r.stdout)


class NoMplShips(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.meta = metadata()
        cls.lic = {p["name"] + "@" + p["version"]: (p.get("license") or "") for p in cls.meta["packages"]}
        cls.ship = {t: shipped(t) for t in TARGETS}

    def test_no_shipped_crate_is_mpl(self):
        for t, s in self.ship.items():
            bad = sorted(c for c in s if "MPL" in self.lic.get(c, ""))
            self.assertEqual(bad, [], t)

    def test_option_ext_is_the_local_mit_patch(self):
        oe = [p for p in self.meta["packages"] if p["name"] == "option-ext"]
        for p in oe:
            self.assertIsNone(p.get("source"), "option-ext must come from patches/option-ext")
            self.assertEqual(p.get("license"), "MIT")

    def test_app_itself_ships(self):
        for t, s in self.ship.items():
            self.assertTrue(any(c.startswith("tauri@") for c in s), t)


if __name__ == "__main__":
    unittest.main()
