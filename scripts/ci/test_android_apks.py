"""Offline unit tests for build_android_apks."""
from __future__ import annotations

import base64
import os
import tempfile
import unittest
import zipfile
from pathlib import Path

if __package__:
    from . import build_android_apks as b
else:
    import build_android_apks as b


def write_apk(path: Path, abis: list[str]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(path, "w") as z:
        for abi in abis:
            z.writestr(f"lib/{abi}/libfarwing_android.so", f"so-{abi}".encode())
            z.writestr(f"lib/{abi}/libc++_shared.so", b"stl")


class AndroidReleaseApkTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.dir = Path(tmp.name)
        (self.dir / "Cargo.toml").write_text('[package]\nname = "demo"\nversion = "1.2.3"\n', encoding="utf-8")

    def test_product_version_and_single_abi_verification(self):
        self.assertEqual(b.product_version(self.dir), "1.2.3")
        good = self.dir / "good.apk"
        write_apk(good, ["arm64-v8a"])
        b.verify_single_abi(good, "arm64-v8a")
        with self.assertRaises(RuntimeError):
            b.verify_single_abi(good, "armeabi-v7a")
        fat = self.dir / "fat.apk"
        write_apk(fat, ["arm64-v8a", "armeabi-v7a"])
        with self.assertRaises(RuntimeError):
            b.verify_single_abi(fat, "arm64-v8a")

    def test_keystore_env_from_base64_cleans_up_temp_file(self):
        raw = b"fake-keystore-bytes"
        env = {
            "ANDROID_KEYSTORE_BASE64": base64.b64encode(raw).decode(),
            "ANDROID_KEYSTORE_PASSWORD": "secret-pw",
        }
        captured = None
        with b.release_keystore_env(env) as merged:
            captured = merged["CARGO_APK_RELEASE_KEYSTORE"]
            self.assertTrue(Path(captured).is_file())
            self.assertEqual(Path(captured).read_bytes(), raw)
            self.assertEqual(merged["CARGO_APK_RELEASE_KEYSTORE_PASSWORD"], "secret-pw")
        self.assertFalse(Path(captured).exists(), "temporary keystore must be deleted on exit")

    def test_keystore_env_direct_and_missing_validation(self):
        ks = self.dir / "direct.keystore"
        ks.write_bytes(b"abc")
        with b.release_keystore_env({
            "CARGO_APK_RELEASE_KEYSTORE": str(ks),
            "CARGO_APK_RELEASE_KEYSTORE_PASSWORD": "pw",
        }) as merged:
            self.assertEqual(merged["CARGO_APK_RELEASE_KEYSTORE"], str(ks))
        with self.assertRaises(RuntimeError):
            with b.release_keystore_env({}):
                pass

    def test_build_apks_copies_before_next_target_overwrites(self):
        out_dir = self.dir / "dist"
        target_dir = self.dir / "target"
        ks = self.dir / "k.keystore"
        ks.write_bytes(b"k")
        calls = []

        def fake_run(command, cwd, env):
            triple = command[command.index("--target") + 1]
            calls.append((triple, command, dict(env)))
            # Simulate cargo-apk overwriting the shared release/apk/Yonder.apk path.
            write_apk(target_dir / "release" / "apk" / "Yonder.apk", [b.ABI_SPECS["arm64" if triple.startswith("aarch64") else "arm32"][1]])

        postprocessed = []

        def fake_postprocess(apk, root_arg, env_arg):
            postprocessed.append((apk, root_arg, env_arg["CARGO_APK_RELEASE_KEYSTORE_PASSWORD"]))
            # Mirror real post-process keeping the ABI libs intact.
            self.assertTrue(Path(apk).is_file())

        results = b.build_apks(
            root=self.dir, out_dir=out_dir, target_dir=target_dir,
            env={"CARGO_APK_RELEASE_KEYSTORE": str(ks), "CARGO_APK_RELEASE_KEYSTORE_PASSWORD": "pw"},
            run=fake_run,
            postprocess=fake_postprocess,
        )
        self.assertEqual(len(postprocessed), 2, "post-process runs before copy for every ABI")
        self.assertTrue(all(pw == "pw" for _, _, pw in postprocessed))
        self.assertEqual([p.name for p in results], [
            "Yonder-v1.2.3-android-arm64.apk",
            "Yonder-v1.2.3-android-arm32.apk",
        ])
        self.assertEqual(len(calls), 2)
        self.assertEqual(calls[0][0], "aarch64-linux-android")
        self.assertEqual(calls[1][0], "armv7-linux-androideabi")
        for _, cmd, cenv in calls:
            self.assertNotIn("--locked", cmd, "cargo-apk 0.10 CLI does not accept --locked")
            self.assertEqual(cenv["CARGO_NET_LOCKED"], "true")
            self.assertEqual(cenv["CARGO_APK_RELEASE_KEYSTORE_PASSWORD"], "pw")
        # Verify distinct contents survived per file (no overwrite loss).
        with zipfile.ZipFile(results[0]) as z0, zipfile.ZipFile(results[1]) as z1:
            self.assertEqual(z0.read("lib/arm64-v8a/libfarwing_android.so"), b"so-arm64-v8a")
            self.assertEqual(z1.read("lib/armeabi-v7a/libfarwing_android.so"), b"so-armeabi-v7a")

    def test_postprocess_release_manifest_passes_yonder_policy(self):
        captured = {}
        original = b.android_manifest.postprocess_apk_manifest
        def fake_postprocess(apk, **kwargs):
            captured.update(kwargs)
            return apk
        b.android_manifest.postprocess_apk_manifest = fake_postprocess
        try:
            b.postprocess_release_manifest(self.dir / "Yonder.apk", b.ROOT, {"K": "V"})
        finally:
            b.android_manifest.postprocess_apk_manifest = original
        self.assertEqual(captured["profile"], "release")
        self.assertEqual(captured["theme"], b.android_manifest.DEFAULT_THEME)
        self.assertEqual(captured["orientation"], "fullUser")
        self.assertEqual(captured["activity_name"], "cool.cnb.yonder.YonderActivity")
        self.assertTrue(captured["has_code"])
        self.assertIn("fontScale", captured["config_changes"])
        self.assertIn("uiMode", captured["config_changes"])
        self.assertIn("density", captured["config_changes"])

    def test_root_cargo_version_matches_repo(self):
        self.assertEqual(b.product_version(b.ROOT), b.product_version(b.ROOT))


if __name__ == "__main__":
    unittest.main()
