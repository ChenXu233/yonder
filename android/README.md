# Farwing Android

Phase 0：Rust + eframe/glow 的原生 Android 壳，验证 NativeActivity、GL 和 egui 输入。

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
cargo apk build --lib
```

真机运行：

```powershell
cargo apk run --lib
```

APK 在 `target/debug/apk/`。Phase 0 只验证页面和输入；账号、传输、MediaCodec 在后续阶段接入。
