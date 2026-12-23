#!/usr/bin/env python3
"""Build separate release APKs per ARM ABI and sign them with the release keystore.

Produces one single-ABI APK per target (never a combined fat APK):
  Yonder-v<version>-android-arm64.apk   (aarch64-linux-android -> arm64-v8a)
  Yonder-v<version>-android-arm32.apk   (armv7-linux-androideabi -> armeabi-v7a)

Keystore can come from cargo-apk native environment variables:
  CARGO_APK_RELEASE_KEYSTORE / CARGO_APK_RELEASE_KEYSTORE_PASSWORD
or from the CI secrets YAML (decoded to a temporary file that is deleted on exit):
  ANDROID_KEYSTORE_BASE64 / ANDROID_KEYSTORE_PASSWORD
"""
from __future__ import annotations

import argparse
import base64
import os
import re
import shutil
import subprocess
import tempfile
import zipfile
from contextlib import contextmanager
from pathlib import Path

if __package__:
    from . import android_manifest
else:
    import android_manifest

ROOT = Path(__file__).resolve().parents[2]
NATIVE_LIB = "libfarwing_android.so"
ABI_SPECS = {
    "arm64": ("aarch64-linux-android", "arm64-v8a"),
    "arm32": ("armv7-linux-androideabi", "armeabi-v7a"),
}


def product_version(root: Path = ROOT) -> str:
    in_package = False
    for line in (root / "Cargo.toml").read_text(encoding="utf-8").splitlines():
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
    raise RuntimeError("no [package] version in root Cargo.toml")


def abi_directories(apk_path: Path) -> set[str]:
    with zipfile.ZipFile(apk_path) as package:
        names = package.namelist()
    return {name.split("/")[1] for name in names if name.startswith("lib/") and name.endswith(".so")}


def verify_single_abi(apk_path: Path, expected_abi: str) -> None:
    expected_entry = f"lib/{expected_abi}/{NATIVE_LIB}"
    with zipfile.ZipFile(apk_path) as package:
        names = set(package.namelist())
        if expected_entry not in names:
            raise RuntimeError(f"{apk_path.name}: missing {expected_entry}")
    found = abi_directories(apk_path)
    if found != {expected_abi}:
        raise RuntimeError(
            f"{apk_path.name}: expected only ABI {expected_abi}, found {sorted(found)}"
        )


@contextmanager
def release_keystore_env(env: dict[str, str]):
    """Yield a copy of env configured with CARGO_APK_RELEASE_KEYSTORE*."""
    direct_path = env.get("CARGO_APK_RELEASE_KEYSTORE", "").strip()
    password = env.get("CARGO_APK_RELEASE_KEYSTORE_PASSWORD", "").strip()
    if direct_path:
        if not password:
            raise RuntimeError("CARGO_APK_RELEASE_KEYSTORE_PASSWORD is required")
        if not Path(direct_path).is_file():
            raise RuntimeError(f"keystore not found: {direct_path}")
        merged = dict(env)
        merged["CARGO_APK_RELEASE_KEYSTORE"] = direct_path
        merged["CARGO_APK_RELEASE_KEYSTORE_PASSWORD"] = password
        yield merged
        return

    b64 = env.get("ANDROID_KEYSTORE_BASE64", "").strip()
    pw = env.get("ANDROID_KEYSTORE_PASSWORD", "").strip()
    if not b64 or not pw:
        raise RuntimeError(
            "release signing requires CARGO_APK_RELEASE_KEYSTORE(+_PASSWORD) "
            "or ANDROID_KEYSTORE_BASE64+ANDROID_KEYSTORE_PASSWORD"
        )
    with tempfile.TemporaryDirectory(prefix="yonder-release-ks-") as tmp:
        ks_file = Path(tmp) / "yonder-release.keystore"
        try:
            ks_file.write_bytes(base64.b64decode(b64, validate=True))
        except Exception as exc:
            raise RuntimeError(f"ANDROID_KEYSTORE_BASE64 is not valid base64: {exc}") from exc
        merged = dict(env)
        merged["CARGO_APK_RELEASE_KEYSTORE"] = str(ks_file)
        merged["CARGO_APK_RELEASE_KEYSTORE_PASSWORD"] = pw
        yield merged


def run_cargo_apk(command: list[str], cwd: Path, env: dict[str, str]) -> None:
    print("+ " + " ".join(command), flush=True)
    subprocess.run(command, cwd=cwd, env=env, check=True)


def postprocess_release_manifest(apk_path: Path, root: Path, env: dict[str, str]) -> None:
    """Patch manifest policy + classes.dex, re-sign with the release key and assert via aapt2."""
    native_dir = root / "android" / "native"
    assets_dir = native_dir / "assets"
    android_manifest.postprocess_apk_manifest(
        apk_path,
        manifest_xml=apk_path.parent / "AndroidManifest.xml",
        res_dir=native_dir / "res" if (native_dir / "res").is_dir() else None,
        assets_dir=assets_dir if assets_dir.is_dir() else None,
        profile="release",
        env=env,
        theme=android_manifest.DEFAULT_THEME,
        orientation=android_manifest.DEFAULT_ORIENTATION,
        config_changes=list(android_manifest.DEFAULT_CONFIG_CHANGES),
        activity_name=android_manifest.DEFAULT_ACTIVITY_NAME,
        has_code=True,
    )


def build_apks(
    *,
    root: Path = ROOT,
    out_dir: Path | None = None,
    target_dir: Path | None = None,
    only: str | None = None,
    env: dict[str, str] | None = None,
    run=run_cargo_apk,
    postprocess=postprocess_release_manifest,
) -> list[Path]:
    if out_dir is None:
        out_dir = root / "target" / "dist"
    if target_dir is None:
        target_dir = root / "target" / "android-apk"
    labels = [only] if only else ["arm64", "arm32"]
    for label in labels:
        if label not in ABI_SPECS:
            raise ValueError(f"unknown ABI label: {label}")
    version = product_version(root)
    manifest = root / "android" / "native" / "Cargo.toml"
    out_dir.mkdir(parents=True, exist_ok=True)
    produced_apk = target_dir / "release" / "apk" / "Yonder.apk"

    results: list[Path] = []
    with release_keystore_env(env if env is not None else os.environ.copy()) as build_env:
        build_env.setdefault("ANDROID_PLATFORM", "android-28")
        build_env.setdefault("ANDROID_STL", "c++_static")
        # Strip DWARF debug sections so release APKs stay small; keep symbols needed to load.
        build_env.setdefault("CARGO_PROFILE_RELEASE_STRIP", "debuginfo")
        # cargo-apk CLI has no --locked flag; CARGO_NET_LOCKED applies to every inner cargo call.
        build_env["CARGO_NET_LOCKED"] = "true"
        for label in labels:
            triple, abi = ABI_SPECS[label]
            command = [
                "cargo", "apk", "build", "--lib", "--release",
                "--target", triple,
                "--target-dir", str(target_dir),
                "--manifest-path", str(manifest),
            ]
            run(command, root / "android" / "native", build_env)
            if not produced_apk.is_file():
                raise RuntimeError(f"cargo-apk did not produce {produced_apk}")
            # Post-process + aapt2 manifest assertions run on the shared cargo-apk output
            # before copying, while it is not overwritten by the next ABI build.
            postprocess(produced_apk, root, build_env)
            destination = out_dir / f"Yonder-v{version}-android-{label}.apk"
            # Copy immediately: the next ABI build overwrites cargo-apk's output path.
            shutil.copyfile(produced_apk, destination)
            verify_single_abi(destination, abi)
            size_mb = destination.stat().st_size / 1048576
            print(f"built {destination.name} ({size_mb:.1f} MiB, ABI {abi})", flush=True)
            results.append(destination)
    return results


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out-dir", type=Path, default=None)
    parser.add_argument("--target-dir", type=Path, default=None)
    parser.add_argument("--only", choices=sorted(ABI_SPECS), default=None)
    args = parser.parse_args()
    build_apks(
        out_dir=args.out_dir.resolve() if args.out_dir else None,
        target_dir=args.target_dir.resolve() if args.target_dir else None,
        only=args.only,
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
