#!/usr/bin/env python3
"""Write one product version into every version-bearing file."""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def replace_cargo(path: Path, version: str) -> bool:
    text = path.read_text(encoding="utf-8")
    lines = text.splitlines(keepends=True)
    in_package = False
    for index, line in enumerate(lines):
        stripped = line.strip()
        if stripped == "[package]":
            in_package = True
            continue
        if in_package and stripped.startswith("["):
            break
        if in_package:
            match = re.match(r'^(\s*version\s*=\s*")[^"]+(".*)$', line.rstrip("\n"))
            if match:
                ending = "\n" if line.endswith("\n") else ""
                lines[index] = f"{match.group(1)}{version}{match.group(2)}{ending}"
                path.write_text("".join(lines), encoding="utf-8")
                return True
    raise RuntimeError(f"no [package] version in {path}")


def replace_lock(path: Path, package: str, version: str) -> bool:
    text = path.read_text(encoding="utf-8")
    pattern = re.compile(r'(name = "' + re.escape(package) + r'"\nversion = ")[^"]+(")')
    updated, count = pattern.subn(rf"\g<1>{version}\g<2>", text)
    if count == 0:
        raise RuntimeError(f"{package} not found in {path}")
    if updated != text:
        path.write_text(updated, encoding="utf-8")
        return True
    return False


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", required=True)
    args = parser.parse_args()
    if not re.fullmatch(r"\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?", args.version):
        print("invalid semantic version", file=sys.stderr)
        return 1

    changed: list[str] = []
    for relative, package in (
        ("Cargo.toml", None),
        ("apps/linux/Cargo.toml", None),
        ("packaging/Cargo.toml", None),
        ("server/Cargo.toml", None),
        ("android/native/Cargo.toml", None),
        ("Cargo.lock", "farwing"),
        ("apps/linux/Cargo.lock", "farwing"),
        ("packaging/Cargo.lock", "farwing-launcher"),
        ("server/Cargo.lock", "farwing-server"),
        ("android/native/Cargo.lock", "farwing-android"),
    ):
        path = ROOT / relative
        did = replace_cargo(path, args.version) if package is None else replace_lock(path, package, args.version)
        if did:
            changed.append(relative)

    package_json = ROOT / "server/web/package.json"
    data = json.loads(package_json.read_text(encoding="utf-8"))
    if data.get("version") != args.version:
        data["version"] = args.version
        package_json.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        changed.append("server/web/package.json")

    lock_json = ROOT / "server/web/package-lock.json"
    lock = json.loads(lock_json.read_text(encoding="utf-8"))
    dirty = False
    if lock.get("version") != args.version:
        lock["version"] = args.version
        dirty = True
    root_package = lock.get("packages", {}).get("")
    if isinstance(root_package, dict) and root_package.get("version") != args.version:
        root_package["version"] = args.version
        dirty = True
    if dirty:
        lock_json.write_text(json.dumps(lock, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        changed.append("server/web/package-lock.json")

    print(f"version {args.version}")
    for path in changed:
        print(f"  updated {path}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
