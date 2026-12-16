# client-core 抽象调查

> 状态：分支调查稿，未提交。  
> 分支：`refactor/client-core`  
> 基线：`main@47760745`  
> 目标：判断是否/如何抽出跨平台 core；Windows 行为不变。

## 1. 结论

- 现在不适合直接建 `crates/client-core` 并整块搬迁；依赖环路太多，会变成一次大重构。
- 先做 **platform seam**：把平台身份、设备资料、窗口/宿主、控制面类型从 Windows/UI 里拆出来。
- seam 稳定后再建 `client-core` crate；它只依赖 `protocol`、`rtc-wire`、`webrtc`、`rustls` 等，不依赖 egui/winit/windows。
- 这属于本仓库核心代码工作，不是上游交付物；上游 PR 只在有通用 seam 时单独发，不发大抽象。

## 2. 当前依赖盘点

| 模块 | 规模 | 主要耦合 | 能否进 core |
| --- | --- | --- | --- |
| account | 21 文件 / 6.1k 行 | `features::host`、`platform::windows::host_service`、`device_profile` | 接近，但先拆 host/vault |
| session | 15 / 5.5k | `application::viewer`、`ui::window_manager`、少量 `features` | 先拆 UI/呈现 |
| transport | 50 / 22k | `features::{stream_control,remote_input,clipboard,host}`、`platform::windows` | 先拆控制类型/平台网络 |
| media | 36 / 9.5k | `platform::windows` 的 decoder/surface/capture、`features::stream_control` | 暂不进 core，留在 platform |
| features | 156 / 67k | Windows 平台、host runtime、UI | 只抽 portable 子集 |
| application | 134 / 54k | egui/winit/UI/presenter | 不进 core |
| ui | 32 / 8.3k | egui、Windows 窗口 | 不进 core |
| platform | 118 / 34k | Windows/Linux 实现 | 作为 core 的实现方 |

## 3. 主要阻断边

### 3.1 session 依赖 UI

`src/session/controller/*` 直接引用：

- `crate::application::viewer::{ViewerDisplayHandle, ViewerWindowEvent, Playback, ScreenStreams}`
- `crate::ui::window_manager`

涉及 `connection.rs`、`direct.rs`、`mod.rs`、`viewing.rs`、`windows.rs`。
核心不应知道“窗口/呈现/连接进度条”。

### 3.2 transport 依赖 features 和 Windows

- `transport/rtc/channels.rs` 直接用 `features::stream_control`、`remote_input`、`clipboard`
- `transport/direct/host.rs` 用 `features::host::assist`
- `transport/direct/managed.rs`、`nat/discovery.rs`、`lan.rs` 用 `platform::windows`
这些是控制面/平台网络，不是传输协议本身。

### 3.3 account 依赖 host 和 vault

- `AuthenticatedClient.host: features::host::Handle`
- 登录/登出迁移 host settings
- `host_service::vault` 决定路径
`account` 应只做账号/设备/凭证；host 组合放到应用层。

### 3.4 media 依赖 Windows 类型

- `platform::windows::decoder::{...}`
- `platform::surface::D3D11SurfaceWriter`
- `platform::capture::encoding_adapters`
前三个 PR 不动 media；Android MediaCodec / Linux 采集编码先留在各自平台。

## 4. 目标依赖方向

```text
crates/protocol
crates/rtc-wire
        ↑
crates/client-core
  account / session / protocol / media traits
  transport 暂不进 core（见下方边界决定）
        ↑                         ↑
src/platform/<os>            src/ui + src/application
  (实现 core 的 trait)          (egui/窗口/呈现)
```

规则：

- `client-core` 不依赖 egui、winit、eframe、windows、android、objc2。
- `client-core` 不依赖 `src/application`、`src/ui`。
- `src/platform/<os>` 依赖 core 的 trait，并实现它。
- `src/application` 依赖 core + platform，组合 UI。

## 5. 交付：2 个 PR

不建 `client-core` crate。两个 PR 只做边界，文件仍留在根 crate；每个 PR 内部按 commit 切，Windows 测试必须绿。

### PR 1：platform seam

目标：共享代码不再写死本机平台，也不直接依赖 Windows 的设备资料/网络/存储实现。

范围：

- `platform::PLATFORM`：设备注册、DirectHello、AUTHORIZED/PAIRED、LAN announce、`controller_platform`
- `Hardware` 移到共享类型；`platform::device_profile` 提供 `read()` / `computer_name()`
- `platform::network`：LAN IPv4 地址、默认路由、WOL watcher
- `platform::secure_store` / `paths`：vault、配置目录
- `platform::host_service` / managed 只在 Windows 编入

建议 commit：

1. `platform: add PLATFORM and use it for local identity`
2. `platform: share device profile and hardware type`
3. `platform: add network and secure-store aliases`
4. `platform: gate host service to Windows`

不做：

- 不移动 `account`/`session`/`transport` 文件
- 不改协议/ABI
- 不改 `remote_input` 里的对端平台判断
- 不改 UI 图标/标签

验收：

- Windows：`cargo fast-test --locked --lib`、`cargo check --locked --bins` 绿
- Linux：CNB `linux-client-checks` 绿
- `account` 不再直接引用 `platform::windows::device_profile`
- `transport/direct/lan.rs`、`nat/discovery.rs` 不再直接引用 `platform::windows`

### PR 2：core 去耦

目标：业务模块不再反向依赖 UI 和 host runtime；仍然留在根 crate。

范围：

- `ConnectionProgress`、`ConnectionProgressState`、`RetryNow` 移到 `session::progress`
- `wallpaper::Source` 移到 `media::wallpaper`
- `ViewerDisplayHandle`、`ViewerWindowEvent` 留在 application：它们是 UI/平台句柄，不进 session
- `AuthenticatedClient.host` 移除；host 组合移到 application/session 组合层
- 登录/登出不再迁移 host settings
- 只移 wire 类型：`VideoFeedback`、`MediaForward`、`ForwardedTrack`、`ForwardStatus`
- `transport` 先移 wire 类型；`StreamControlHandle` 是 controller 运行时，暂不强抽 trait

建议 commit：

1. `session: move connection progress out of application`
2. `session: move playback types`
3. `account: remove host handle from authenticated client`
4. `transport: move wire control types out of features`
5. `ci: guard dependency direction`

不做：

- 不建 crate
- 不搬 `features` 整块
- 不抽 media decoder
- 不改 PR #33 的 Linux application

验收：

- `git grep 'crate::application\|crate::ui' -- src/session` 为零
- `git grep 'features::host' -- src/account` 为零
- `git grep 'platform::windows' -- src/transport` 为零
- Windows 291 项单测绿；Linux 203 项单测绿

### 依赖和范围

```text
PR 1  platform seam
  ↓
PR 2  core 去耦
```

- Android Phase 0 不等这两个 PR；Phase 1 至少等 PR 1 + PR 2。
- Linux host 至少等 PR 1 + PR 2。
- 如果 PR 2 超过约 60 个文件，只拆成 2a（session/account）和 2b（transport），不回到 11 个。

### transport 边界决定

`StreamControlHandle` 不是 transport 句柄，而是 controller 运行时：它持有 audio、microphone、clipboard、remote input、cursor、participants、file transfer、diagnostics、forward 状态等。`transport/rtc/channels.rs` 不仅使用它，还调用 `StreamControlHandle::new` 并绑定 file transfer / drag-drop / diagnostics 数据通道。

因此：

- 不把 `StreamControlHandle` 搬进 transport，也不为它造 20+ 方法的 trait。
- transport 只移纯 wire 类型（`VideoFeedback`、`MediaForward`、`ForwardStatus` 等）。
- transport 暂不进入 `client-core`；core 先收 account、session、protocol。
- 若以后必须让 transport 进 core，先做所有权反转：由 features/application 组合 transport，transport 只暴露数据通道与消息原语，不构造 controller 运行时。

### 后续可选：`crates/client-core`

只有出现下面情况才做：

- Android/鸿蒙用独立 UI，必须链接一个不带 egui 的库；
- 需要单独跑 core 测试或编译隔离；
- `account/session/transport` 已经不再依赖 UI/平台实现。

做法是 move-only PR：`git mv` + 根 crate `pub use`，不改行为。现在不做。

## 6. 第一个可落地补丁

PR 1 内先做这个 commit：

```text
src/platform/mod.rs        + PLATFORM
src/account/auth/mod.rs    用 PLATFORM
src/transport/direct/mod.rs 用 PLATFORM
src/session/controller/direct.rs 用 PLATFORM
```

不碰协议、不碰 UI、不搬文件。
验收命令：

```sh
cargo fast-test --locked --lib
cargo check --locked --bins
```

## 7. 如何防止抽着抽着又乱

- 两个 PR 内先不建 crate；用 grep 检查依赖方向。
- 每次改完跑：session 不出现 `crate::application|crate::ui`，account 不出现 `features::host`，transport 不出现 `platform::windows`。
- 每个 PR 内按 commit 切；Windows 测试必须绿。
- 不同时改 UI 和 core；UI 适配放在 PR 之后。
- 以后建 crate 时再加依赖白名单和 `cargo tree` 检查。

## 8. 上游策略

- 上游没有 RFC 流程；`docs/improvement-proposals.md` 是一次性协议评审，不是模板。
- 只有 PR 1 里的通用 seam 值得上游；一次一个小 PR，不发大抽象。
- 上游不接受就留在本仓库核心代码，并在 PR 描述里按 [改动归属](../distro/ownership.md) 记录；不要维护两份。
- `crates/client-core` 是我们自己的跨端需要，不作为上游 PR 的前置条件。

## 9. 风险

- `features` 太大（67k 行），不要整块搬；只搬 portable 类型。
- `account` 的 host 句柄牵动登录流程；Slice 3/4 前先定组合层放哪。
- `media` 的 Windows 类型最多，暂不抽进 core；先留在 `platform`，避免把 PR 1/2 撑爆。
- PR #33 的 Linux application 是另一套 UI，和共享 application 路线冲突；core 抽完后要决定是否收编。
- 不要在抽 core 的同时改协议/会话语义；行为不变是验收条件。
