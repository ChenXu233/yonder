#!/usr/bin/env python3
"""Check that all product versions agree, and optionally that a tag matches."""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def cargo_version(path: Path) -> str:
    text = path.read_text(encoding="utf-8")
    in_package = False
    for line in text.splitlines():
        stripped = line.strip()
        if stripped == "[package]":
            in_package = True
            continue
        if in_package and stripped.startswith("["):
            break
        if in_package:
            match = re.match(r'^version\s*=\s*"([^"]+)"', stripped)
            if match:
                return match.group(1)
    raise RuntimeError(f"no [package] version in {path}")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag", default=None)
    args = parser.parse_args()

    versions = {
        "Cargo.toml": cargo_version(ROOT / "Cargo.toml"),
        "apps/linux/Cargo.toml": cargo_version(ROOT / "apps/linux/Cargo.toml"),
        "packaging/Cargo.toml": cargo_version(ROOT / "packaging/Cargo.toml"),
        "server/Cargo.toml": cargo_version(ROOT / "server/Cargo.toml"),
        "android/native/Cargo.toml": cargo_version(ROOT / "android/native/Cargo.toml"),
        "server/web/package.json": json.loads(
            (ROOT / "server/web/package.json").read_text(encoding="utf-8")
        )["version"],
        "server/web/package-lock.json": json.loads(
            (ROOT / "server/web/package-lock.json").read_text(encoding="utf-8")
        )["version"],
    }
    unique = set(versions.values())
    expected = next(iter(unique)) if len(unique) == 1 else None
    tag_ok = args.tag is None or args.tag == f"v{expected}"
    for path, version in versions.items():
        print(f"{version:16} {path}")
    print(f"tag: {args.tag or '(none)'}  {'ok' if tag_ok else 'MISMATCH'}")
    return 0 if len(unique) == 1 and tag_ok else 1


if __name__ == "__main__":
    sys.exit(main())
