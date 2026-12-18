"""Exercise the release pipeline offline, with small stand-ins for finished binaries."""

import hashlib
import importlib.util
import io
import os
import shutil
import sys
import tarfile
import tempfile
import unittest
import zipfile
from contextlib import redirect_stdout
from pathlib import Path
from unittest.mock import patch

if __package__:
    from . import bump_version, check_version, fetch_windows_artifact as windows
else:
    import bump_version
    import check_version
    import fetch_windows_artifact as windows

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location("release", ROOT / "packaging/release/build.py")
release = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release)


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)

    def copy_source(self, path):
        target = self.root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ROOT / path, target)

    def check_sums(self, entries):
        checksums = entries.pop("SHA256SUMS.txt").decode().splitlines()
        self.assertCountEqual(checksums, [
            f"{hashlib.sha256(data).hexdigest()}  {path}" for path, data in entries.items()
        ])

    def test_release_artifacts(self):
        version = release.VERSION
        client = f"Yonder-v{version}-windows-x86_64.exe"
        archive = self.root / "yonder-windows.zip"
        with zipfile.ZipFile(archive, "w") as package:
            # Cached target directories can contain executables from another release.
            package.writestr("target/dist/Yonder-v0.0.0-old-windows-x86_64.exe", b"old")
            package.writestr(f"target/dist/{client}", b"client")
            package.writestr("server/target/release/yonder-server.exe", b"windows")
        with (
            patch.object(windows, "ROOT", self.root),
            patch.dict(os.environ, TAG=f"v{version}"),
            redirect_stdout(io.StringIO()),
        ):
            with patch.dict(os.environ, TAG=f"v{version}-missing"), self.assertRaises(RuntimeError):
                windows.install(archive)
            windows.install(archive)

        for arch in ("x86_64", "aarch64"):
            directory = self.root / f"server/target-linux/{arch}-unknown-linux-musl/release"
            directory.mkdir(parents=True)
            (directory / "yonder-server").write_bytes(arch.encode())
        for path in (
            "server/deploy/install.sh", "server/deploy/yonder-server.service",
            "packaging/test-kit/收集日志.ps1", "docs/client-usage.md", "docs/manual-test-checklist.md",
        ):
            self.copy_source(path)

        out = self.root / "release"
        with (
            patch.object(release, "root", self.root),
            patch.object(release, "git", side_effect=lambda command, *_: {
                "status": "", "log": "0", "rev-parse": "abcd1234",
            }[command]),
            patch.object(sys, "argv", ["build.py", "--out", str(out)]),
            redirect_stdout(io.StringIO()),
        ):
            release.main()

        top = f"Yonder-{version}"
        folder = f"yonder-server-{version}-linux"
        full, = out.glob(f"{top}-*-abcd1234.zip")
        with zipfile.ZipFile(full) as package:
            contents = {n.removeprefix(f"{top}/"): package.read(n) for n in package.namelist()}
        self.check_sums(contents)
        self.assertEqual(contents[f"client/{client}"], b"client")
        self.assertEqual(contents["server/windows/yonder-server.exe"], b"windows")
        self.assertIn(client, contents["README.md"].decode())
        self.assertIn(f"cd {folder}", contents["GUIDE.md"].decode())
        linux = out / f"{folder}.tar.gz"
        self.assertEqual(contents[f"server/{linux.name}"], linux.read_bytes())
        with tarfile.open(linux) as bundle:
            files = {m.name.removeprefix(f"{folder}/"): bundle.extractfile(m).read()
                     for m in bundle if m.isfile()}
            for name in ("install.sh", "x86_64/yonder-server", "aarch64/yonder-server"):
                self.assertEqual(bundle.getmember(f"{folder}/{name}").mode, 0o755)
        self.check_sums(files)
        self.assertEqual(files["x86_64/yonder-server"], b"x86_64")
        self.assertEqual(files["aarch64/yonder-server"], b"aarch64")
        self.assertIn(b"ExecStart=/usr/local/bin/yonder-server", files["yonder-server.service"])

    def test_version_bump_includes_launcher(self):
        for directory in ("", "server/", "packaging/", "android/native/"):
            for name in ("Cargo.toml", "Cargo.lock"):
                self.copy_source(directory + name)
        for name in ("package.json", "package-lock.json"):
            self.copy_source("server/web/" + name)
        with (
            patch.object(bump_version, "ROOT", self.root),
            patch.object(check_version, "ROOT", self.root),
            redirect_stdout(io.StringIO()),
        ):
            with patch.object(sys, "argv", ["bump_version.py", "--version", "9.8.7"]):
                self.assertEqual(bump_version.main(), 0)
            lock = (self.root / "packaging/Cargo.lock").read_text(encoding="utf-8")
            self.assertIn('name = "farwing-launcher"\nversion = "9.8.7"', lock)
            android = (self.root / "android/native/Cargo.toml").read_text(encoding="utf-8")
            self.assertIn('version = "9.8.7"', android)
            android_lock = (self.root / "android/native/Cargo.lock").read_text(encoding="utf-8")
            self.assertIn('name = "farwing-android"\nversion = "9.8.7"', android_lock)
            with patch.object(sys, "argv", ["check_version.py", "--tag", "v9.8.7"]):
                self.assertEqual(check_version.main(), 0)
                bump_version.replace_cargo(self.root / "packaging/Cargo.toml", "9.8.6")
                self.assertEqual(check_version.main(), 1)


if __name__ == "__main__":
    unittest.main()
