# Farwing Android

Phase 1：Rust + eframe/glow 的 Android 控制器。已接签到设备注册、登录、设备在线状态和设备列表；传输、视频和远程输入在后续阶段。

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

控制器与桌面端共用 `crates/rtc-wire` 的 RTP 线格式（载荷类型、RTX/RS-FEC 流、
头部扩展 ID）和同一套 `webrtc` 分支。改动其中任何一侧都要同步另一侧，否则主控
发来的流会被静默丢弃——这正是 360p / 300 kbps 以上会断的原因，见 Issue #8。

- 接收 MTU 是 2048：webrtc-rs 默认按 1460 字节读一个数据报，超长的直接丢，
  而 1500 字节的路径能装 1472 字节 UDP 载荷。码率越高，满长包越多。
- 会话按屏幕真实像素申请自动画质；固定 640x360 + 固定码率会把主控锁在最低档。
- `SESSION` `ReceiverStats` 每秒上报一次，主控据此裁剪帧率。
- 不协商音频：播放还没做，而未读的音频流（每帧 50 包，占链路一半）不经过接收
  拦截器，传输反馈会把它们全算成丢包，主控的 goog_cc 因此把码率钉在 300 kbps。
  有播放能力时再协商。
- MediaCodec 按屏幕尺寸打开，丢帧后等下一个 IDR。按 4K 上限打开时，模拟器的软件
  解码器接受配置、吃下每个访问单元，却一帧都不输出，所以配置的那个尺寸必须就是
  将要到达的尺寸。
