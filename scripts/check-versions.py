#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR LGPL-2.1-or-later OR GPL-2.0-or-later
"""Checks that Cargo.toml, META.json, the FDW metadata and CHANGELOG.md name the same version (and the tag, if given).

    python3 scripts/check-versions.py [v0.0.1]
"""
import json
import re
import sys

cargo = re.search(r'^version = "([^"]+)"', open("Cargo.toml").read(), re.M).group(1)
meta = json.load(open("META.json"))
fdw = re.search(r'version = "([^"]+)",\s*\n\s*author', open("src/fdw.rs").read()).group(1)
changelog = re.search(r"^## (\S+)", open("CHANGELOG.md").read(), re.M).group(1)
found = {
    "Cargo.toml": cargo,
    "META.json version": meta["version"],
    "META.json provides": meta["provides"]["exponential_fdw"]["version"],
    "src/fdw.rs": fdw,
    "CHANGELOG.md": changelog,
}
if len(sys.argv) > 1:
    found["tag"] = sys.argv[1].removeprefix("v")
for key in ("name", "abstract", "maintainer", "license", "provides", "meta-spec", "release_status"):
    if key not in meta:
        sys.exit(f"FAIL: META.json has no {key}")
if meta["meta-spec"]["version"] != "1.0.0":
    sys.exit("FAIL: META.json meta-spec is not 1.0.0")
if len(set(found.values())) != 1:
    sys.exit("FAIL: versions differ: " + ", ".join(f"{k} {v}" for k, v in found.items()))
print(f"PASS: version {cargo} everywhere ({', '.join(found)})")
