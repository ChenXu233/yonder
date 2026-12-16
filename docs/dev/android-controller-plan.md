# Farwing Android 控制端计划

> 状态：本地草案，未提交。  
> 分支：`feat/android-controller`  
> 日期：2026-12-03  
> 范围：Android 主控（手机/平板控制 Farwing 被控）；不做 Android 被控。

## 1. 决策

| 项目 | 决策 |
| --- | --- |
| UI | Rust + egui + eframe，glow / OpenGL ES 渲染 |
| Android 壳 | Kotlin/Java 最小化，只做 Activity、Service、IME、Surface、权限 |
| 视频 | MediaCodec → SurfaceTexture → OES 纹理 → egui_glow 自定义绘制 |
| 协议/会话 | 复用 `farwing-protocol`、`farwing-rtc-wire`；不在本分支做全量 client-core 抽取 |
| 首发被控 | Windows；Linux host 完成后协议不变，可直接复用 |
| 不采用 | Compose UI、Tauri 串流窗口、PWA 作为产品形态 |

理由：产品是工具型界面，不需要原生漂亮 UI；一套 Rust 可以减少 Windows/Linux/Android 三端行为漂移，视频纹理也能直接走 GPU。

### 1.1 上游策略

- 上游没有 RFC 流程；`docs/improvement-proposals.md` 是一次性协议评审，不是提案模板。
- `client-core` 属于本仓库核心代码，不是上游交付物；Android 不以上游先抽 core 为前提。
- 只有通用 platform seam 才考虑上游，一次一个小 PR（如 `platform::PLATFORM`），不打包成“大抽象 PR”。
- 上游不接受就留在本仓库核心代码，并在 PR 描述里按 [改动归属](../distro/ownership.md) 记录；不做两套实现。

## 2. 目标与非目标

### 目标

- Android 手机/平板登录 Farwing Server，查看设备并发起会话。
- H.264 硬解出画面，支持横竖屏、全屏、缩放/适应。
- 触控映射：直接触控 + 触控板两种模式；软键盘、常用组合键。
- 前台服务保活、断线重连、音频输出。
- 后续支持多屏、画质/码率、剪贴板、文件、笔。

### 非目标

- Android 被控（MediaProjection + 输入注入，权限和政策风险高）。
- iOS。
- 不在 Android 上复制一套设备中心/观看窗口页面；长期复用共享 egui UI，Phase 0 的独立骨架只用于验证。
- 本分支不抽 `crates/client-core`；共享 core 是独立重构，避免把 Android 交付和核心迁移绑在一起。

## 3. 架构

```text
Android App
├─ Kotlin/Java 壳（薄）
│  ├─ GameActivity / NativeActivity
│  ├─ ForegroundService + 通知
│  ├─ IME / InputConnection
│  ├─ MediaCodec / Surface 生命周期
│  ├─ 权限、SAF、Keystore
│  └─ 把 Android 事件/生命周期转给 Rust
│
├─ Rust cdylib（android/native）
│  ├─ egui 页面：登录、设备、设置、会话浮层
│  ├─ eframe + glow 渲染
│  ├─ 视频：OES 纹理 + egui_glow paint callback
│  ├─ 协议/账号/会话（按需复用现有 crate）
│  └─ MediaCodec / AudioTrack JNI 封装
│
└─ APK 打包
   ├─ cargo-apk（Phase 0 快速验证）
   └─ Gradle + cargo-ndk（Service、签名、版本号、ABI 分包）
```

视频链路：

```text
H.264 RTP → Rust 收包/组帧 → MediaCodec(avc) → Surface
  → SurfaceTexture.updateTexImage()
  → GL_TEXTURE_EXTERNAL_OES
  → egui_glow::Painter::register_native_texture()
  → egui PaintCallback 绘制到会话区域
```

不在 WebView/Canvas 里解视频，不做 CPU RGBA 回读。

## 4. 目录规划

```text
android/
├─ native/                 # 独立 Cargo workspace，cdylib + lib
│  ├─ Cargo.toml
│  ├─ build.rs
│  └─ src/
│     ├─ lib.rs            # android_main / eframe 入口
│     ├─ app.rs            # egui 页面与状态
│     ├─ session.rs        # 连接、设备、会话
│     ├─ video/            # MediaCodec、SurfaceTexture、OES
│     ├─ input.rs          # 触控、键盘、IME 事件
│     ├─ audio.rs          # AudioTrack / Opus
│     └─ android/          # JNI、Keystore、权限、Service 绑定
├─ app/                    # Phase 2 起的 Gradle 壳
│  ├─ build.gradle.kts
│  └─ src/main/
│     ├─ AndroidManifest.xml
│     ├─ java/.../MainActivity.kt
│     ├─ java/.../ForegroundService.kt
│     └─ jniLibs/
└─ README.md               # 构建、签名、真机调试
```

`android/native` 用空 `[workspace]` 独立，避免影响根 crate 的 Windows 构建。

## 5. 阶段计划

### Phase 0：构建骨架（3–5 天）

- `android/native` cdylib + eframe + glow + `android-native-activity`。
- 真机显示一个 egui 页面：连接状态、按钮、文本输入框。
- `cargo apk run` 能安装启动；锁屏/旋转/切后台不崩。
- CNB 增加 Android 编译检查（至少 arm64 debug APK）。

验收：APK 在 Android 10+ 真机启动，egui 页面可见，日志进 logcat。

### Phase 1：账号与设备列表（1 周）

- 复用 `farwing-protocol` 的 API 类型；最小登录/设备列表。
- 凭证存 Android Keystore；不落明文。
- 服务器地址、证书指纹、登录、设备列表、刷新、错误提示。
- 暂不做好友/邀请/注册。

验收：登录成功，设备列表与服务端网页端一致。

### Phase 2：第一条视频会话（2–3 周）

- 复用现有 WebRTC 传输；H.264 单屏。
- MediaCodec 异步模式解码到 SurfaceTexture。
- OES 纹理进 egui；处理旋转矩阵、裁切、宽高比。
- 首帧、关键帧请求、丢包恢复、断线重连。
- 触摸转鼠标（先绝对坐标 + 左键）。

验收：手机看到 Windows 桌面，延迟可接受，旋转/全屏正常。

### Phase 3：输入与 IME（1–2 周）

- 直接触控 / 触控板两种模式。
- 多点触控、滚动、右键/中键、拖拽。
- 软键盘：GameActivity InputConnection；组合键、Ctrl/Alt/Win/Esc/Tab/F1–F12。
- 返回键、音量键、全屏、保持常亮。

验收：在真实 Windows 被控上完成文本输入、快捷键、触控点击。

### Phase 4：生命周期与后台（1 周）

- ForegroundService：连接期间常驻通知。
- 切后台/锁屏/网络切换后的恢复。
- 音频焦点、静音、断开清理。
- 进程被杀后的重新进入与重连。

验收：锁屏 10 分钟、Wi-Fi/5G 切换后能恢复或明确报错。

### Phase 5：音频（1 周）

- AudioTrack 低延迟输出；Opus 解码复用 Rust。
- 仅音频模式；音量/静音。
- 麦克风回传延后，先不做 AEC。

### Phase 6：完善（2–3 周）

- 多屏、画质/码率、自动降级。
- 剪贴板文本、文件传输、SAF。
- 笔/压感、手柄（可选）。
- 诊断页、日志导出、崩溃上报（本地）。

### Phase 7：打包与发布（1 周）

- Gradle 签名、versionCode 由 semver 生成。
- ABI 分包：arm64-v8a 必选，armeabi-v7a 可选，x86_64 仅模拟器。
- CNB 构建 APK，产物命名 `Farwing-<version>-android.apk`。
- 先 sideload；Google Play 政策另行评估。

估算按 1 名熟悉 Rust/Android 的开发者，实际取决于 WebRTC 和 MediaCodec 的坑。

## 6. 关键技术点

### 6.1 eframe / egui

- `eframe` 0.36 支持 Android 原生后端，feature 为 `android-native-activity` / `android-game-activity`。
- Phase 0 先用 native-activity 快速跑通；Phase 1 评估 game-activity 的 InputConnection/IME。
- 渲染选 `glow`，不用 wgpu：OES 外部纹理和 `SurfaceTexture` 在 GLES 上最直接。
- 固定 egui/eframe 小版本，升级单独验证；egui 仍是 0.x，API 会变。

### 6.2 视频

- MediaCodec 用异步模式，输出到 `Surface`。
- `SurfaceTexture` 在 GL 线程 `updateTexImage()`；用 `getTransformMatrix()` 处理旋转/镜像。
- `egui_glow::Painter::register_native_texture()` 注册 OES 纹理，`egui::PaintCallback` + `CallbackFn` 绘制。
- 低延迟：`KEY_LOW_LATENCY`（API 30+）、丢弃过期帧、丢包后请求关键帧。
- 回退方案：`ImageReader` 读 YUV/RGBA 再上传纹理；能跑通但多一次拷贝，不作为首选。

### 6.3 输入

- 触控：Android MotionEvent → 协议 TOUCH 帧；直接触控和触控板模式在 UI 层切换。
- 软键盘：GameActivity 的 InputConnection 提供文本/IME；native-activity 只有基础 KeyEvent，不作为最终方案。
- 文本输入与快捷键分开：文本框走 IME，组合键走硬件/软键盘 KeyEvent。
- 返回键优先关本地浮层，再决定是否断开。

### 6.4 音频

- `AudioTrack` 低延迟模式；采样率跟会话协商。
- Opus 解码复用 Rust 侧 `opusic` / `sonora`；不在 Kotlin 重写。
- 音频焦点丢失时静音，不直接断会话。

### 6.5 存储与安全

- 设备私钥、会话令牌放 Android Keystore；文件放 app-private。
- 继续使用现有 TLS 证书固定/指纹校验；不做“忽略证书错误”开关。
- 日志脱敏，不上传服务器。

## 7. 构建与 CI

本地：

```sh
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
export ANDROID_HOME=/path/to/android-sdk
export ANDROID_NDK_ROOT=$ANDROID_HOME/ndk/28.2.13676358
cargo install cargo-apk
cd android/native
cargo apk run --lib
```

当前机器已有 SDK 33/34/35/36、NDK 27/28、JDK 21；Phase 0 直接用。

CNB：

- Linux runner 安装 Android command-line tools、platform 35、build-tools、NDK。
- `cargo apk build --lib --release` 或 `cargo ndk` + Gradle。
- 缓存 Gradle 与 Cargo registry。
- 签名 keystore 放 CNB 密钥仓库；PR 只构建 debug，tag 才签 release。
- 产物上传 APK + SHA256。

## 8. 测试矩阵

| 项 | 范围 |
| --- | --- |
| Android 版本 | 10、12、14、15 |
| GPU | Adreno、Mali、PowerVR（至少各一台） |
| ABI | arm64-v8a 必测；armeabi-v7a 抽测；x86_64 模拟器 |
| 网络 | 局域网、公网直连、TURN 中继、Wi-Fi/5G 切换 |
| 输入 | 触控、软键盘、中文输入、组合键、外接键盘 |
| 生命周期 | 旋转、锁屏、切后台、杀进程、断网重连 |
| 媒体 | H.264 单屏、多屏、弱网、关键帧恢复 |

性能指标：

- 端到端画面延迟（glass-to-glass）目标 < 120 ms（局域网）。
- 输入 RTT 目标 < 80 ms（局域网）。
- 1080p30 连续 10 分钟无明显卡顿/过热降频。

## 9. 风险

| 风险 | 影响 | 缓解 |
| --- | --- | --- |
| egui Android IME/生命周期不完善 | 登录/文本输入体验差 | game-activity；必要时只把输入框换成原生 Dialog |
| SurfaceTexture/OES 集成复杂 | 视频出不来 | Phase 2 先做最小 spike；回退 ImageReader |
| webrtc-rs 在 Android 的 ICE/DTLS 兼容性 | 阻塞核心链路 | Phase 2 第一周先验证最小会话 |
| MediaCodec 设备差异 | 花屏/延迟/崩溃 | 按 codec 能力选择，H.264 起步，错误上报 |
| eframe/winit API 变动 | 升级成本 | 固定小版本，单独升级 PR |
| APK 体积/ABI | 安装包大 | ABI split；release 去符号 |
| 后台限制/省电策略 | 连接断 | ForegroundService；明确提示 |

## 10. 待定

- applicationId / 产品名（品牌未定，先占位 `cool.farwing.android`）。
- minSdk 26 还是 28；targetSdk 35 还是 36。
- 是否上 Google Play；若上架，远程控制类权限/政策需单独评估。
- 是否支持 Android 平板/折叠屏；先手机横屏，平板后续。
- 音频是否第一版就做，还是先视频+输入。

## 11. 立即可做的下一步

1. 建 `android/native` 独立 workspace，eframe hello 页面。
2. 配置 `cargo apk`，真机跑通。
3. 加 CNB Android debug 构建。
4. 再进 Phase 1 登录/设备列表。
