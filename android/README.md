# Farwing Android

Rust + eframe/glow 的 Android 主控预览：设备注册、账号登录、设备列表及观看 Windows 被控端的 H.264 画面。不支持音频播放、远程输入或作为被控端。

## 工具链

- Android SDK：`D:\programming\androidSDK`
- NDK：`D:\programming\androidSDK\ndk\27.0.12077973`
- JDK 21
- Rust targets：`aarch64-linux-android`、`armv7-linux-androideabi`、`x86_64-linux-android`

## 构建

```powershell
$env:ANDROID_HOME = 'D:\programming\androidSDK'
$env:ANDROID_NDK_HOME = 'D:\programming\androidSDK\ndk\27.0.12077973'
cd android/native
cargo apk build --lib --target x86_64-linux-android
```

真机/模拟器运行：

```powershell
cargo apk run --lib --target x86_64-linux-android
```

APK 在 `target/debug/apk/`。

设备种子由 Android Keystore 加密保存；`identity.json` 只保留 `keyring: true` 和设备元数据。Keystore 不可用时才回退到应用私有文件，并在 logcat 里告警。

## 本地 server 联调

本地 server 默认使用自签证书。仅联调时启用 `local-test-tls`，并反代设备的 8443 到本机：

```powershell
adb reverse tcp:8443 tcp:8443
cargo apk build --lib --target x86_64-linux-android --features local-test-tls
```

服务器地址填 `https://127.0.0.1:8443`。`local-test-tls` 会跳过证书校验，发布 APK 不得启用。

## 传输与解码

Android 与桌面端使用同一份 [RTP 配置与 RTX 还原](../crates/rtc-wire/src/lib.rs)、
[H.264 RTP 包解析](../crates/rtc-wire/src/h264.rs)和 [WebRTC 实现](../vendor/webrtc/Cargo.toml)。
Android 只协商 H.264 和配套 RTX，不协商 RS-FEC、LTR/RFI 或音频。

[Android 接收器](native/src/video_receive.rs)按 RTP 包序和时间戳组帧；超过重传等待时丢弃
可能不完整的帧，等到完整 IDR 再恢复。解码队列有上限，跟不上时不会持续累积延迟。
会话按屏幕尺寸申请自动画质，使用 Android MediaCodec；接收到的画面负载按帧告知被控端。
