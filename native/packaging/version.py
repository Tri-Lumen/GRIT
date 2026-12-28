#!/usr/bin/env python3
"""Prints the package version: a `v1.2.3` tag wins, else the Cargo version."""
import os, re, sys
from pathlib import Path

ref = os.environ.get("GITHUB_REF", "")
if ref.startswith("refs/tags/v"):
    version = ref[len("refs/tags/v"):]
else:
    toml = (Path(__file__).resolve().parent.parent / "Cargo.toml").read_text(encoding="utf-8")
    version = re.search(r'^version\s*=\s*"([^"]+)"', toml, re.M).group(1)
# Info.plist and the Windows version resource both want three numbers first
if not re.fullmatch(r"\d+\.\d+\.\d+(-[0-9A-Za-z.]+)?", version):
    sys.exit(f"version '{version}' is not X.Y.Z or X.Y.Z-suffix")
print(version)
