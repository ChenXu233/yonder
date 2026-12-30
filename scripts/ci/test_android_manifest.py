"""Tests for scripts/ci/android_manifest.py (pure logic + real SDK end-to-end)."""
from __future__ import annotations

import os
import shutil
import subprocess
import tempfile
import unittest
import xml.etree.ElementTree as ET
import zipfile
from pathlib import Path

if __package__:
    from . import android_manifest as am
else:
    import android_manifest as am


class ManifestPolicyPureTests(unittest.TestCase):
    def setUp(self):
        self.xml = (
            '<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="cool.cnb.yonder">'
            '<uses-sdk android:minSdkVersion="28" android:targetSdkVersion="35"/>'
            '<uses-permission android:name="android.permission.INTERNET"/>'
            '<application android:label="Yonder">'
            '<activity android:name="android.app.NativeActivity" android:exported="true"/>'
            '</application></manifest>'
        )

    def test_apply_manifest_policy_sets_expected_fields_and_dedupes(self):
        tree = ET.fromstring(self.xml)
        am.apply_manifest_policy(
            tree,
            theme="@style/YonderTheme",
            orientation="fullUser",
            config_changes=["orientation", "uiMode", "fontScale"],
            extra_permissions=["android.permission.INTERNET", "android.permission.FOREGROUND_SERVICE"],
            extra_services=[
                {
                    "name": "cool.cnb.yonder.SyncService",
                    "exported": False,
                    "foreground_service_type": "dataSync",
                }
            ],
        )
        out = ET.tostring(tree, encoding="unicode")
        reparsed = ET.fromstring(out)
        app = reparsed.find("application")
        self.assertEqual(app.get(f"{{{am.ANDROID_NS}}}allowBackup"), "false")
        self.assertEqual(app.get(f"{{{am.ANDROID_NS}}}enableOnBackInvokedCallback"), "true")
        self.assertEqual(app.get(f"{{{am.ANDROID_NS}}}theme"), "@style/YonderTheme")
        act = app.find("activity")
        self.assertEqual(act.get(f"{{{am.ANDROID_NS}}}launchMode"), "singleTask")
        self.assertEqual(act.get(f"{{{am.ANDROID_NS}}}screenOrientation"), "fullUser")
        self.assertEqual(act.get(f"{{{am.ANDROID_NS}}}configChanges"), "orientation|uiMode|fontScale")

        perms = [p.get(f"{{{am.ANDROID_NS}}}name") for p in reparsed.findall("uses-permission")]
        self.assertEqual(perms.count("android.permission.INTERNET"), 1)
        self.assertIn("android.permission.FOREGROUND_SERVICE", perms)
        # uses-permission must stay before <application> for manifest schema order.
        self.assertLess(list(reparsed).index(reparsed.findall("uses-permission")[-1]), list(reparsed).index(app))

        # Running policy twice replaces the same service instead of duplicating it.
        am.apply_manifest_policy(tree, extra_services=[
            {"name": "cool.cnb.yonder.SyncService", "exported": False, "foreground_service_type": "mediaPlayback"}
        ])
        services = tree.find("application").findall("service")
        self.assertEqual(len(services), 1)
        self.assertEqual(services[0].get(f"{{{am.ANDROID_NS}}}foregroundServiceType"), "mediaPlayback")

    def test_config_change_and_enum_decoding(self):
        self.assertEqual(
            am.parse_config_changes("orientation|uiMode|density|fontScale|locale|layoutDirection|colorMode|screenSize"),
            0x40007684,
        )
        self.assertEqual(am.parse_config_changes("0x00000df0"), 0x00000DF0)
        with self.assertRaises(RuntimeError):
            am.parse_config_changes("notAFlag")
        self.assertEqual(am.decode_enum("2", am.LAUNCH_MODE_VALUES), 2)
        self.assertEqual(am.decode_enum("singleTask", am.LAUNCH_MODE_VALUES), 2)
        self.assertEqual(am.decode_enum("fullUser", am.SCREEN_ORIENTATION_VALUES), 13)
        self.assertEqual(am.decode_enum("fullSensor", am.SCREEN_ORIENTATION_VALUES), 10)
        with self.assertRaises(RuntimeError):
            am.decode_enum("bogusMode", am.LAUNCH_MODE_VALUES)

    def test_w13_w14_spec_constants_are_safe(self):
        self.assertFalse(am.TRANSFER_SERVICE_SPEC["exported"])
        self.assertEqual(am.TRANSFER_SERVICE_SPEC["foreground_service_type"], "dataSync")
        self.assertFalse(am.BRIDGE_ACTIVITY_SPEC["no_history"])
        self.assertTrue(am.BRIDGE_ACTIVITY_SPEC["exclude_from_recents"])
        self.assertFalse(am.BRIDGE_ACTIVITY_SPEC["exported"])
        self.assertIn("android.permission.FOREGROUND_SERVICE_DATA_SYNC", am.FGS_DATA_SYNC_PERMISSIONS)
        self.assertIn("android.permission.POST_NOTIFICATIONS", am.FGS_DATA_SYNC_PERMISSIONS)

    def test_parse_xmltree_handles_indentation_attrs_and_hex_flags(self):
        dump = (
            "N: android=http://schemas.android.com/apk/res/android (line=1)\n"
            "  E: manifest (line=1)\n"
            '    A: package="cool.cnb.yonder" (Raw: "cool.cnb.yonder")\n'
            "      E: application (line=2)\n"
            "        A: http://schemas.android.com/apk/res/android:allowBackup(0x01010280)=false\n"
            "        A: http://schemas.android.com/apk/res/android:theme(0x01010000)=@0x7f030001\n"
            "          E: activity (line=3)\n"
            '            A: http://schemas.android.com/apk/res/android:name(0x01010003)="android.app.NativeActivity" (Raw: "android.app.NativeActivity")\n'
            "            A: http://schemas.android.com/apk/res/android:launchMode(0x0101001d)=2\n"
            "            A: http://schemas.android.com/apk/res/android:screenOrientation(0x0101001e)=13\n"
            "            A: http://schemas.android.com/apk/res/android:configChanges(0x0101001f)=0x40007684\n"
            "          E: service (line=4)\n"
            '            A: http://schemas.android.com/apk/res/android:name(0x01010003)="a.b.Svc" (Raw: "a.b.Svc")\n'
            "            A: http://schemas.android.com/apk/res/android:foregroundServiceType(0x01010599)=0x00000081\n"
        )
        root = am.parse_xmltree(dump)
        self.assertEqual(root.attr("package"), "cool.cnb.yonder")
        app = root.child("application")
        self.assertEqual(app.attr("allowBackup"), "false")
        self.assertEqual(app.attr("theme"), "@0x7f030001")
        act = app.child("activity")
        self.assertEqual(act.attr("name"), "android.app.NativeActivity")
        self.assertEqual(act.attr("configChanges"), "0x40007684")
        self.assertEqual(len(app.children_named("service")), 1)


def _sdk_available() -> bool:
    try:
        tools = am.find_sdk_tools()
    except Exception:
        return False
    keytool = _find_keytool()
    return keytool is not None and tools.get("aapt") is not None


def _find_keytool() -> Path | None:
    java_home = os.environ.get("JAVA_HOME")
    exe = "keytool.exe" if os.name == "nt" else "keytool"
    if java_home:
        candidate = Path(java_home) / "bin" / exe
        if candidate.is_file():
            return candidate
    found = shutil.which("keytool")
    return Path(found) if found else None


@unittest.skipUnless(_sdk_available(), "Android SDK build-tools or JDK keytool not available")
class ManifestPostprocessRealSdkTests(unittest.TestCase):
    def setUp(self):
        self.tools = am.find_sdk_tools()
        self.tmp_ctx = tempfile.TemporaryDirectory(prefix="am-test-")
        self.addCleanup(self.tmp_ctx.cleanup)
        self.dir = Path(self.tmp_ctx.name)
        self.res = self.dir / "res"
        (self.res / "values").mkdir(parents=True)
        (self.res / "values" / "strings.xml").write_text(
            '<resources><string name="app_name">Yonder</string></resources>', encoding="utf-8"
        )
        self.keystore = self.dir / "test.keystore"
        subprocess.run(
            [
                str(_find_keytool()), "-genkeypair", "-noprompt",
                "-keystore", str(self.keystore), "-storetype", "PKCS12",
                "-storepass", "testpass123", "-keypass", "testpass123",
                "-alias", "testkey", "-keyalg", "RSA", "-keysize", "2048",
                "-validity", "2", "-dname", "CN=ManifestTest",
            ],
            check=True,
            capture_output=True,
        )

    def build_plain_apk(self, package: str = "cool.cnb.yonder") -> Path:
        work = self.dir / package.replace(".", "_")
        work.mkdir(parents=True, exist_ok=True)
        manifest = work / "AndroidManifest.xml"
        manifest.write_text(
            f'<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="{package}">'
            '<uses-sdk android:minSdkVersion="28" android:targetSdkVersion="35"/>'
            '<application android:label="@string/app_name">'
            '<activity android:name="android.app.NativeActivity" android:exported="true" '
            'android:launchMode="standard" android:screenOrientation="fullSensor" '
            'android:configChanges="orientation|keyboard"/>'
            "</application></manifest>",
            encoding="utf-8",
        )
        apk = work / "Yonder.apk"
        args = am._aapt_package_args(
            self.tools, manifest, apk, res_dir=self.res, assets_dir=None, disable_aapt_compression=True
        )
        am._run(args, cwd=work)
        with zipfile.ZipFile(apk, "a") as z:
            z.writestr("lib/arm64-v8a/libdummy.so", b"\x7fELF dummy native payload")
        # Mirror cargo-apk: align + sign before post-processing.
        aligned = work / "aligned.apk"
        am._run([str(self.tools["zipalign"]), "-f", "4", str(apk), str(aligned)], cwd=work)
        am._run(
            [
                *am._cmd_prefix(self.tools["apksigner"]), "sign",
                "--ks", str(self.keystore), "--ks-pass", "pass:testpass123", str(aligned),
            ],
            cwd=work,
            secret="testpass123",
        )
        return aligned

    def test_real_postprocess_signs_aligns_and_asserts_and_is_idempotent(self):
        apk = self.build_plain_apk()
        services = [{
            "name": "cool.cnb.yonder.test.SyncService",
            "exported": False,
            "foreground_service_type": ["dataSync", "microphone"],
        }]
        kwargs = dict(
            manifest_xml=apk.parent / "AndroidManifest.xml",
            res_dir=self.res,
            profile="dev",
            keystore=self.keystore,
            keystore_password="testpass123",
            theme="@android:style/Theme.Material.NoActionBar",
            orientation="fullUser",
            config_changes=["orientation", "uiMode", "density", "fontScale", "locale", "layoutDirection", "colorMode", "screenSize"],
            extra_services=services,
            sdk_dir=self.tools["sdk"],
            build_tools_version=self.tools["build_tools"].name,
            extra_files={"classes.dex": self.make_fake_dex(b"main-test", extra_descriptors=(b"Lcool/cnb/yonder/test/SyncService;",))},
        )
        am.postprocess_apk_manifest(apk, **kwargs)
        # Idempotent second run on the already-processed APK.
        am.postprocess_apk_manifest(apk, **kwargs)

        # zipalign check must pass (exit 0).
        subprocess.run(
            [str(self.tools["zipalign"]), "-c", "-v", "4", str(apk)],
            check=True, capture_output=True,
        )
        with zipfile.ZipFile(apk) as z:
            self.assertEqual(z.read("lib/arm64-v8a/libdummy.so"), b"\x7fELF dummy native payload")
            self.assertEqual(z.namelist().count("AndroidManifest.xml"), 1)
        certs = subprocess.run(
            [*am._cmd_prefix(self.tools["apksigner"]), "verify", "--print-certs", str(apk)],
            check=True, capture_output=True,
        ).stdout.decode("utf-8", errors="replace")
        self.assertIn("CN=ManifestTest", certs, "APK must be re-signed with the supplied keystore")

        am.assert_manifest_policy(
            apk,
            sdk_dir=self.tools["sdk"],
            expected_package="cool.cnb.yonder",
            expected_launch_mode="singleTask",
            expected_orientation="fullUser",
            required_config_changes=["orientation", "uiMode", "fontScale", "density"],
            expected_theme_present=True,
            expected_activity_name="cool.cnb.yonder.YonderActivity",
            expected_has_code=True,
            expected_services=services,
        )
        # Negative assertion paths must fail loudly.
        with self.assertRaises(RuntimeError):
            am.assert_manifest_policy(apk, sdk_dir=self.tools["sdk"], expected_orientation="landscape")
        with self.assertRaises(RuntimeError):
            am.assert_manifest_policy(apk, sdk_dir=self.tools["sdk"], expected_package="wrong.package")
        with self.assertRaises(RuntimeError):
            am.assert_manifest_policy(apk, sdk_dir=self.tools["sdk"], expected_services=[{"name": "missing.Service"}])

    def test_theme_style_id_and_classes_dex_packaging(self):
        (self.res / "values" / "styles.xml").write_text(
            '<resources><style name="YonderTheme" parent="android:style/Theme.Material.NoActionBar">'
            '<item name="android:windowBackground">#FF000000</item></style></resources>',
            encoding="utf-8",
        )
        # Rebuild a base APK that includes styles.xml in its resources.arsc.
        for p in list(self.dir.glob("cool_cnb_yonder/*.apk")):
            p.unlink()
        apk = self.build_plain_apk()
        dex_src = self.dir / "classes.dex"
        dex_src.write_bytes(
            b"dex\n035\x00" + b"fake-dex-payload" * 32
            + b"Lcool/cnb/yonder/YonderActivity;"
            + b"Lcool/cnb/yonder/BridgeActivity;"
            + b"Lcool/cnb/yonder/TransferService;"
        )
        kwargs = dict(
            manifest_xml=apk.parent / "AndroidManifest.xml",
            res_dir=self.res,
            profile="dev",
            keystore=self.keystore,
            keystore_password="testpass123",
            theme="@style/YonderTheme",
            activity_name="cool.cnb.yonder.YonderActivity",
            has_code=True,
            extra_files={"classes.dex": dex_src},
            sdk_dir=self.tools["sdk"],
            build_tools_version=self.tools["build_tools"].name,
        )
        am.postprocess_apk_manifest(apk, **kwargs)
        am.assert_manifest_policy(
            apk,
            sdk_dir=self.tools["sdk"],
            expected_package="cool.cnb.yonder",
            expected_theme_present=True,
            expected_theme_style="style/YonderTheme",
            expected_activity_name="cool.cnb.yonder.YonderActivity",
            expected_has_code=True,
            expected_extra_files={"classes.dex": dex_src},
        )
        with zipfile.ZipFile(apk) as z:
            self.assertEqual(z.read("classes.dex"), dex_src.read_bytes())
        # Wrong theme name reference must fail the resource-ID check.
        with self.assertRaises(RuntimeError):
            am.assert_manifest_policy(
                apk, sdk_dir=self.tools["sdk"], expected_theme_style="style/OtherTheme"
            )
        # Extra transparent activity for SAF/permission bridge compiles and asserts.
        extra_act = [{
            "name": "cool.cnb.yonder.BridgeActivity",
            "exported": False,
            "theme": "@android:style/Theme.Translucent.NoTitleBar",
            "launch_mode": "standard",
            "no_history": True,
        }]
        am.postprocess_apk_manifest(
            apk,
            **{
                **kwargs,
                "extra_activities": extra_act,
                "extra_permissions": ["android.permission.POST_NOTIFICATIONS", "android.permission.FOREGROUND_SERVICE"],
            },
        )
        am.assert_manifest_policy(
            apk,
            sdk_dir=self.tools["sdk"],
            expected_activity_name="cool.cnb.yonder.YonderActivity",
            expected_extra_activities=extra_act,
            expected_extra_permissions=["android.permission.POST_NOTIFICATIONS", "android.permission.FOREGROUND_SERVICE"],
        )
        with self.assertRaises(RuntimeError):
            am.assert_manifest_policy(
                apk,
                sdk_dir=self.tools["sdk"],
                expected_extra_permissions=["android.permission.SEND_SMS"],
            )
        # find_built_classes_dex picks newest matching triple/profile build output.
        out_dir = self.dir / "target" / "aarch64-linux-android" / "release" / "build" / "farwing-android" / "abc123" / "out"
        out_dir.mkdir(parents=True)
        dex_path = out_dir / "classes.dex"
        dex_path.write_bytes(b"newest")
        other = self.dir / "target" / "aarch64-linux-android" / "debug" / "build" / "farwing-android" / "zzz" / "out" / "classes.dex"
        other.parent.mkdir(parents=True)
        other.write_bytes(b"older-other-profile")
        os.utime(other, ns=(dex_path.stat().st_mtime_ns + 10_000_000, dex_path.stat().st_mtime_ns + 10_000_000))
        found = am.find_built_classes_dex(self.dir / "target", profile="release", triple="aarch64-linux-android")
        self.assertEqual(found, dex_path)
        with self.assertRaises(RuntimeError):
            am.find_built_classes_dex(self.dir / "empty_target", profile="release", triple="aarch64-linux-android")

    def test_find_built_classes_dex_covers_hyphen_and_slash_layouts(self):
        target = self.dir / "layout_target"
        # Newest output written by Cargo in hyphen layout farwing-android-<hash>/out.
        hy_out = target / "aarch64-linux-android" / "debug" / "build" / "farwing-android-feedface12345678" / "out"
        hy_out.mkdir(parents=True)
        hy_dex = hy_out / "classes.dex"
        hy_dex.write_bytes(b"hyphen-layout-dex")
        # Older leftover in slash layout farwing-android/<hash>/out.
        sl_out = target / "aarch64-linux-android" / "debug" / "build" / "farwing-android" / "legacyhash" / "out"
        sl_out.mkdir(parents=True)
        sl_dex = sl_out / "classes.dex"
        sl_dex.write_bytes(b"slash-layout-dex")
        older = hy_dex.stat().st_mtime_ns - 60_000_000_000
        os.utime(sl_dex, ns=(older, older))
        found = am.find_built_classes_dex(target, profile="dev", triple="aarch64-linux-android")
        self.assertEqual(found, hy_dex, "hyphen-layout classes.dex must be discovered, not just slash layout")
        # Reverse mtimes: slash layout is now newer and must win in pure-mtime mode.
        future = hy_dex.stat().st_mtime_ns + 60_000_000_000
        os.utime(sl_dex, ns=(future, future))
        found2 = am.find_built_classes_dex(target, profile="dev", triple="aarch64-linux-android")
        self.assertEqual(found2, sl_dex)

    def test_resolve_classes_dex_prefers_so_embedded_dex_over_newer_stale_output(self):
        target_root = self.dir / "so_match_target"
        apk_dir = target_root / "debug" / "apk"
        apk_dir.mkdir(parents=True)
        manifest_xml = apk_dir / "AndroidManifest.xml"
        manifest_xml.write_text("<manifest/>", encoding="utf-8")
        dex_hdr = bytes([100, 101, 120, 10, 48, 51, 53, 0])  # b'dex\n035\x00'
        fresh_dex = (
            dex_hdr + b"fresh" + bytes([0]) * 40
            + b"Lcool/cnb/yonder/YonderActivity;"
            + b"Lcool/cnb/yonder/TransferService;"
            + b"setChannelName"
        )
        # .so embeds `fresh_dex` verbatim via include_bytes! (like build.rs OUT_DIR).
        so_blob = b"ELF" + bytes([170]) * 128 + fresh_dex + bytes([187]) * 128
        with zipfile.ZipFile(apk_dir / "Yonder.apk", "w") as z:
            z.writestr("lib/arm64-v8a/libfarwing_android.so", so_blob)

        stale_dir = target_root / "aarch64-linux-android" / "debug" / "build" / "farwing-android" / "stalehash" / "out"
        stale_dir.mkdir(parents=True)
        stale_dex = stale_dir / "classes.dex"
        stale_bytes = (
            dex_hdr + b"stale" + bytes([0]) * 40
            + b"Lcool/cnb/yonder/YonderActivity;"
            + b"Lcool/cnb/yonder/TransferService;"
        )
        stale_dex.write_bytes(stale_bytes)

        fresh_dir = target_root / "aarch64-linux-android" / "debug" / "build" / "farwing-android-cafebabe00112233" / "out"
        fresh_dir.mkdir(parents=True)
        fresh_path = fresh_dir / "classes.dex"
        fresh_path.write_bytes(fresh_dex)

        # Make stale DEX mtime 2 minutes NEWER than the fresh embedded DEX.
        f_mtime = fresh_path.stat().st_mtime_ns
        os.utime(stale_dex, ns=(f_mtime + 120_000_000_000, f_mtime + 120_000_000_000))

        found = am.resolve_classes_dex(manifest_xml, profile="dev")
        self.assertEqual(
            found,
            fresh_path,
            "resolve_classes_dex must prefer the DEX embedded in the APK's .so over a newer stale sibling output",
        )
        self.assertNotEqual(stale_dex.read_bytes(), found.read_bytes())

    def test_w13_w14_policy_specs_real_aapt2_assertions(self):
        (self.res / "values" / "styles.xml").write_text(
            '<resources><style name="YonderTheme" parent="android:style/Theme.Material.NoActionBar">'
            '<item name="android:windowBackground">#FF161A21</item></style></resources>',
            encoding="utf-8",
        )
        apk = self.build_plain_apk()
        dex_src = self.make_fake_dex(b"w13w14")
        am.postprocess_apk_manifest(
            apk,
            manifest_xml=apk.parent / "AndroidManifest.xml",
            res_dir=self.res,
            profile="dev",
            keystore=self.keystore,
            keystore_password="testpass123",
            sdk_dir=self.tools["sdk"],
            build_tools_version=self.tools["build_tools"].name,
            theme="@style/YonderTheme",
            extra_permissions=list(am.FGS_DATA_SYNC_PERMISSIONS),
            extra_services=[dict(am.TRANSFER_SERVICE_SPEC)],
            extra_activities=[dict(am.BRIDGE_ACTIVITY_SPEC)],
            extra_files={"classes.dex": dex_src},
        )
        am.assert_manifest_policy(
            apk,
            sdk_dir=self.tools["sdk"],
            expected_theme_style="style/YonderTheme",
            expected_activity_name="cool.cnb.yonder.YonderActivity",
            expected_has_code=True,
            expected_extra_permissions=list(am.FGS_DATA_SYNC_PERMISSIONS),
            expected_services=[dict(am.TRANSFER_SERVICE_SPEC)],
            expected_extra_activities=[dict(am.BRIDGE_ACTIVITY_SPEC)],
        )
        # Negative checks: noHistory flipped, missing configChanges, stopWithTask flipped.
        with self.assertRaises(RuntimeError):
            am.assert_manifest_policy(
                apk,
                sdk_dir=self.tools["sdk"],
                expected_extra_activities=[{**am.BRIDGE_ACTIVITY_SPEC, "no_history": True}],
            )
        with self.assertRaises(RuntimeError):
            am.assert_manifest_policy(
                apk,
                sdk_dir=self.tools["sdk"],
                expected_extra_activities=[{**am.BRIDGE_ACTIVITY_SPEC, "config_changes": ["mcc"]}],
            )
        with self.assertRaises(RuntimeError):
            am.assert_manifest_policy(
                apk,
                sdk_dir=self.tools["sdk"],
                expected_services=[{**am.TRANSFER_SERVICE_SPEC, "stop_with_task": True}],
            )

    def make_fake_dex(
        self,
        tag: bytes,
        descriptor: bytes = b"Lcool/cnb/yonder/YonderActivity;",
        extra_descriptors: tuple[bytes, ...] = (),
    ) -> Path:
        d = self.dir / "dex_fixtures"
        d.mkdir(parents=True, exist_ok=True)
        p = d / (tag.decode("ascii", errors="ignore").replace("/", "_") + ".dex")
        defaults = (
            b"Lcool/cnb/yonder/BridgeActivity;"
            b"Lcool/cnb/yonder/TransferService;"
        )
        p.write_bytes(b"dex\n035\x00" + tag + b"\x00" * 64 + descriptor + defaults + b"".join(extra_descriptors))
        return p

    def test_default_policy_declares_fgs_bridge_and_requires_dex_classes(self):
        (self.res / "values" / "styles.xml").write_text(
            '<resources><style name="YonderTheme" parent="android:style/Theme.Material.NoActionBar">'
            '<item name="android:windowBackground">#FF161A21</item></style></resources>',
            encoding="utf-8",
        )
        apk = self.build_plain_apk()
        good_dex = self.make_fake_dex(b"default-policy")
        kwargs = dict(
            manifest_xml=apk.parent / "AndroidManifest.xml",
            res_dir=self.res,
            profile="dev",
            keystore=self.keystore,
            keystore_password="testpass123",
            sdk_dir=self.tools["sdk"],
            build_tools_version=self.tools["build_tools"].name,
            theme="@style/YonderTheme",
            extra_files={"classes.dex": good_dex},
        )
        # Defaults must declare FGS/POST_NOTIFICATIONS permissions, TransferService
        # and BridgeActivity (noHistory=False) without caller extras, and assert them.
        am.postprocess_apk_manifest(apk, **kwargs)
        am.assert_manifest_policy(
            apk,
            sdk_dir=self.tools["sdk"],
            expected_activity_name="cool.cnb.yonder.YonderActivity",
            expected_has_code=True,
            expected_theme_style="style/YonderTheme",
        )

        # Missing declared component class in classes.dex must fail before touching APK.
        bad_dex = self.dir / "bad_missing_bridge.dex"
        bad_dex.write_bytes(b"dex\n035\x00bad" + b"Lcool/cnb/yonder/YonderActivity;")
        before = apk.read_bytes()
        with self.assertRaises(RuntimeError):
            am.postprocess_apk_manifest(apk, **{**kwargs, "extra_files": {"classes.dex": bad_dex}})
        self.assertEqual(apk.read_bytes(), before, "APK must remain untouched when DEX lacks components")

        # Non-DEX file under classes.dex entry name must also fail loudly.
        fake = self.dir / "not_dex.bin"
        fake.write_bytes(b"ELF" + b"x" * 64)
        with self.assertRaises(RuntimeError):
            am.postprocess_apk_manifest(apk, **{**kwargs, "extra_files": {"classes.dex": fake}})
        self.assertEqual(apk.read_bytes(), before)

    def test_resolve_classes_dex_matches_apk_abi_and_rejects_wrong_dex(self):
        # Realistic cargo-apk layout: target/<profile>/apk/Yonder.apk and
        # target/<triple>/<profile>/build/farwing-android/<hash>/out/classes.dex.
        target_root = self.dir / "fake_target"
        apk_dir = target_root / "debug" / "apk"
        apk_dir.mkdir(parents=True)
        manifest_xml = apk_dir / "AndroidManifest.xml"
        manifest_xml.write_text("<manifest/>", encoding="utf-8")
        with zipfile.ZipFile(apk_dir / "Yonder.apk", "w") as z:
            z.writestr("lib/arm64-v8a/libfarwing_android.so", b"\x7fELF")

        def write_dex(triple: str, tag: bytes) -> Path:
            out = target_root / triple / "debug" / "build" / "farwing-android" / ("h" + tag.decode()) / "out"
            out.mkdir(parents=True, exist_ok=True)
            p = out / "classes.dex"
            p.write_bytes(b"dex\n035\x00" + tag + b"Lcool/cnb/yonder/YonderActivity;")
            return p

        arm64_dex = write_dex("aarch64-linux-android", b"arm64")
        arm32_dex = write_dex("armv7-linux-androideabi", b"arm32")
        # Make arm32 newer on disk: ABI matching must still pick arm64.
        st = arm64_dex.stat().st_mtime_ns
        os.utime(arm32_dex, ns=(st + 60_000_000_000, st + 60_000_000_000))
        found = am.resolve_classes_dex(manifest_xml, profile="dev")
        self.assertEqual(found, arm64_dex, "must resolve DEX matching the APK's lib/arm64-v8a ABI, not newest overall")

        # A DEX missing the main activity class descriptor must fail loudly.
        bad_out = target_root / "aarch64-linux-android" / "debug" / "build" / "farwing-android" / "hbad" / "out"
        bad_out.mkdir(parents=True)
        bad_dex = bad_out / "classes.dex"
        bad_dex.write_bytes(b"dex\n035\x00" + b"x" * 32 + b"Lcool/cnb/yonder/OtherActivity;")
        os.utime(bad_dex, ns=(st + 120_000_000_000, st + 120_000_000_000))
        with self.assertRaises(RuntimeError):
            am.resolve_classes_dex(manifest_xml, profile="dev")

    def test_postprocess_auto_resolves_classes_dex_when_extra_files_omitted(self):
        # Regression: auto-resolved classes.dex must be written into the zip and asserted,
        # not dropped when the caller leaves extra_files=None.
        (self.res / "values" / "styles.xml").write_text(
            '<resources><style name="YonderTheme" parent="android:style/Theme.Material.NoActionBar">'
            '<item name="android:windowBackground">#FF161A21</item></style></resources>',
            encoding="utf-8",
        )
        target_root = self.dir / "auto_target"
        apk_dir = target_root / "debug" / "apk"
        apk_dir.mkdir(parents=True)
        manifest_xml = apk_dir / "AndroidManifest.xml"
        manifest_xml.write_text(
            '<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="cool.cnb.yonder">'
            '<uses-sdk android:minSdkVersion="28" android:targetSdkVersion="35"/>'
            '<application android:label="@string/app_name">'
            '<activity android:name="android.app.NativeActivity" android:exported="true"/>'
            "</application></manifest>",
            encoding="utf-8",
        )
        dex_out = target_root / "aarch64-linux-android" / "debug" / "build" / "farwing-android" / "hauto" / "out"
        dex_out.mkdir(parents=True)
        auto_dex = dex_out / "classes.dex"
        dex_bytes = (
            b"dex\n035\x00auto" + b"\x00" * 32
            + b"Lcool/cnb/yonder/YonderActivity;"
            + b"Lcool/cnb/yonder/BridgeActivity;"
            + b"Lcool/cnb/yonder/TransferService;"
        )
        auto_dex.write_bytes(dex_bytes)

        apk = apk_dir / "Yonder.apk"
        am._run(
            am._aapt_package_args(
                self.tools, manifest_xml, apk, res_dir=self.res, assets_dir=None, disable_aapt_compression=True
            ),
            cwd=apk_dir,
        )
        with zipfile.ZipFile(apk, "a") as z:
            z.writestr("lib/arm64-v8a/libfarwing_android.so", b"\x7fELF")
        am.postprocess_apk_manifest(
            apk,
            manifest_xml=manifest_xml,
            res_dir=self.res,
            profile="dev",
            keystore=self.keystore,
            keystore_password="testpass123",
            sdk_dir=self.tools["sdk"],
            build_tools_version=self.tools["build_tools"].name,
            theme="@style/YonderTheme",
            # extra_files deliberately omitted -> auto-resolution path.
        )
        with zipfile.ZipFile(apk) as z:
            self.assertEqual(z.read("classes.dex"), dex_bytes)
        am.assert_manifest_policy(
            apk,
            sdk_dir=self.tools["sdk"],
            expected_theme_style="style/YonderTheme",
            expected_activity_name="cool.cnb.yonder.YonderActivity",
            expected_has_code=True,
        )

    def test_refuses_to_swap_when_resources_table_differs(self):
        apk = self.build_plain_apk()
        before = apk.read_bytes()
        # Original was built with plain label string in resources.arsc? Original references
        # @string/app_name; build a conflicting APK whose arsc has different content by
        # passing a different res directory with modified string value.
        other_res = self.dir / "other_res"
        (other_res / "values").mkdir(parents=True)
        (other_res / "values" / "strings.xml").write_text(
            '<resources><string name="app_name">Different</string></resources>', encoding="utf-8"
        )
        with self.assertRaises(RuntimeError):
            am.postprocess_apk_manifest(
                apk,
                manifest_xml=apk.parent / "AndroidManifest.xml",
                res_dir=other_res,
                profile="dev",
                keystore=self.keystore,
                keystore_password="testpass123",
                sdk_dir=self.tools["sdk"],
                activity_name="android.app.NativeActivity",
                theme="@android:style/Theme.Material.NoActionBar",
            )
        self.assertEqual(apk.read_bytes(), before, "APK left untouched when preconditions fail")


if __name__ == "__main__":
    unittest.main()
