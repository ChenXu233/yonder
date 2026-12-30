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

    @staticmethod
    def ok_response(body: bytes):
        class Resp:
            status = 200
            def __enter__(self_inner):
                return self_inner
            def __exit__(self_inner, *args):
                return False
            def read(self_inner):
                return body
        return Resp()

    def test_windows_api_retries_transient_tls_errors(self):
        resp = self.ok_response(b'{"ok": true}')
        calls = []
        def fake_urlopen(req, timeout=60):
            calls.append(req)
            if len(calls) == 1:
                raise windows.urllib.error.URLError("[SSL: UNEXPECTED_EOF_WHILE_READING]")
            return resp
        with (
            patch.dict(os.environ, {"GITHUB_TOKEN": "test-token"}),
            patch.object(windows.urllib.request, "urlopen", side_effect=fake_urlopen),
            patch.object(windows.time, "sleep") as sleep_mock,
        ):
            status, payload = windows.api("GET", "/repos/x/y")
        self.assertEqual(status, 200)
        self.assertEqual(payload, {"ok": True})
        self.assertEqual(len(calls), 2)
        self.assertEqual(sleep_mock.call_count, 1)

    def test_windows_api_fails_fast_on_http_403(self):
        err = windows.urllib.error.HTTPError(
            "https://api.github.com/x", 403, "Forbidden", None, io.BytesIO(b'{"message":"Forbidden"}')
        )
        with (
            patch.dict(os.environ, {"GITHUB_TOKEN": "bad-token"}),
            patch.object(windows.urllib.request, "urlopen", side_effect=err) as open_mock,
            patch.object(windows.time, "sleep") as sleep_mock,
        ):
            status, raw = windows.api("POST", "/repos/x/y/dispatches", {})
        self.assertEqual(status, 403)
        self.assertIn("Forbidden", raw)
        self.assertEqual(open_mock.call_count, 1)
        sleep_mock.assert_not_called()

    def test_windows_api_raises_after_exhausting_retries(self):
        attempts = 1 + len(windows.API_RETRY_DELAYS)
        with (
            patch.dict(os.environ, {"GITHUB_TOKEN": "t"}),
            patch.object(windows.urllib.request, "urlopen", side_effect=TimeoutError("timed out")) as open_mock,
            patch.object(windows.time, "sleep"),
        ):
            with self.assertRaises(RuntimeError):
                windows.api("GET", "/repos/x/y")
        self.assertEqual(open_mock.call_count, attempts)

    def test_windows_wait_run_env_timeout_and_poll_interval(self):
        from datetime import datetime, timezone
        good = {"id": 7, "status": "completed", "conclusion": "success"}
        with (
            patch.dict(os.environ, {"WINDOWS_POLL_INTERVAL_SECONDS": "35", "WINDOWS_BUILD_TIMEOUT_MINUTES": "90"}),
            patch.object(windows, "find_run", side_effect=[None, good]),
            patch.object(windows.time, "sleep") as sleep_mock,
        ):
            run = windows.wait_run(datetime.now(timezone.utc))
        self.assertEqual(run["id"], 7)
        sleep_mock.assert_called_once()
        self.assertEqual(sleep_mock.call_args[0][0], 35)

    def test_windows_wait_run_times_out_at_configured_deadline(self):
        from datetime import datetime, timezone
        with (
            patch.dict(os.environ, {"WINDOWS_BUILD_TIMEOUT_MINUTES": "1"}),
            patch.object(windows.time, "time", side_effect=[0, 61]),
            patch.object(windows, "find_run") as find_mock,
        ):
            with self.assertRaises(RuntimeError):
                windows.wait_run(datetime.now(timezone.utc))
        find_mock.assert_not_called()
    def test_windows_dispatch_only_then_reused_without_second_dispatch(self):
        from datetime import datetime
        fake_time = datetime.fromisoformat("2026-12-22T13:00:00+00:00")
        env = {
            "GITHUB_TOKEN": "t", "CNB_COMMIT": "abc123",
            "TAG": "v9.9.9", "WINDOWS_ARTIFACT_URL": "",
        }
        with (
            patch.object(windows, "ROOT", self.root),
            patch.dict(os.environ, env),
            patch.object(windows, "dispatch") as dispatch_mock,
            patch.object(windows, "wait_run", return_value={"id": 99}) as wait_mock,
            patch.object(windows, "download", return_value=self.root / "a.zip") as dl_mock,
            patch.object(windows, "install") as install_mock,
        ):
            with patch.object(windows, "datetime") as dt_mock:
                dt_mock.now.return_value = fake_time
                dt_mock.fromisoformat.side_effect = datetime.fromisoformat
                self.assertEqual(windows.main(["--dispatch-only"]), 0)
            dispatch_mock.assert_called_once()
            wait_mock.assert_not_called()

            dispatch_mock.reset_mock()
            self.assertEqual(windows.main([]), 0)
            dispatch_mock.assert_not_called()
            wait_mock.assert_called_once_with(fake_time)
            dl_mock.assert_called_once_with({"id": 99})
            install_mock.assert_called_once()

    def test_windows_fetch_falls_back_to_dispatch_when_state_missing_or_stale(self):
        env = {
            "GITHUB_TOKEN": "t", "CNB_COMMIT": "new-commit",
            "TAG": "v9.9.9", "WINDOWS_ARTIFACT_URL": "",
        }
        state = self.root / "target" / "windows-dispatch.json"
        with (
            patch.object(windows, "ROOT", self.root),
            patch.dict(os.environ, env),
            patch.object(windows, "dispatch") as dispatch_mock,
            patch.object(windows, "wait_run", return_value={"id": 5}) as wait_mock,
            patch.object(windows, "download", return_value=self.root / "a.zip"),
            patch.object(windows, "install"),
        ):
            # No state file: dispatches
            self.assertEqual(windows.main([]), 0)
            dispatch_mock.assert_called_once()
            wait_mock.assert_called_once()

            # Stale state for another commit: dispatches again
            dispatch_mock.reset_mock()
            wait_mock.reset_mock()
            state.parent.mkdir(parents=True, exist_ok=True)
            state.write_text(
                '{"dispatched_at": "2026-12-22T12:00:00+00:00", "commit": "old-commit", "tag": "v9.9.9"}',
                encoding="utf-8",
            )
            self.assertEqual(windows.main([]), 0)
            dispatch_mock.assert_called_once()
            wait_mock.assert_called_once()
    def test_version_bump_includes_launcher(self):
        for directory in ("", "apps/linux/", "server/", "packaging/", "android/native/"):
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
            linux = (self.root / "apps/linux/Cargo.toml").read_text(encoding="utf-8")
            self.assertIn('version = "9.8.7"', linux)
            linux_lock = (self.root / "apps/linux/Cargo.lock").read_text(encoding="utf-8")
            self.assertIn('name = "farwing"\nversion = "9.8.7"', linux_lock)
            android_lock = (self.root / "android/native/Cargo.lock").read_text(encoding="utf-8")
            self.assertIn('name = "farwing-android"\nversion = "9.8.7"', android_lock)
            with patch.object(sys, "argv", ["check_version.py", "--tag", "v9.8.7"]):
                self.assertEqual(check_version.main(), 0)
                bump_version.replace_cargo(self.root / "packaging/Cargo.toml", "9.8.6")
                self.assertEqual(check_version.main(), 1)


if __name__ == "__main__":
    unittest.main()
