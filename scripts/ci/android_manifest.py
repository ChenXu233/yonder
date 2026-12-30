#!/usr/bin/env python3
"""Deterministic AndroidManifest post-processing and `aapt2` policy assertions.

cargo-apk 0.10 / ndk-build 0.10 only serialize a fixed subset of manifest fields
(no `allowBackup`, no `<service>`, etc.). ndk-build writes a plain-text
`AndroidManifest.xml` next to the APK and compiles it with legacy `aapt package`
plus the same `-I android.jar`, `-0 ""` (debug), `-S res`, `-A assets` arguments.

This module reuses that untouched plain-text manifest as input, applies the
Yonder policy on an XML tree, recompiles with `aapt` using the exact same
arguments, verifies that `resources.arsc` (and `res/*` entries) are byte-for-byte
identical to the built APK so every resource ID still matches, swaps only
`AndroidManifest.xml` inside the APK zip (dropping stale v1 signature entries),
then runs `zipalign` and `apksigner sign`/`verify` and asserts the compiled binary
manifest through `aapt2 dump xmltree --file AndroidManifest.xml`.

Only Python stdlib and Android SDK build-tools are used. Running it repeatedly is
idempotent because the original plain-text `AndroidManifest.xml` is never edited.
"""
from __future__ import annotations

import argparse
import os
import re
import shutil
import subprocess
import tempfile
import xml.etree.ElementTree as ET
import zipfile
from dataclasses import dataclass, field
from pathlib import Path

ANDROID_NS = "http://schemas.android.com/apk/res/android"
ET.register_namespace("android", ANDROID_NS)

ROOT = Path(__file__).resolve().parents[2]
DEFAULT_NATIVE_DIR = ROOT / "android" / "native"

# Policy defaults applied by postprocess_apk_manifest so cargo-apk CLI, CI and
# the release build script all assert the exact same manifest contract.
DEFAULT_THEME = "@style/YonderTheme"
DEFAULT_ORIENTATION = "fullUser"
DEFAULT_ACTIVITY_NAME = "cool.cnb.yonder.YonderActivity"
DEFAULT_CONFIG_CHANGES = (
    "orientation",
    "keyboard",
    "keyboardHidden",
    "navigation",
    "screenSize",
    "screenLayout",
    "smallestScreenSize",
    "uiMode",
    "density",
    "fontScale",
    "locale",
    "layoutDirection",
    "colorMode",
)

# Extra components/permissions that cargo-apk cannot express in Cargo.toml.
# Extended alongside their Java implementations; asserted via aapt2 on every build.
FGS_DATA_SYNC_PERMISSIONS = (
    "android.permission.POST_NOTIFICATIONS",
    "android.permission.FOREGROUND_SERVICE",
    "android.permission.FOREGROUND_SERVICE_DATA_SYNC",
)
TRANSFER_SERVICE_SPEC: dict = {
    "name": "cool.cnb.yonder.TransferService",
    "exported": False,
    "foreground_service_type": "dataSync",
    "stop_with_task": False,
}
# BridgeActivity must NOT set noHistory=true: launching an external SAF picker would
# destroy the proxy and lose onActivityResult.
BRIDGE_ACTIVITY_SPEC: dict = {
    "name": "cool.cnb.yonder.BridgeActivity",
    "exported": False,
    "theme": "@android:style/Theme.Translucent.NoTitleBar",
    "exclude_from_recents": True,
    "no_history": False,
    "config_changes": ["orientation", "screenSize", "keyboardHidden", "uiMode"],
}

POLICY_EXTRA_PERMISSIONS: tuple[str, ...] = FGS_DATA_SYNC_PERMISSIONS
POLICY_EXTRA_SERVICES: tuple[dict, ...] = (TRANSFER_SERVICE_SPEC,)
POLICY_EXTRA_ACTIVITIES: tuple[dict, ...] = (BRIDGE_ACTIVITY_SPEC,)

LAUNCH_MODE_VALUES = {
    "standard": 0,
    "singleTop": 1,
    "singleTask": 2,
    "singleInstance": 3,
    "singleInstancePerTask": 4,
}

SCREEN_ORIENTATION_VALUES = {
    "unspecified": -1,
    "landscape": 0,
    "portrait": 1,
    "user": 2,
    "behind": 3,
    "sensorLandscape": 4,
    "sensorPortrait": 5,
    "reverseLandscape": 6,
    "reversePortrait": 7,
    "sensor": 8,
    "fullSensor": 10,
    "userLandscape": 11,
    "userPortrait": 12,
    "fullUser": 13,
    "locked": 14,
}

CONFIG_CHANGE_BITS = {
    "mcc": 0x00000001,
    "mnc": 0x00000002,
    "locale": 0x00000004,
    "touchscreen": 0x00000008,
    "keyboard": 0x00000010,
    "keyboardHidden": 0x00000020,
    "navigation": 0x00000040,
    "orientation": 0x00000080,
    "screenLayout": 0x00000100,
    "uiMode": 0x00000200,
    "screenSize": 0x00000400,
    "smallestScreenSize": 0x00000800,
    "density": 0x00001000,
    "layoutDirection": 0x00002000,
    "colorMode": 0x00004000,
    "fontScale": 0x40000000,
}

FOREGROUND_SERVICE_BITS = {
    "dataSync": 0x00000001,
    "mediaPlayback": 0x00000002,
    "phoneCall": 0x00000004,
    "location": 0x00000008,
    "connectedDevice": 0x00000010,
    "mediaProjection": 0x00000020,
    "camera": 0x00000040,
    "microphone": 0x00000080,
    "health": 0x00000100,
    "remoteMessaging": 0x00000200,
    "shortService": 0x00000800,
    "systemExempted": 0x00000400,
    "specialUse": 0x40000000,
}


def _run(command: list[str], *, cwd: Path | None = None, secret: str | None = None) -> subprocess.CompletedProcess:
    display = [("pass:***" if secret and arg == f"pass:{secret}" else arg) for arg in command]
    proc = subprocess.run(command, cwd=cwd, capture_output=True)
    if proc.returncode != 0:
        out = proc.stdout.decode("utf-8", errors="replace")
        err = proc.stderr.decode("utf-8", errors="replace")
        if secret:
            out = out.replace(secret, "***")
            err = err.replace(secret, "***")
        raise RuntimeError(
            f"command failed ({proc.returncode}): {' '.join(display)}\n{out}\n{err}"
        )
    return proc


def _version_key(name: str) -> tuple:
    parts = re.split(r"[.-]", name)
    return tuple((0, int(p)) if p.isdigit() else (1, p) for p in parts)


def resolve_sdk_dir(sdk_dir: Path | None = None, env: dict[str, str] | None = None) -> Path:
    env = env if env is not None else os.environ
    candidate = sdk_dir or env.get("ANDROID_HOME") or env.get("ANDROID_SDK_ROOT")
    if not candidate:
        raise RuntimeError("ANDROID_HOME / ANDROID_SDK_ROOT is not set and sdk_dir was not given")
    path = Path(candidate)
    if not path.is_dir():
        raise RuntimeError(f"Android SDK directory not found: {path}")
    return path


def find_sdk_tools(
    sdk_dir: Path | None = None,
    *,
    build_tools_version: str | None = None,
    target_sdk_version: int | None = None,
    env: dict[str, str] | None = None,
) -> dict:
    sdk = resolve_sdk_dir(sdk_dir, env)
    bt_root = sdk / "build-tools"
    if build_tools_version:
        bt = bt_root / build_tools_version
    else:
        candidates = [p for p in bt_root.iterdir() if p.is_dir()] if bt_root.is_dir() else []
        if not candidates:
            raise RuntimeError(f"no build-tools installed under {bt_root}")
        bt = max(candidates, key=lambda p: _version_key(p.name))

    exe = ".exe" if os.name == "nt" else ""
    tool_names = {
        "aapt": f"aapt{exe}",
        "aapt2": f"aapt2{exe}",
        "zipalign": f"zipalign{exe}",
        "apksigner": "apksigner.bat" if os.name == "nt" else "apksigner",
    }
    tools = {"sdk": sdk, "build_tools": bt}
    missing = []
    for key, filename in tool_names.items():
        path = bt / filename
        if path.is_file():
            tools[key] = path
        else:
            missing.append(str(path))
    if missing:
        raise RuntimeError(f"missing Android build-tools binaries: {missing}")

    platforms = sdk / "platforms"
    jar = None
    if target_sdk_version is not None:
        candidate = platforms / f"android-{target_sdk_version}" / "android.jar"
        if candidate.is_file():
            jar = candidate
    if jar is None:
        jars = sorted(
            (p for p in platforms.glob("android-*/android.jar") if p.is_file()),
            key=lambda p: int(p.parent.name.split("-", 1)[1]) if p.parent.name.split("-", 1)[1].isdigit() else 0,
        )
        jar = jars[-1] if jars else None
    if jar is None:
        raise RuntimeError(f"no android.jar found under {platforms}")
    tools["android_jar"] = jar
    return tools


def _cmd_prefix(tool: Path) -> list[str]:
    if os.name == "nt" and tool.suffix.lower() in {".bat", ".cmd"}:
        return ["cmd.exe", "/c", str(tool)]
    return [str(tool)]


def _android_attr(name: str) -> str:
    return f"{{{ANDROID_NS}}}{name}"


def parse_config_changes(value: str | list[str] | tuple[str, ...]) -> int:
    if isinstance(value, (list, tuple)):
        names = value
    elif isinstance(value, str) and ("|" in value):
        names = [part.strip() for part in value.split("|") if part.strip()]
    elif isinstance(value, str):
        text = value.strip()
        if text.startswith("0x") or text.lstrip("-").isdigit():
            return int(text, 0)
        if not text:
            return 0
        if text not in CONFIG_CHANGE_BITS:
            raise RuntimeError(f"unknown configChanges flag: {text}")
        return CONFIG_CHANGE_BITS[text]
    else:
        raise RuntimeError(f"unsupported configChanges value: {value!r}")
    mask = 0
    for name in names:
        if name not in CONFIG_CHANGE_BITS:
            raise RuntimeError(f"unknown configChanges flag: {name}")
        mask |= CONFIG_CHANGE_BITS[name]
    return mask


def decode_enum(value: str | None, table: dict[str, int]) -> int | None:
    if value is None:
        return None
    text = value.strip()
    if text.startswith("0x") or text.lstrip("-").isdigit():
        return int(text, 0)
    if text in table:
        return table[text]
    raise RuntimeError(f"cannot decode enum value: {value!r}")


def apply_manifest_policy(
    root: ET.Element,
    *,
    theme: str | None = None,
    orientation: str | None = None,
    config_changes: str | list[str] | tuple[str, ...] | None = None,
    launch_mode: str = "singleTask",
    activity_name: str | None = None,
    has_code: bool | None = None,
    extra_permissions: list[str] | tuple[str, ...] = (),
    extra_services: list[dict] | tuple[dict, ...] = (),
    extra_activities: list[dict] | tuple[dict, ...] = (),
) -> ET.Element:
    """Mutate and return the parsed plain-text manifest tree."""
    app = root.find("application")
    if app is None:
        raise RuntimeError("AndroidManifest has no <application> element")
    app.set(_android_attr("allowBackup"), "false")
    # W-03 BackBridge relies on OnBackInvokedDispatcher: explicitly opt in so
    # Android 13+/OEM builds never fall back to legacy KEYCODE_BACK-only dispatch.
    app.set(_android_attr("enableOnBackInvokedCallback"), "true")
    if theme is not None:
        app.set(_android_attr("theme"), theme)
    if has_code is not None:
        app.set(_android_attr("hasCode"), "true" if has_code else "false")

    existing_permissions = {
        p.get(_android_attr("name"))
        for p in root.findall("uses-permission")
        if p.get(_android_attr("name"))
    }
    insert_at = list(root).index(app)
    for perm in extra_permissions:
        if perm not in existing_permissions:
            element = ET.Element("uses-permission", {_android_attr("name"): perm})
            root.insert(insert_at, element)
            insert_at += 1
            existing_permissions.add(perm)

    activities = app.findall("activity")
    if not activities:
        raise RuntimeError("AndroidManifest has no <activity> element")
    main_activity = next(
        (a for a in activities if a.get(_android_attr("name")) == "android.app.NativeActivity"),
        activities[0],
    )
    main_activity.set(_android_attr("launchMode"), launch_mode)
    if activity_name is not None:
        main_activity.set(_android_attr("name"), activity_name)
    if orientation is not None:
        main_activity.set(_android_attr("screenOrientation"), orientation)
    if config_changes is not None:
        if isinstance(config_changes, (list, tuple)):
            main_activity.set(_android_attr("configChanges"), "|".join(config_changes))
        else:
            main_activity.set(_android_attr("configChanges"), config_changes)

    existing_services = {
        s.get(_android_attr("name")): s for s in app.findall("service")
    }
    for spec in extra_services:
        name = spec.get("name")
        if not name:
            raise RuntimeError(f"extra service without name: {spec!r}")
        if name in existing_services:
            app.remove(existing_services[name])
        attrs = {_android_attr("name"): name}
        exported = spec.get("exported", False)
        attrs[_android_attr("exported")] = "true" if exported else "false"
        if spec.get("foreground_service_type"):
            fst = spec["foreground_service_type"]
            attrs[_android_attr("foregroundServiceType")] = "|".join(fst) if isinstance(fst, (list, tuple)) else fst
        if spec.get("permission"):
            attrs[_android_attr("permission")] = spec["permission"]
        if spec.get("stop_with_task") is not None:
            attrs[_android_attr("stopWithTask")] = "true" if spec["stop_with_task"] else "false"
        app.append(ET.Element("service", attrs))

    existing_acts = {a.get(_android_attr("name")): a for a in app.findall("activity")}
    for spec in extra_activities:
        name = spec.get("name")
        if not name:
            raise RuntimeError(f"extra activity without name: {spec!r}")
        if name in existing_acts:
            app.remove(existing_acts[name])
        attrs = {_android_attr("name"): name}
        attrs[_android_attr("exported")] = "true" if spec.get("exported", False) else "false"
        key_map = {
            "theme": "theme",
            "launch_mode": "launchMode",
            "orientation": "screenOrientation",
            "task_affinity": "taskAffinity",
            "exclude_from_recents": "excludeFromRecents",
            "no_history": "noHistory",
            "config_changes": "configChanges",
        }
        for spec_key, xml_key in key_map.items():
            val = spec.get(spec_key)
            if val is None:
                continue
            if isinstance(val, bool):
                attrs[_android_attr(xml_key)] = "true" if val else "false"
            elif spec_key == "config_changes" and isinstance(val, (list, tuple)):
                attrs[_android_attr(xml_key)] = "|".join(val)
            else:
                attrs[_android_attr(xml_key)] = str(val)
        el = ET.Element("activity", attrs)
        for ifilter in spec.get("intent_filters", ()):
            filt = ET.SubElement(el, "intent-filter")
            for action in ifilter.get("actions", ()):
                ET.SubElement(filt, "action", {_android_attr("name"): action})
            for cat in ifilter.get("categories", ()):
                ET.SubElement(filt, "category", {_android_attr("name"): cat})
            for scheme in ifilter.get("data_schemes", ()):
                ET.SubElement(filt, "data", {_android_attr("scheme"): scheme})
        app.append(el)
    return root


def _aapt_package_args(
    tools: dict,
    manifest_path: Path,
    out_apk: Path,
    *,
    res_dir: Path | None,
    assets_dir: Path | None,
    disable_aapt_compression: bool,
) -> list[str]:
    args = [
        str(tools["aapt"]),
        "package",
        "-f",
        "-F",
        str(out_apk),
        "-M",
        str(manifest_path),
        "-I",
        str(tools["android_jar"]),
    ]
    if disable_aapt_compression:
        args += ["-0", ""]
    if res_dir is not None:
        args += ["-S", str(res_dir)]
    if assets_dir is not None:
        args += ["-A", str(assets_dir)]
    return args


def _strip_signature_entries(name: str) -> bool:
    upper = name.upper()
    if not upper.startswith("META-INF/"):
        return False
    tail = upper[len("META-INF/"):]
    return tail == "MANIFEST.MF" or tail.endswith((".SF", ".RSA", ".DSA", ".EC"))


def postprocess_apk_manifest(
    apk_path: Path,
    *,
    manifest_xml: Path | None = None,
    res_dir: Path | None = None,
    assets_dir: Path | None = None,
    profile: str = "dev",
    sdk_dir: Path | None = None,
    build_tools_version: str | None = None,
    keystore: Path | None = None,
    keystore_password: str | None = None,
    key_alias: str | None = None,
    env: dict[str, str] | None = None,
    theme: str | None = DEFAULT_THEME,
    orientation: str | None = DEFAULT_ORIENTATION,
    config_changes: str | list[str] | tuple[str, ...] | None = DEFAULT_CONFIG_CHANGES,
    activity_name: str | None = None,
    has_code: bool | None = None,
    extra_files: dict[str, Path] | None = None,
    extra_permissions: list[str] | tuple[str, ...] = (),
    extra_services: list[dict] | tuple[dict, ...] = (),
    extra_activities: list[dict] | tuple[dict, ...] = (),
) -> Path:
    """Post-process `apk_path` in place, leaving it aligned, signed and verified."""
    env = env if env is not None else os.environ
    apk_path = Path(apk_path)
    manifest_xml = Path(manifest_xml) if manifest_xml else apk_path.parent / "AndroidManifest.xml"
    if not manifest_xml.is_file():
        raise RuntimeError(f"plain-text manifest not found: {manifest_xml}")

    source = manifest_xml.read_bytes()
    source_text = source.decode("utf-8")
    target_sdk_match = re.search(r'android:targetSdkVersion="(\d+)"', source_text)
    target_sdk = int(target_sdk_match.group(1)) if target_sdk_match else None
    tools = find_sdk_tools(
        sdk_dir, build_tools_version=build_tools_version, target_sdk_version=target_sdk, env=env
    )

    if res_dir is None and (DEFAULT_NATIVE_DIR / "res").is_dir():
        res_dir = DEFAULT_NATIVE_DIR / "res"

    profile_env_prefix = f"CARGO_APK_{profile.upper().replace('-', '_')}_KEYSTORE"
    ks = keystore or (Path(env[profile_env_prefix]) if env.get(profile_env_prefix) else None)
    ks_pw = keystore_password
    if ks_pw is None:
        ks_pw = env.get(f"{profile_env_prefix}_PASSWORD")
    if ks is None:
        if profile != "dev":
            raise RuntimeError("release manifest post-processing requires release keystore and password")
        ks = Path.home() / ".android" / "debug.keystore"
    if ks_pw is None:
        if profile != "dev":
            raise RuntimeError(f"missing {profile_env_prefix}_PASSWORD for release signing")
        ks_pw = "android"
    ks = Path(ks)
    if not ks.is_file():
        raise RuntimeError(f"keystore file not found: {ks}")

    tree = ET.fromstring(source)
    expected_package = tree.get("package")
    if activity_name is None:
        main_act = next(iter(tree.findall("application/activity")), None)
        current_name = main_act.get(_android_attr("name")) if main_act is not None else None
        if current_name and current_name != "android.app.NativeActivity":
            activity_name = current_name
        else:
            activity_name = DEFAULT_ACTIVITY_NAME

    merged_permissions = list(dict.fromkeys([*POLICY_EXTRA_PERMISSIONS, *extra_permissions]))
    merged_services = _merge_named_specs(POLICY_EXTRA_SERVICES, extra_services)
    merged_activities = _merge_named_specs(POLICY_EXTRA_ACTIVITIES, extra_activities)

    resolved_extra_files = dict(extra_files or {})
    if activity_name != "android.app.NativeActivity":
        if has_code is None:
            has_code = True
        if "classes.dex" not in resolved_extra_files:
            resolved_extra_files["classes.dex"] = resolve_classes_dex(
                manifest_xml,
                profile=profile,
                activity_name=activity_name,
            )

    # Fail before touching the APK if classes.dex is missing or lacks any class
    # declared in <activity>/<service> (main activity + extra components). This
    # guarantees PathClassLoader can load every declared component on-device.
    if "classes.dex" in resolved_extra_files:
        dex_path = Path(resolved_extra_files["classes.dex"])
        if not dex_path.is_file():
            raise RuntimeError(f"extra APK entry source missing: {dex_path} for classes.dex")
        dex_bytes = dex_path.read_bytes()
        if not dex_bytes.startswith(b"dex\n"):
            raise RuntimeError(f"classes.dex source is not a DEX file: {dex_path}")
        component_names: list[str] = []
        if activity_name and activity_name != "android.app.NativeActivity":
            component_names.append(activity_name)
        component_names.extend(spec["name"] for spec in merged_services)
        component_names.extend(spec["name"] for spec in merged_activities)
        for comp_name in component_names:
            resolved_name = expected_package + comp_name if (comp_name.startswith(".") and expected_package) else comp_name
            descriptor = ("L" + resolved_name.replace(".", "/") + ";").encode("utf-8")
            if descriptor not in dex_bytes:
                raise RuntimeError(
                    f"classes.dex {dex_path} lacks declared component {resolved_name} descriptor {descriptor!r}"
                )

    apply_manifest_policy(
        tree,
        theme=theme,
        orientation=orientation,
        config_changes=config_changes,
        activity_name=activity_name,
        has_code=has_code,
        extra_permissions=merged_permissions,
        extra_services=merged_services,
        extra_activities=merged_activities,
    )
    augmented_xml = ET.tostring(tree, encoding="utf-8", xml_declaration=True)

    with tempfile.TemporaryDirectory(prefix="yonder-manifest-") as tmp_name:
        tmp = Path(tmp_name)
        patched_xml = tmp / "AndroidManifest.xml"
        patched_xml.write_bytes(augmented_xml)
        recompiled_apk = tmp / "recompiled.apk"
        _run(
            _aapt_package_args(
                tools,
                patched_xml,
                recompiled_apk,
                res_dir=res_dir,
                assets_dir=assets_dir,
                disable_aapt_compression=(profile == "dev"),
            ),
            cwd=tmp,
        )

        with zipfile.ZipFile(apk_path) as orig_zip, zipfile.ZipFile(recompiled_apk) as new_zip:
            orig_names = set(orig_zip.namelist())
            for required in ("AndroidManifest.xml", "resources.arsc"):
                if required not in orig_names:
                    raise RuntimeError(f"original APK is missing {required}: {apk_path}")
            if new_zip.read("resources.arsc") != orig_zip.read("resources.arsc"):
                raise RuntimeError(
                    "recompiled resources.arsc differs from built APK; refusing to swap manifest"
                )
            new_names = set(new_zip.namelist())
            for info in orig_zip.infolist():
                if info.filename.startswith("res/") or (assets_dir is not None and info.filename.startswith("assets/")):
                    if info.filename not in new_names or new_zip.read(info.filename) != orig_zip.read(info.filename):
                        raise RuntimeError(f"recompiled resource {info.filename} differs from built APK")

        for entry_name, src_file in resolved_extra_files.items():
            if not Path(src_file).is_file():
                raise RuntimeError(f"extra APK entry source missing: {src_file} for {entry_name}")

        with zipfile.ZipFile(apk_path) as orig_zip, zipfile.ZipFile(recompiled_apk) as new_zip:
            unaligned_apk = tmp / "patched-unaligned.apk"
            with zipfile.ZipFile(unaligned_apk, "w") as out_zip:
                for info in orig_zip.infolist():
                    if (
                        info.filename == "AndroidManifest.xml"
                        or info.filename in resolved_extra_files
                        or _strip_signature_entries(info.filename)
                    ):
                        continue
                    clone = zipfile.ZipInfo(info.filename, date_time=info.date_time)
                    clone.compress_type = info.compress_type
                    clone.comment = info.comment
                    clone.extra = info.extra
                    clone.internal_attr = info.internal_attr
                    clone.external_attr = info.external_attr
                    clone.create_system = info.create_system
                    out_zip.writestr(clone, orig_zip.read(info.filename))
                manifest_info = orig_zip.getinfo("AndroidManifest.xml")
                clone = zipfile.ZipInfo("AndroidManifest.xml", date_time=manifest_info.date_time)
                clone.compress_type = manifest_info.compress_type
                clone.external_attr = manifest_info.external_attr
                out_zip.writestr(clone, new_zip.read("AndroidManifest.xml"))
                for entry_name, src_file in resolved_extra_files.items():
                    out_zip.writestr(entry_name, Path(src_file).read_bytes(), compress_type=zipfile.ZIP_DEFLATED)

        aligned_apk = tmp / "patched-aligned.apk"
        _run([str(tools["zipalign"]), "-f", "4", str(unaligned_apk), str(aligned_apk)], cwd=tmp)

        sign_cmd = [
            *_cmd_prefix(tools["apksigner"]),
            "sign",
            "--ks",
            str(ks),
            "--ks-pass",
            f"pass:{ks_pw}",
        ]
        if key_alias:
            sign_cmd += ["--ks-key-alias", key_alias]
        sign_cmd.append(str(aligned_apk))
        _run(sign_cmd, cwd=tmp, secret=ks_pw)
        _run(
            [*_cmd_prefix(tools["apksigner"]), "verify", str(aligned_apk)],
            cwd=tmp,
            secret=ks_pw,
        )

        assert_manifest_policy(
            aligned_apk,
            aapt2=tools["aapt2"],
            expected_package=expected_package,
            expected_launch_mode="singleTask",
            expected_orientation=orientation,
            required_config_changes=config_changes if config_changes is not None else (),
            expected_theme_present=(theme is not None),
            expected_theme_style=(f"style/{theme.removeprefix('@style/')}" if theme and theme.startswith("@style/") else None),
            expected_activity_name=activity_name,
            expected_has_code=has_code,
            expected_extra_files=resolved_extra_files,
            expected_extra_permissions=merged_permissions,
            expected_services=merged_services,
            expected_extra_activities=merged_activities,
        )
        shutil.copyfile(aligned_apk, apk_path)
    return apk_path


@dataclass
class XmlNode:
    tag: str
    attrs: dict[str, str] = field(default_factory=dict)
    children: list["XmlNode"] = field(default_factory=list)

    def child(self, tag: str) -> "XmlNode | None":
        return next((c for c in self.children if c.tag == tag), None)

    def children_named(self, tag: str) -> list["XmlNode"]:
        return [c for c in self.children if c.tag == tag]

    def attr(self, name: str, default: str | None = None) -> str | None:
        return self.attrs.get(name, default)


def parse_xmltree(text: str) -> XmlNode:
    """Parse `aapt2 dump xmltree --file AndroidManifest.xml` output into a tree."""
    root = XmlNode(tag="__root__")
    stack: list[tuple[int, XmlNode]] = [(-1, root)]
    for raw_line in text.splitlines():
        line = raw_line.rstrip("\r")
        stripped = line.lstrip(" ")
        indent = len(line) - len(stripped)
        if stripped.startswith("E: "):
            tag = stripped[3:].split(" ", 1)[0]
            node = XmlNode(tag=tag)
            while len(stack) > 1 and stack[-1][0] >= indent:
                stack.pop()
            stack[-1][1].children.append(node)
            stack.append((indent, node))
        elif stripped.startswith("A: ") and len(stack) > 1:
            body = stripped[3:]
            if "=" not in body:
                continue
            left, right = body.split("=", 1)
            left = left.split("(0x", 1)[0]
            name = left.rsplit(":", 1)[-1]
            right = right.strip()
            main_part = right.split(" (Raw: ", 1)[0].strip()
            if main_part.startswith('"') and main_part.endswith('"') and len(main_part) >= 2:
                value = main_part[1:-1]
            else:
                value = main_part
            stack[-1][1].attrs[name] = value
    manifests = root.children_named("manifest")
    if not manifests:
        raise RuntimeError("aapt2 xmltree dump contains no <manifest> element")
    return manifests[0]


def assert_manifest_policy(
    apk_path: Path,
    *,
    aapt2: Path | None = None,
    sdk_dir: Path | None = None,
    expected_package: str | None = None,
    expected_launch_mode: str = "singleTask",
    expected_orientation: str | None = None,
    required_config_changes: str | list[str] | tuple[str, ...] = (),
    expected_theme_present: bool = True,
    expected_theme_style: str | None = None,
    expected_activity_name: str | None = None,
    expected_has_code: bool | None = None,
    expected_extra_files: dict[str, Path] | None = None,
    expected_extra_permissions: list[str] | tuple[str, ...] = (),
    expected_services: list[dict] | tuple[dict, ...] = (),
    expected_extra_activities: list[dict] | tuple[dict, ...] = (),
) -> XmlNode:
    apk_path = Path(apk_path)
    if aapt2 is None:
        tools = find_sdk_tools(sdk_dir)
        aapt2 = tools["aapt2"]
    dump = _run([str(aapt2), "dump", "xmltree", "--file", "AndroidManifest.xml", str(apk_path)])
    root = parse_xmltree(dump.stdout.decode("utf-8", errors="replace"))

    if expected_package is not None and root.attr("package") != expected_package:
        raise RuntimeError(f"manifest package {root.attr('package')!r} != {expected_package!r}")
    app = root.child("application")
    if app is None:
        raise RuntimeError("compiled manifest has no <application>")
    if app.attr("allowBackup") != "false":
        raise RuntimeError(f"expected android:allowBackup=false, got {app.attr('allowBackup')!r}")
    if app.attr("enableOnBackInvokedCallback") != "true":
        raise RuntimeError(
            "expected android:enableOnBackInvokedCallback=true, "
            f"got {app.attr('enableOnBackInvokedCallback')!r}"
        )
    if expected_theme_present and not (app.attr("theme") or "").startswith("@"):
        raise RuntimeError(f"expected custom android:theme resource reference, got {app.attr('theme')!r}")
    if expected_has_code is not None and (app.attr("hasCode") == "true") != expected_has_code:
        raise RuntimeError(f"expected hasCode={expected_has_code}, got {app.attr('hasCode')!r}")
    if expected_theme_style is not None:
        res_dump = _run([str(aapt2), "dump", "resources", str(apk_path)]).stdout.decode("utf-8", errors="replace")
        style_ref = expected_theme_style if "/" in expected_theme_style else f"style/{expected_theme_style}"
        match = re.search(rf"resource\s+(0x[0-9a-fA-F]+)\s+{re.escape(style_ref)}\b", res_dump)
        if not match:
            raise RuntimeError(f"resource {style_ref} not found in aapt2 dump resources")
        want_ref = f"@{match.group(1).lower()}"
        got_ref = (app.attr("theme") or "").lower()
        if got_ref != want_ref:
            raise RuntimeError(f"theme resource ref {got_ref} != {style_ref} id {want_ref}")

    activities = app.children_named("activity")
    activity = next(
        (a for a in activities if a.attr("name") == "android.app.NativeActivity"),
        app.child("activity"),
    )
    if activity is None:
        raise RuntimeError("compiled manifest has no <activity>")
    if expected_activity_name is not None and activity.attr("name") != expected_activity_name:
        raise RuntimeError(f"activity name {activity.attr('name')!r} != {expected_activity_name!r}")
    got_launch = decode_enum(activity.attr("launchMode"), LAUNCH_MODE_VALUES)
    want_launch = decode_enum(expected_launch_mode, LAUNCH_MODE_VALUES)
    if got_launch != want_launch:
        raise RuntimeError(f"expected launchMode {expected_launch_mode}, got {activity.attr('launchMode')!r}")

    if expected_orientation is not None:
        got_orient = decode_enum(activity.attr("screenOrientation"), SCREEN_ORIENTATION_VALUES)
        want_orient = decode_enum(expected_orientation, SCREEN_ORIENTATION_VALUES)
        if got_orient != want_orient:
            raise RuntimeError(f"expected screenOrientation {expected_orientation}, got {activity.attr('screenOrientation')!r}")

    if required_config_changes:
        got_mask = parse_config_changes(activity.attr("configChanges") or "0")
        want_mask = parse_config_changes(
            list(required_config_changes) if isinstance(required_config_changes, tuple) else required_config_changes
        )
        missing = want_mask & ~got_mask
        if missing:
            raise RuntimeError(
                f"configChanges {activity.attr('configChanges')!r} is missing required flags mask {hex(missing)}"
            )

    activities_by_name = {a.attr("name"): a for a in activities}
    for spec in expected_extra_activities:
        name = spec["name"]
        act = activities_by_name.get(name)
        if act is None:
            raise RuntimeError(f"expected <activity android:name=\"{name}\"> is missing")
        if (act.attr("exported", "false") == "true") != bool(spec.get("exported", False)):
            raise RuntimeError(f"extra activity {name} exported mismatch")
        if spec.get("theme") and not (act.attr("theme") or "").startswith("@"):
            raise RuntimeError(f"extra activity {name} missing theme resource reference")
        if spec.get("launch_mode"):
            got_lm = decode_enum(act.attr("launchMode"), LAUNCH_MODE_VALUES)
            want_lm = decode_enum(spec["launch_mode"], LAUNCH_MODE_VALUES)
            if got_lm != want_lm:
                raise RuntimeError(f"extra activity {name} launchMode {act.attr('launchMode')} != {spec['launch_mode']}")
        if spec.get("orientation"):
            got_orient = decode_enum(act.attr("screenOrientation"), SCREEN_ORIENTATION_VALUES)
            want_orient = decode_enum(spec["orientation"], SCREEN_ORIENTATION_VALUES)
            if got_orient != want_orient:
                raise RuntimeError(
                    f"extra activity {name} screenOrientation {act.attr('screenOrientation')} != {spec['orientation']}"
                )
        if spec.get("config_changes"):
            got_cc = parse_config_changes(act.attr("configChanges") or "0")
            want_cc = parse_config_changes(spec["config_changes"])
            if got_cc & want_cc != want_cc:
                raise RuntimeError(
                    f"extra activity {name} configChanges {hex(got_cc)} missing {hex(want_cc & ~got_cc)}"
                )
        for flag_key, attr_name in (("no_history", "noHistory"), ("exclude_from_recents", "excludeFromRecents")):
            if flag_key in spec:
                got_flag = act.attr(attr_name) == "true"
                if got_flag != bool(spec[flag_key]):
                    raise RuntimeError(f"extra activity {name} {attr_name}={got_flag} != {spec[flag_key]}")

    declared_permissions = {
        p.attr("name")
        for tag in ("uses-permission", "uses-permission-sdk-23")
        for p in root.children_named(tag)
    }
    for perm in expected_extra_permissions:
        if perm not in declared_permissions:
            raise RuntimeError(f"expected <uses-permission android:name=\"{perm}\"> is missing")

    services = {s.attr("name"): s for s in app.children_named("service")}
    for spec in expected_services:
        name = spec["name"]
        svc = services.get(name)
        if svc is None:
            raise RuntimeError(f"expected <service android:name=\"{name}\"> is missing")
        exported = svc.attr("exported", "false") == "true"
        want_exported = bool(spec.get("exported", False))
        if exported != want_exported:
            raise RuntimeError(f"service {name} exported={exported}, expected {want_exported}")
        if spec.get("stop_with_task") is not None:
            got_swt = svc.attr("stopWithTask") == "true"
            if got_swt != bool(spec["stop_with_task"]):
                raise RuntimeError(f"service {name} stopWithTask={got_swt} != {spec['stop_with_task']}")
        if spec.get("foreground_service_type"):
            got_fst = decode_enum(svc.attr("foregroundServiceType"), FOREGROUND_SERVICE_BITS) or 0
            raw_fst = spec["foreground_service_type"]
            if isinstance(raw_fst, (list, tuple)):
                want_fst = 0
                for item in raw_fst:
                    want_fst |= FOREGROUND_SERVICE_BITS[item]
            else:
                want_fst = (
                    decode_enum(raw_fst, FOREGROUND_SERVICE_BITS)
                    if "|" not in raw_fst
                    else sum(FOREGROUND_SERVICE_BITS[p] for p in raw_fst.split("|"))
                )
            if (got_fst & want_fst) != want_fst:
                raise RuntimeError(f"service {name} foregroundServiceType {hex(got_fst)} missing {hex(want_fst)}")

    if expected_extra_files:
        with zipfile.ZipFile(apk_path) as z:
            names = set(z.namelist())
            for entry_name, src_file in expected_extra_files.items():
                if entry_name not in names:
                    raise RuntimeError(f"APK is missing expected entry {entry_name}")
                if z.read(entry_name) != Path(src_file).read_bytes():
                    raise RuntimeError(f"APK extra entry {entry_name} content mismatch")

    return root


def _merge_named_specs(defaults: tuple[dict, ...] | list[dict], extra: list[dict] | tuple[dict, ...]) -> list[dict]:
    by_name: dict[str, dict] = {}
    order: list[str] = []
    for spec in [*defaults, *extra]:
        name = spec.get("name")
        if not name:
            raise RuntimeError(f"policy spec without name: {spec!r}")
        if name not in by_name:
            order.append(name)
        by_name[name] = spec
    return [by_name[name] for name in order]


def find_built_classes_dex(
    target_dir: Path,
    *,
    profile: str = "dev",
    triple: str | None = None,
    so_blobs: list[bytes] | None = None,
) -> Path:
    """Locate classes.dex produced by build.rs (javac + D8) for a profile/triple.

    `profile` is the cargo-apk profile name ("dev" maps to Cargo's "debug" dir).
    Cargo writes OUT_DIR either as `build/farwing-android-<hash>/out` or
    `build/farwing-android/<hash>/out` depending on unit kind / invocation, so
    both layouts are searched. When `so_blobs` are supplied and one or more DEX
    candidates are embedded verbatim inside an `.so` (via `include_bytes!`), only
    those embedded candidates are considered so a stale sibling build output
    with a newer mtime can never be packaged next to a different `.so`.
    """
    target_dir = Path(target_dir)
    cargo_profile = "debug" if profile == "dev" else profile
    roots: list[Path] = []
    if triple is not None:
        roots.append(target_dir / triple / cargo_profile)
    else:
        roots.extend(p for p in target_dir.glob(f"*/{cargo_profile}") if p.is_dir())
    candidates: list[Path] = []
    for root in roots:
        if root.is_dir():
            for pattern in ("build/farwing-android-*/out/classes.dex", "build/farwing-android/*/out/classes.dex"):
                candidates.extend(p for p in root.glob(pattern) if p.is_file())
    if not candidates:
        raise RuntimeError(
            f"no build output classes.dex found under {target_dir} for profile={profile} triple={triple}"
        )
    if so_blobs:
        embedded: list[Path] = []
        for candidate in candidates:
            raw = candidate.read_bytes()
            if raw.startswith(bytes([100, 101, 120, 10])) and len(raw) >= 64 and any(raw in so for so in so_blobs):
                embedded.append(candidate)
        if embedded:
            return max(embedded, key=lambda p: p.stat().st_mtime_ns)
    return max(candidates, key=lambda p: p.stat().st_mtime_ns)


ABI_TO_TRIPLE = {
    "arm64-v8a": "aarch64-linux-android",
    "armeabi-v7a": "armv7-linux-androideabi",
}


def resolve_classes_dex(
    manifest_xml: Path,
    *,
    profile: str = "dev",
    activity_name: str | None = DEFAULT_ACTIVITY_NAME,
    target_dir: Path | None = None,
    triple: str | None = None,
) -> Path:
    """Resolve the classes.dex matching a built APK, and verify it carries the main activity.

    cargo-apk places `<target>/<cargo_profile>/apk/AndroidManifest.xml` (even with `--target`)
    while build.rs writes `classes.dex` under `<target>/<triple>/<cargo_profile>/build/` in either
    `farwing-android-<hash>/out` or `farwing-android/<hash>/out`. The triple is taken from the
    explicit argument or derived from the APK's `lib/<abi>/` entry so two ABIs built into the
    same target dir never mix their DEX files. When the APK's `lib/<abi>/libfarwing_android.so`
    embeds one of the candidate DEX files verbatim, that embedded DEX is preferred over any
    newer-mtime leftover from another build unit.
    """
    manifest_xml = Path(manifest_xml)
    apk_dir = manifest_xml.parent
    cargo_profile = "debug" if profile == "dev" else profile
    if target_dir is None:
        if apk_dir.name == "apk" and apk_dir.parent.name == cargo_profile:
            target_dir = apk_dir.parent.parent
        else:
            target_dir = DEFAULT_NATIVE_DIR / "target"
    if triple is None and target_dir is not None:
        apk_candidates = sorted(apk_dir.glob("*.apk"))
        for apk_file in apk_candidates:
            try:
                with zipfile.ZipFile(apk_file) as z:
                    abis = {
                        name.split("/")[1]
                        for name in z.namelist()
                        if name.startswith("lib/") and name.endswith(".so") and len(name.split("/")) >= 3
                    }
            except zipfile.BadZipFile:
                continue
            mapped = {ABI_TO_TRIPLE[a] for a in abis if a in ABI_TO_TRIPLE}
            if len(mapped) == 1:
                triple = next(iter(mapped))
                break
    so_blobs: list[bytes] = []
    for apk_file in apk_candidates if apk_dir.is_dir() else []:
        try:
            with zipfile.ZipFile(apk_file) as z:
                for name in z.namelist():
                    parts = name.split("/")
                    if (
                        len(parts) == 3
                        and parts[0] == "lib"
                        and parts[2] == "libfarwing_android.so"
                        and name.endswith(".so")
                        and (triple is None or ABI_TO_TRIPLE.get(parts[1]) == triple)
                    ):
                        so_blobs.append(z.read(name))
        except (OSError, zipfile.BadZipFile):
            continue
    dex = find_built_classes_dex(target_dir, profile=profile, triple=triple, so_blobs=so_blobs)
    raw = dex.read_bytes()
    if not raw.startswith(b"dex\n"):
        raise RuntimeError(f"resolved classes.dex is not a DEX file: {dex}")
    if activity_name and activity_name.startswith("."):
        # Relative class name is resolved against manifest package by caller; skip descriptor check.
        pass
    elif activity_name:
        descriptor = ("L" + activity_name.replace(".", "/") + ";").encode("utf-8")
        if descriptor not in raw:
            raise RuntimeError(f"{dex} does not contain {activity_name} descriptor {descriptor!r}")
    return dex


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--apk", type=Path, required=True, help="built APK to post-process in place")
    parser.add_argument("--manifest-xml", type=Path, default=None, help="plain-text AndroidManifest.xml from cargo-apk")
    parser.add_argument("--profile", choices=["dev", "release"], default="dev")
    parser.add_argument("--sdk-dir", type=Path, default=None)
    parser.add_argument("--res-dir", type=Path, default=DEFAULT_NATIVE_DIR / "res")
    parser.add_argument("--assets-dir", type=Path, default=None)
    parser.add_argument("--keystore", type=Path, default=None)
    parser.add_argument("--keystore-password", default=None)
    parser.add_argument("--theme", default=DEFAULT_THEME)
    parser.add_argument("--orientation", default=DEFAULT_ORIENTATION)
    parser.add_argument("--config-changes", default="|".join(DEFAULT_CONFIG_CHANGES))
    parser.add_argument("--target-dir", type=Path, default=None, help="cargo target root for locating classes.dex")
    parser.add_argument("--triple", default=None, help="Rust target triple for locating classes.dex")
    parser.add_argument("--classes-dex", type=Path, default=None, help="compiled classes.dex to package into APK zip root")
    parser.add_argument("--activity-name", default=DEFAULT_ACTIVITY_NAME, help="main activity android:name")
    parser.add_argument("--has-code", action="store_true", default=True, help="set android:hasCode=true on application")
    args = parser.parse_args()
    if args.classes_dex is not None:
        extra_files = {"classes.dex": args.classes_dex}
    else:
        extra_files = {
            "classes.dex": resolve_classes_dex(
                args.manifest_xml or args.apk.parent / "AndroidManifest.xml",
                profile=args.profile,
                activity_name=args.activity_name,
                target_dir=args.target_dir,
                triple=args.triple,
            )
        }
    postprocess_apk_manifest(
        args.apk,
        manifest_xml=args.manifest_xml,
        res_dir=args.res_dir,
        assets_dir=args.assets_dir,
        profile=args.profile,
        sdk_dir=args.sdk_dir,
        keystore=args.keystore,
        keystore_password=args.keystore_password,
        theme=args.theme,
        orientation=args.orientation,
        config_changes=args.config_changes,
        activity_name=args.activity_name,
        has_code=True if (args.has_code or args.activity_name != "android.app.NativeActivity") else None,
        extra_files=extra_files,
    )
    print(f"post-processed and verified AndroidManifest.xml in {args.apk}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
