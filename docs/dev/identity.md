# Yonder system identities

Yonder is an independent distribution based on Farwing. Application identities are isolated so desktop installs can coexist. Existing Farwing data and credentials are left intact. Upstream driver and plugin identities in the table remain unchanged.

Per-profile names and product identity come from `apps/desktop/product.rs`,
with platform entry points in `src/product.rs` and `apps/linux/src/product.rs`; the default profile uses the
plain names shown here.

| Item | Yonder value |
|------|---------------|
| Executable / launcher | `Yonder.exe` / `Yonder-launcher.exe` |
| Program directory | `%ProgramFiles%\Yonder\Yonder.exe` |
| Component staging | `%ProgramFiles%\YonderComponents\package-*` |
| Machine data / service vault | `%ProgramData%\Yonder\host` |
| User data | `%LOCALAPPDATA%\Yonder` (profile `p`: `%LOCALAPPDATA%\Yonder\profiles\p`) |
| Runtime cache (launcher) | `%LOCALAPPDATA%\Yonder\runtime` |
| Credential services | `yonder[.p].session`, `yonder[.p].assist.<sha>`, `yonder[.p].wallpaper`, `yonder[.p].host.*`, `yonder[.p].viewing.*`, … |
| Kernel objects / pipes | `Local\Yonder[.p].*`, `Global\Yonder[.p].*`, `\\.\pipe\Yonder[.p].*` |
| Windows service | `YonderHostService` ("Yonder Host Service") |
| Run value | `HKCU\...\Run\Yonder` |
| Uninstall key | `HKLM\...\Uninstall\Yonder` |
| Notification URI scheme | `yonder-notification` (profile `p`: `yonder-p-notification`) |
| AUMID | `Yonder.RemoteAccess` (profile `p`: `Yonder.RemoteAccess.p`) |
| Toast activator CLSID | `6cc732da-bdd2-4157-96ef-ee2f586454fb` |
| Shortcuts | `Yonder.lnk` |
| Display driver | `ROOT\FARWING_DISPLAY`, node `FarwingDisplay`, "Farwing Virtual Display Adapter", `FarwingDisplay.inf/.cat/.dll` |
| Display interface GUID | `69880c84-6cd7-4d27-af14-a08bad62808c` |
| Fallback monitor GUID | `65b02ee1-f206-41c8-8e3f-63b31949534f` |
| EDID | vendor `FWG`, product name `Farwing` |
| Input driver | `ROOT\FARWING_INPUT`, node `FarwingInput`, "Farwing Input", device `\\.\FarwingInput`, HID product ID `0x4657`, report magic `0x4657494e` (`FWIN`) |
| Audio driver | `ROOT\FARWING_AUDIO`, node `FarwingAudio`, service `FarwingAudio`, bridge `\\.\FarwingAudioBridge`, interfaces `FarwingSpeaker` / `FarwingMicrophone` |
| Audio circuit GUIDs | render `b6d42785-7971-42c9-8003-dd380402c60b`, capture `9715079d-b3a3-47ba-a7c1-7d77bd64282a` |
| Driver signing subject | `CN=Farwing Drivers` (pin derived from the bundled certificate) |
| Plugin ABI | `farwing_plugin_manifest_v1`, `farwing_plugin_query_v1`, `farwing_node_query_v1`, `farwing_video_node_query_v1`, metadata magic `FWPLMETA`, handshakes `Farwing plugin protocol 1` / `Farwing video protocol 1`, ids `farwing.effects.*` |

## Server and Android

| Item | Identity |
| --- | --- |
| Server executable / systemd unit | `yonder-server` / `yonder-server.service` |
| Server data compatibility | `/var/lib/farwing-server`, `farwing.db`, system user `farwing` and Compose volume `farwing-data` |
| Android application ID | `cool.cnb.yonder` |
| Android display name / APK | `Yonder` / `Yonder.apk` |
| Android links | `yonder://` with legacy `farwing://` accepted |

New desktop and Android identities have separate local credentials. Server data compatibility preserves existing databases and volume ownership. Rust crate names, development environment variables, wire headers, FPP constants, SDP attributes and plugin ABI stay compatible with Farwing. See the [server guide](../../server/README.md) and [Android guide](../../android/README.md) for current usage.
