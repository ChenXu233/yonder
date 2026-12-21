# 新平台接入说明

Farwing 目前只有 Windows 客户端。从 0.2.0 起，协议、网络和客户端的业务逻辑已经从 Windows 程序里拆成独立的库。新平台的客户端在这些库之上另建一个应用，不改动 Windows 程序。

本文说明现在能接入什么、工程怎么建、一个最小的主控怎么组装，以及提交前要做的检查。

Farwing 尚未发布，共享库的接口和线上协议都还会变，不保证兼容旧版本。按本文接入的代码需要跟着 `next` 分支走。

## 1. 现在能接入什么

| 范围 | 状态 |
| --- | --- |
| 主控：登录、连接、观看 | 共享库已覆盖，有可运行的参考（第 4 节） |
| 观看窗口 | 解码切换、画面队列、追帧和尺寸计算已共享。使用 egui 时还可直接复用观看控件与紧凑性能面板 |
| 设备在线状态与列表 | 共享库负责实时连接、断线恢复、推送合并、设备分组和详情缓存。应用负责账号存储、进程协调和界面 |
| 主控：键鼠、触控、笔与观看快捷键 | 输入归属、坐标映射、快捷键匹配和窗口焦点策略已共享。应用采集原生事件并执行系统操作 |
| 主控：声音与麦克风、文件、端口转发 | 状态机、处理和传输在共享库，应用接上采集、设备选择和界面（第 4、5 节） |
| 主控：远程诊断、被控端升级后的重连 | 诊断下载、完整性校验和重连在共享库，应用负责选择保存目录和展示进度（第 4 节） |
| 主控：剪贴板 | 请求、传输、流量控制和内存后端已共享。应用负责本机格式与系统剪贴板（第 4 节） |
| 主控：拖放 | 握手、双向拖放、文件交换、原手势交还和取消已共享。应用接入本机拖放、文件对象和指针操作（第 4 节） |
| 文字聊天 | 连接、消息、历史、附件和通知状态在共享库里，应用负责显示、下载位置和本机缓存保护 |
| 语音频道与私信通话 | 语音会话、轨道、音频处理和视频收发已共享。应用接入本机采集、呈现和设备回调 |
| 被控：会话与权限 | 已共享准入、会话编排、参与者生命周期和授权策略，见第 4 节 |
| 被控：采集、编码、注入输入 | 原生后端尚未拆出，暂不接收 |

目前在 Windows 运行共享库测试，另为 Linux x86_64 和 ARM64 交叉链接核心库和主控回环测试。尚未在 Windows 以外的系统上实际运行这些测试。第一批接入同时也是这些库在该平台上的第一次运行，遇到库本身的问题请单独报告或单独修复。

如果你已经有一份在根包里加条件编译做出来的移植：平台部分（窗口、解码、输入、打包）可以保留，接入层需要改成依赖共享库的独立应用。

## 2. 分层

```text
你的应用（apps/<平台>/）
  ├── 界面、窗口、解码与呈现、输入、凭据存储、系统集成
  ├── farwing-ui            可选的 egui 主题、观看控件和性能面板
  ├── farwing-audio         声音处理、播放与麦克风（依赖 farwing-client-core）
  └── farwing-client-core   账号、会话、功能状态、媒体策略
        ├── farwing-protocol   线上类型、身份算法、版本与能力名
        └── farwing-net        信令、NAT、RTC 连接、数据通道、收发
              ├── farwing-protocol
              └── farwing-rtc-wire 与 vendor/ 下的 WebRTC
```

| 位置 | 负责 | 不负责 |
| --- | --- | --- |
| [`crates/protocol`](../../crates/protocol) | 双方共用的消息、身份算法、帧格式、版本 | 本机探测、界面、网络任务 |
| [`crates/net`](../../crates/net) | 建连、分帧、消息路由、传输恢复、拥塞控制、重传与纠错 | 登录、授权、配置文件、文案 |
| [`crates/client-core`](../../crates/client-core) | 设备与账号、控制面接口、会话编排、权限、功能状态 | 窗口、系统接口、硬件 |
| [`crates/audio`](../../crates/audio) | Opus 编解码、抖动缓冲、混音、重采样、回声消除，以及用它们的播放和麦克风；经 `cpal` 打开声音设备 | 设备选择的界面与保存；某个系统特有的音频接口，由应用通过挂钩加入（第 5 节） |
| [`crates/ui`](../../crates/ui) | 主题、基本控件、连接进度、设备菜单、画面标签、标题按钮、紧凑性能面板 | 窗口事件、解码、网络、系统字体和设备操作 |
| 应用 | 生命周期、界面、本机资源、系统权限、安装与更新 | 另一套握手、重连、文件协议或码率算法 |

规则：

1. 应用依赖库，库不依赖应用。库需要本机信息时，由应用传入值、事件，或实现库里定义的接口（第 5 节）。
2. 不在 Windows 根包（仓库根目录的 `src/`）里加其他平台的条件编译。根包顶部的 `compile_error!` 是有意保留的。
3. 不在 `farwing-net` 和 `farwing-client-core` 里加平台接口、窗口类型或 `unsafe`。`farwing-client-core` 设了 `#![forbid(unsafe_code)]`。`farwing-audio` 的抖动缓冲是 C++ 库，它的 `unsafe` 只在这一处绑定里；它同样不放平台接口。
4. 不改 `vendor/`。Windows 客户端和服务端共用这套 WebRTC 补丁，确有问题请先开 issue。
5. 不另写握手、重连、保活、码率或文件协议。共享实现不够用时，改共享实现。

## 3. 建立工程

应用放在 `apps/<平台>/`，是一个独立的 Cargo 根，有自己的锁文件，和 [`server/`](../../server) 的做法一样。

```toml
[package]
name = "farwing-linux"
version = "0.1.0"
edition = "2024"
publish = false
license = "AGPL-3.0-only"

[workspace]

[dependencies]
farwing-client-core = { path = "../../crates/client-core", default-features = false, features = ["controller"] }
farwing-net = { path = "../../crates/net" }
farwing-protocol = { path = "../../crates/protocol" }

# 路径依赖里的补丁不会被继承，每个 Cargo 根都要自己声明。
[patch.crates-io]
dtls = { path = "../../vendor/dtls" }
interceptor = { path = "../../vendor/interceptor" }
rtcp = { path = "../../vendor/rtcp" }
turn = { path = "../../vendor/turn" }
webrtc-ice = { path = "../../vendor/webrtc-ice" }
webrtc-sctp = { path = "../../vendor/webrtc-sctp" }
webrtc-srtp = { path = "../../vendor/webrtc-srtp" }
webrtc-util = { path = "../../vendor/webrtc-util" }
```

- **观看控件**可选。采用 egui 的桌面应用添加 `farwing-ui = { path = "../../crates/ui" }`，与它使用同一版本的 egui。核心库和网络库均不依赖界面库。
- **声音**：要播放声音或发送麦克风时，再加 `farwing-audio = { path = "../../crates/audio", features = ["controller"] }`。它会构建 [`vendor/webrtc_neteq`](../../vendor/webrtc_neteq)，需要 C++ 编译器；声音设备经 `cpal` 访问，Linux 上是 ALSA，构建时要有它的开发文件。这个库目前只在 Windows 上构建和运行过。
- **角色特性**：`controller` 是主控；`publish` 是在通话中发布摄像头和屏幕；`host` 是被控，包含 `publish`。新平台先只开 `controller`，这也足够使用共享的文字聊天服务。接入语音频道或通话时，核心库和音频库都开启 `controller,publish`。
- **确认 WebRTC 来源**：用 `cargo tree` 检查 `webrtc` 和上面八个包都解析到仓库的 `vendor/`。漏掉补丁时版本号仍然相同，但代码不同，连接行为会和 Windows 端不一致。
- **仓库外的原型**：不想先建目录时，可以在任意位置建工程，每次调用 Cargo 都带上 `--config <farwing>/.cargo/farwing-rtc.toml`，从第一次解析依赖起就要带。[`xtask/tests/rtc_sources.rs`](../../xtask/tests/rtc_sources.rs) 检查的就是这条路径。
- **工具链**：Rust stable，开发使用 1.95。x86 和 x86_64 上要构建 AV1 软解的汇编内核，需要 NASM；其他架构不构建这部分。

应用启动时先做两件事：

```rust
// 线上使用的版本号属于可执行程序；不设置时用的是核心库自己的包版本。
farwing_client_core::product::set_version(env!("CARGO_PKG_VERSION"));
// 共享文案的语言由应用决定。
farwing_client_core::i18n::set(farwing_client_core::i18n::Language::ZhCn);
```

本机平台由核心库按编译目标得出（`product::platform()`），不需要应用传入。

## 4. 最小主控：从连接到出画面

先运行 [主控回环测试](../../crates/client-core/tests/portable_controller.rs)。两条用例都用真实 RTC 连接、FCT 握手和 H.264 软解，不需要窗口或音频设备。

- [共享连接示例](../../crates/client-core/tests/support/viewer.rs) 用 `ControllerConnection::establish_on` 接管已认证的信令，刻意不绑定端口隧道，等待文件通道就绪后请求采集、解码首帧。随后用同一条连接传输测试数据，验证诊断权限、数据先于就绪消息到达、校验失败和取消时的清理。
- [通道示例](../../crates/client-core/tests/support/control.rs) 和 [模拟被控端](../../crates/client-core/tests/support/host.rs) 展示底层消息交换。另一条用例还会触发 ICE 重启。

登录与取票、直连 TLS、真实网络的候选和最终窗口呈现仍要在目标平台验证。

### 先接入在线状态和设备列表

这一层不依赖播放器或被控实现。仅验证账号和设备同步时，`farwing-client-core` 可以关闭全部角色特性。

1. 通过 [`AccountDevice`](../../crates/client-core/src/account/client/mod.rs) 提供设备身份和凭据存储。直接使用 `Arc<AccountSession<D>>` 即可。应用另有账号对象时，让它实现 `AccountClient`，通过 `account()` 借出同一份会话。
2. 建立 [`session::presence::Profile`](../../crates/client-core/src/session/presence/online.rs)。`server` 用 [`ServerUpdates`](../../crates/client-core/src/account/server_changed.rs) 提供当前服务器设置的读写方法和临时覆盖标记。`start_network` 在收到首个 HELLO 后启动本机网络监视，没有监视任务时可以传入 `|| {}`。主控的 `connect_signal` 也可以复用 `Profile::connect`。
3. **先检查网络模式和连接归属。** `ActivePresence::start_account` 会主动连接服务器，不读取应用的网络偏好。启用仅直连模式时，应用显示离线并跳过该调用。存在多个进程时，先协调同一设备的连接归属，已有后台服务持有连接时可用 `ActivePresence::spawn` 观察它。见 [Windows 实现](../../src/session/presence.rs)。
4. 若由当前进程维护在线状态，在 Tokio 运行时内调用 [`ActivePresence::start_account(client, profile)`](../../crates/client-core/src/session/presence/active.rs)。持续读取 `events`。开启 `controller` 后，观看连接可复用同一设备和账号的在线连接。
5. 每次登录创建一份 [`DeviceSync`](../../crates/client-core/src/account/device_sync.rs)。定期调用 `poll(&client, emit)`，窗口隐藏时也要继续。收到 `DeviceChanged` 时调用 `change`，切回在线或收到 `DevicesResync` 时调用 `resynchronize`。通过 `detail` 请求设备详情。应用给结果附上本次登录的标识，见 [设备中心事件转换](../../src/application/app/device_sync.rs)。
6. 退出时等待 `DeviceSync::reset` 和 `ActivePresence::close`。单独关闭在线连接会保留登录。账号失效时，在线任务只清除匹配的登录凭据并发出 `AccountEnded`。独立观看窗口可用 `run_viewer` 跟随账号退出。

### 接入完整主控

以下会话接口都在 [`session::controller`](../../crates/client-core/src/session/controller) 下，启用 `controller` 特性即可使用。接入完整客户端时，先接好应用的设备和窗口，再调用共享的编排入口。

1. **绑定连接。** 用本机连接类型包装 `SessionPeer` 并实现 `AsRef<SessionPeer>` 和 `connection::ConnectionPeer`。在 `create` 里用 `SessionPeer::with_channels` 建立连接，在回调中打开通道、创建 `StreamControlHandle` 并调用 `channels::bind`。应用报告网络变化和本机显示信息，用 `MediaSupport` 提供解码器列表和 HDR 支持。共享库从当前网络配置读取加密策略，组装会话请求。先开文件或端口服务时也要提供可用的解码能力，之后观看能接着用这条连接。
2. **复用账号和配置。** 在 `AccountClient` 基础上实现 `connection::ServiceClient`，指定主控的 `Peer` 类型。`ConnectionPeer::sessions()` 返回应用内同一份长驻的 `Connections<Self>`，按主控与目标设备配对复用连接。`ConnectionPeer::network()` 返回该配置的 `NetworkProfile`。观看偏好、文件历史和转发规则也使用它的 `data_dir()`。
3. **接入观看。** 由 `viewing::ViewerClient` 提供登录、访客和在线状态，由 `Presentation` 和 `VideoPlayer` 接管窗口、解码和呈现。把目标、显示资源和取消信号交给 `viewing::run_viewer_connection_owner`，由它处理账号连接、远程协助、直连、重连与切换设备。要自己管理生命周期时，可调用 `resolve::resolve_connection_with_client` 或 `resolve::resolve_assist`，再调用 `ResolvedConnection::connect`。无窗口直连用 `direct::connect_headless`。
4. **接入数据服务。** [文件服务](../../crates/client-core/src/features/file_transfer/service.rs) 的 `start::<C, F>` 需要账号类型和 `LocalFiles` 实现，[端口服务](../../crates/client-core/src/features/port_mapping/service.rs) 的 `start::<C>` 只需要账号类型。界面通过返回的句柄发命令和读取快照。HELLO 完成后，文件等待 `SESSION` 和 `BULK`，端口转发等待 `TUNNEL`。通道可用后仍要遵守对端声明的能力与权限。
5. **释放连接。** 观看独占媒体，数据服务各自保留连接租约。关掉观看窗口时释放本地输入和音频，仍有数据任务时只停止画面采集。手动持有的连接应调用 `close`，最后一个使用者负责关闭信令。应用退出时先对各服务调用 `shutdown_all`，再关闭连接池，见 [Windows 退出顺序](../../src/session/controller/mod.rs)。

### 接入观看窗口

1. **解码切换。** 每路视频维护一份 [`DecoderCutoverState`](../../crates/client-core/src/media/decoder/stream.rs)。首次打开解码器时，`initial_geometry` 依次尝试可见尺寸、编码尺寸和启动提示尺寸。后续帧交给 `evaluate`，按返回值丢帧、请求关键帧或重置解码器。用 `token` 关联异步输出，更换解码实例时调用 `replace_instance`。参考 [Windows 解码流程](../../src/application/viewer/decode_pipeline.rs)。
2. **排队和呈现。** 为本地解码帧实现 [`Picture`](../../crates/client-core/src/media/present_queue.rs)，返回 90 kHz 的 RTP 时间戳。创建 `PresentQueue::new(catch_up)`，通过 `set_refresh` 传入所在显示器的刷新率。低延迟模式启用追帧，影院模式调用 `set_catch_up(false)`。解码线程 `push` 后处理被替换的帧，呈现线程用 `take` 取帧。暂时不能显示时用 `restore` 还帧，实际显示成功后调用 `shown`。应用负责线程同步和纹理所有权。
3. **画面与输入对齐。** 将宽高比和旋转应用到画面尺寸，再把画面尺寸、客户区尺寸和标题栏高度交给 [`video_rect`](../../crates/client-core/src/media/geometry/viewer.rs)。渲染、鼠标映射与覆盖层使用同一矩形。窗口尺寸调整使用 `WindowAspect`，工作区和标题栏均按物理像素传入。平台决定何时响应窗口事件和提交尺寸请求。
4. **绘制界面。** 在创建 egui 上下文后设置字体并调用 [`theme::configure`](../../crates/ui/src/theme.rs)。[`viewer`](../../crates/ui/src/viewer.rs) 接收标签与当前状态，调用方处理返回的交互结果。`screen_tab` 的关闭提示传 `None` 时，图标区域也用于选择标签。[`hud::compact`](../../crates/ui/src/hud.rs) 接收双声道线性电平、静音状态和文本绘制回调。性能快照、告警与本地化仍由应用提供，参考 [Windows 适配](../../src/application/viewer/hud.rs)。

### 观看窗口的输入与重绘

启用 `controller`。窗口输入策略放在 `farwing_client_core::features::remote_input`，可直接用于其他窗口框架。使用 egui 的应用还可复用 `farwing-ui` 的重绘调度和全屏工具栏。

| 接入点 | 应用传入 | 共享实现负责 |
| --- | --- | --- |
| [`key_route::KeyRoute`](../../crates/client-core/src/features/remote_input/key_route.rs) | 稳定的本地按键和鼠标按钮槽位、窗口标识、事件时间、可选的物理键码 | 区分当前窗口与上次取得控制时按住的键，关联采集与窗口两路事件，按顺序取出就绪事件 |
| [`pointer`](../../crates/client-core/src/features/remote_input/pointer.rs) | 客户区物理坐标、画面矩形、缩放比例、界面遮挡判断和屏幕尺寸 | 判断画面命中、限制拖动范围、映射绝对和相对鼠标、处理滚轮、触点编号与笔事件 |
| [`window::WindowInput`](../../crates/client-core/src/features/remote_input/window.rs) | 每个窗口各一份状态，输入修饰键、按下、失焦和遮挡事件 | 决定是否取消拖放、执行一次快捷键、消费重复按键或释放输入。应用根据 `Dispatch` 执行操作 |
| [`viewer_shortcuts::Runtime`](../../crates/client-core/src/features/viewer_shortcuts.rs) | 每份配置一个实例，提供系统保留组合检查、文件路径和跨进程锁 | 读取、校验和匹配 `shortcuts.json`，保存时比较旧内容，刷新失败时保留上次有效的绑定 |

**按键先分用途。** 快捷键沿用本机配置格式第 1 版的键号和四个修饰位，用 `key_code`、`modifiers` 和 `Runtime::match_key` 匹配。发送远程按键时需要单独映射为协议的 HID 用法码。本地槽位、配置键号和 HID 用法码不能互换。原生键盘布局、输入法和全局快捷键冲突由平台处理。参考 [Windows 键盘采集](../../src/application/viewer/windows_keyboard.rs)和[快捷键配置](../../src/application/viewer_shortcuts.rs)。

**焦点决定输入归属。** 每次取得控制时只采样有对应抬起事件的物理按键和按钮，键盘与鼠标使用互不冲突的槽位。输入法组合事件和合成文本消息不能参与按键归零判断，否则会一直等待并不存在的抬起事件。失去控制时调用 `KeyRoute::deactivate`，并通过 `RemoteInput` 暂停原窗口的输入。只提供窗口事件的平台可以从 `KeyRoute::window` 开始。拖放期间 Esc 优先取消拖放。窗口失焦和被遮挡都会释放输入，只有失焦才清除本地修饰键、拖放和文本输入归属。鼠标移动和按键边沿交给 `MouseTarget::report`，中途移出画面也要交付原窗口的抬起事件。参考 [Windows 指针采集](../../src/application/viewer/windows_mouse.rs)和[观看窗口](../../src/application/viewer/windows_presenter/player.rs)。

**每个窗口单独调度重绘。** [`FrameSchedule`](../../crates/ui/src/window.rs) 使用显示器刷新率（毫赫兹）和单调时钟。用 `request` 传入当前会话代次及 egui 绘制轮次，窗口移动或 DPI 变化时更新刷新率。等待动画限制在约 60 Hz，播放窗口的交互重绘跟随显示器。视频帧仍由呈现线程单独调度。全屏时可用 [`FullscreenChrome`](../../crates/ui/src/viewer/fullscreen.rs) 管理工具栏的展开、自动收起与鼠标命中，应用提供按钮和本地化提示。

### 网络配置和直连

每份应用配置建立一个 [`NetworkProfile`](../../crates/client-core/src/transport/nat.rs)。`ConnectionPeer::network()` 返回 `&'static NetworkProfile`，可以用 `static LazyLock` 让同一配置下的会话和后台监视任务复用它。Windows 的[创建入口](../../src/transport/mod.rs)分别在用户进程和后台服务中运行，后台服务的设置仍通过原有管道管理。

构造时传入配置目录读取函数和 IPv4 默认路由读取函数。后者是 `fn() -> Option<farwing_net::nat::Network>`，不能捕获局部变量。还没有路由探测实现时可以传 `|| None`，共享库会跳过 NAT 行为探测。

| 功能 | 共享库负责 | 应用负责 |
| --- | --- | --- |
| 网络设置 | `load()` 重读 `network.json`，`current()` 读取缓存，`save()` 校验并保存，`subscribe()` 观察变化 | 在设置页使用缓存。后台进程修改文件后主动重读，订阅本身不监视磁盘 |
| NAT 发现 | `config()` 重读开关并提供 RTC 配置。`run_monitor` 按需获取服务器探测地址，合并短时间内的路由变化 | 从 `discovery.monitor()` 取得唯一的监视器，传入服务器配置读取函数和网络变化通知，保持平台监听器存活。见 [Windows 接线](../../src/transport/nat/mod.rs) |
| 局域网发现 | [`direct::lan`](../../crates/client-core/src/transport/direct/lan.rs) 负责查询、应答、签名核验和去重，优先采用物理局域网网卡收到的地址 | 主控给 `discover` 传入等待时间和 IPv4 地址列表。被控端给 `Responder::start` 提供公告内容和可重复调用的网卡枚举函数 |
| 直连记录 | [`NetworkProfile::records`](../../crates/client-core/src/transport/direct/store.rs) 保存已知主机和账号设备列表。`host` 特性还提供信任设备与好友授权记录 | 账号退出时清理账号缓存。应用自行保管密钥，后台服务保留自己的配置目录 |
| 服务器地址变化 | [`ServerUpdates`](../../crates/client-core/src/account/server_changed.rs) 处理 `server.changed` 和票据中的新地址。确认可访问且原配置仍有效后才保存 | 提供当前服务器的读取、保存和临时覆盖状态。见 [Windows 服务器配置](../../src/account/server.rs) |
| 局域网唤醒 | [`features::wol`](../../crates/client-core/src/features/wol.rs) 解析目标，选择同网段网卡并构造唤醒包和广播目的地址 | 枚举有序的物理网卡并绑定发送。中继仍由宿主在发送时检查授权、连接和网卡变化 |

新平台主控可以直接连接现有 Windows 被控端。被控端直连的 [TLS 配置和 ICE 端口选择](../../crates/client-core/src/transport/direct/listener.rs) 已可共享，监听、授权确认和常驻进程仍由宿主负责。

### 接入被控会话

启用 `farwing-client-core` 的 `host` 特性。被控端可以单独使用会话驱动，不要求本机同时具备主控或窗口界面。完整的非 Windows 被控端仍需接入原生媒体与输入服务，直连记录还有第 7 节所述的协议限制。

1. **为每次登录或访客身份创建一份会话。** 实现 [`session::host::Backend`、`Access` 和 `MediaPeer`](../../crates/client-core/src/session/host/backend.rs)。用 `Session::new(backend, router, events)` 创建[驱动](../../crates/client-core/src/session/host/driver.rs)，直连监听和驱动共用一个 `Router`。没有额外本机事件时传入 `()`。有服务器时通过 `presence::Profile::serve` 驱动它，仅直连时调用 `serve_offline`。信令重连复用原会话，退出时等待 `close`。参见 [Windows 在线状态接线](../../src/session/presence/hosting.rs)。
2. **先校验权限，再占用名额。** 驱动负责校验入会请求、用途及权限上限。用 [`Authority` 和 `Grants`](../../crates/client-core/src/features/host/access.rs) 维护本机许可和绑定到单个会话的授权。变更授权时，同一参与者的准备任务和各路媒体都应看到更新。失去本次用途所需权限时，驱动结束该参与者的会话。通过 [`Registry<T>`](../../crates/client-core/src/features/host/access/registry.rs) 管理本机参与者和轨道，`T` 留给原生资源。登记、检查租约及人数限制在同一把锁下完成。禁止某人控制时保留观看，断开该参与者时释放其名额。
3. **同步登记，异步准备媒体。** 在 `Backend::prepare` 返回前占用名额。返回的任务负责准备媒体并交付一个持有登记凭据的 `MediaPeer`。布局由同一房间的参与者共用，最后一人离开到下一次轮询之间可能还留着旧布局，复用前确认它仍可附着。准备失败要归还引用和名额。取消通知也可能在准备任务返回之后到达，成功交付但已失效的连接会由驱动调用 `close`。参见 [Windows 后端](../../src/session/host.rs)。
4. **处理本机事件。** 可选的 `LocalEvents` 负责应用自己的确认和系统操作。只有确认需要结束全部会话时，才等待 `handle` 收到的 `disconnect`。单个参与者的离开、禁控和撤权不走这条路径。

[无设备驱动测试](../../crates/client-core/src/session/host/driver/tests.rs) 展示了离线信令、准备期间撤权、名额回收和服务器断开后的直连保留。Windows 的设备探测、显示器恢复和系统操作仍需单独验收。

### 文字聊天

[聊天服务](../../crates/client-core/src/features/chat/service.rs) 与 [WebSocket 传输](../../crates/net/src/chat.rs) 分开。应用只通过聊天服务发起请求，不必自己处理连接票据、心跳、重连和服务端推送。

1. 为桌面或移动端实现 `chat::service::Frontend`。提供已登录的 `ServiceClient` 类型、重绘通知、图片解码与下载文件的本地目标路径。图片类型由应用决定，核心库不持有窗口句柄。
2. 调用 `ChatService::start(client, runtime, frontend)`。窗口通过 `view()` 读取共享快照，通过 `set_focus`、`set_hidden` 和 `activity` 更新焦点、可见性与活跃状态。收到连接由另一端接管的通知后，等用户主动选择 `take_over()` 再恢复。退出账号时调用 `stop()`。
3. [历史缓存](../../crates/client-core/src/features/chat/cache.rs) 可选。按服务器和账号隔离，每个频道保留最近 200 条。接入时提供保护和解保护字节的函数，无法安全保存时让 `cache()` 返回 `None`。应用在退出时清理缓存。参见 [Windows 的 DPAPI 适配](../../src/features/chat/cache.rs)。
4. [消息列表](../../crates/client-core/src/features/chat/list.rs) 的 `Heights` 可以计算可见行范围。控件绘制、字体和纹理生命周期仍由应用管理。

### 语音频道和私信通话

[语音连接](../../crates/client-core/src/features/chat/voice_link.rs) 在聊天服务上管理加入、退出、通话、静音、共享和控制申请。文字聊天不需要实现语音接口。

- **连接聊天与媒体。** 实现 `VoiceFrontend`，每份账号上下文持有一个 `VoiceLink::new(media, settings)`。在 `Frontend::voice_push` 中调用 `handle_voice_push`，在 `stopped` 中调用 `stop_voice`。语音推送在聊天快照刷新前处理，加入中的消息会等本机拿到参与者编号再处理。
- **接入语音。** [`voice::session::Backend`](../../crates/client-core/src/features/voice/session.rs) 提供本机媒体资源。标准实现可以使用 [`farwing_audio::voice::engine::Engine`](../../crates/audio/src/voice/engine.rs) 和 `share::sender`。共享音频库负责分块、降噪、回声处理、混音以及 Opus 收发。
- **接入系统音频和按键。** 启动时通过 [`set_device_hooks`](../../crates/audio/src/voice/mod.rs) 注册本机实现。未提供 `key_down` 时请使用语音激活模式，按键说话和全局静音快捷键都无法生效。未提供 `echo_reference` 时，采集端拿不到设备播放的回声参考。
- **发送共享声音。** 在 Tokio 运行时中创建 [`share::sender`](../../crates/audio/src/voice/share.rs)，把返回的回调交给独立的音频采集线程。回调内部使用 `block_on` 写入音频包，在异步任务中直接调用会触发 panic。
- **接入画面。** 摄像头和屏幕采集通过 [`media::publish::video`](../../crates/client-core/src/media/publish/video.rs) 的 `Capture`、`Frame`、`Encoder` 接口提供。应用决定怎样打开设备、选择共享窗口、采集共享声音以及解码和显示画面。轨道布局和 ICE 收集由 [网络库](../../crates/net/src/rtc/voice/publish.rs) 处理。参见 [Windows 语音后端](../../src/features/voice/session.rs)。
- **保留用户设置。** 使用 [`VoiceSettings`](../../crates/client-core/src/features/voice/settings.rs) 读写当前配置下的 `voice-settings.json`。设置页的麦克风试录、图片纹理和设备选择见 [Windows 聊天入口](../../src/features/chat/service.rs)。

### 接入剪贴板

[`features::clipboard`](../../crates/client-core/src/features/clipboard/transport.rs) 管理每条连接的剪贴板请求、分片、流量额度和取消。应用实现 `Backend`，用 `Clipboard::new(backend, transfer::kind::CLIPBOARD, None)` 创建交换对象并放入 `ControlEndpoints::clipboard`。共享的 `Clipboard` 已实现观看控制的设备接口。若应用需要自己的包装类型，须在 `endpoints::Clipboard::exchange()` 返回同一交换对象的克隆，默认的 `None` 会跳过收发。主控的 `channels::bind` 会启动发送任务并自动分发消息。普通请求和格式列表走 `SESSION`，大内容和额度走 `BULK`，同一连接只启动一次发送任务。

1. **先验证传输。** 用 [`MemoryClipboard`](../../crates/client-core/src/features/clipboard/memory.rs) 代替系统剪贴板，参考[通道路由测试](../../crates/client-core/src/session/controller/channels.rs)。它能在同一进程中的两个对象间传送格式、内容和文件，适合在没有桌面的环境中测试。真实设备只声明已经接入的格式与能力。
2. **接入系统剪贴板。** 在 `activate` 和 `remove` 中管理本机监听。用户复制时通过 `Session::offer` 发布可用格式。对端的 `offer` 回调安装延迟读取对象，实际粘贴时再调用 `Session::data`、`descriptors` 或 `read_file`。收到 `request` 时，用 `respond`、`respond_data` 或 `refuse` 回应。不自动同步时，用户仍可在获准后主动调用 `pull`。这些读取方法和 `pull` 都会阻塞，连续 30 秒没有进展才超时。请从专用线程或 `spawn_blocking` 中调用，让负责接收远端响应的异步任务能继续运行。
3. **处理线程和权限。** 需要切换到系统线程的命令使用弱引用，执行时用 `Session::valid(epoch)` 核对原会话。同步粘贴等待期间，平台可实现 `pump` 处理系统消息。暂停时共享库取消等待并使旧数据失效，仍允许发送终止和释放消息。Windows 的 [OLE 适配](../../src/features/clipboard/mod.rs) 与[系统线程](../../src/features/clipboard/native.rs)可以作为参考。

Windows 被控端由[用户会话代理](../../src/features/host/clipboard/agent.rs)控制剪贴板授权。拖放有自己的授权和文件交换，关闭普通剪贴板自动同步不会代替拖放权限检查。

### 接入文件拖放

[`features::drag_drop`](../../crates/client-core/src/features/drag_drop/mod.rs) 管理握手、连接标识、指针归属、拖放阶段、超时和取消。新平台实现 [`Backend`](../../crates/client-core/src/features/drag_drop/backend.rs)，每条连接可传入不同实例。后端的克隆应指向同一个本机桌面或窗口调度器。还未提供原生拖放时，保留 `ControlEndpoints::watching()` 的空设备，通道使用 `()` 即可。

**只接入主控时**，本机向远端拖入文件要提供选区图像和私有文件交换。从被控端拖出文件时，用 `start(None, …)` 交给本机物理指针。`portal`、`OriginalDrag` 和带远端坐标的 `start(Some(position), …)` 只由被控端使用。主控实现仍要满足接口签名，未支持的被控入口可直接返回错误。

1. **主控接线。** 用 `drag_drop::controller::Controller::new(backend)` 创建一次主控对象，把同一个对象的克隆分别交给 `ControlEndpoints::drag_drop` 和 `channels::bind` 的最后一个参数。前者接收输入和权限状态，后者收发拖放消息。见 [Windows 通道绑定](../../src/session/controller/channels.rs)。
2. **拖入文件。** 本机窗口把路径和归一化坐标传给 `begin`，用返回的 `Ticket` 更新位置。等对端反馈 `Stage::Dragging` 且效果为 `COPY` 后才能提交。松开鼠标后，对端可能仍在读取文件，应等文件提供方报告完成。取消或失去授权时，停止原生操作并释放指针。
3. **拖出并交还。** `probe` 接管当前按住的鼠标。被控端的后端用 `Portal` 获取原拖动的选区，释放 `Portal` 时结束捕获。只有相同连接、拖放标识和窗口的手势可以交还。鼠标移回原窗口时用 `return_enter` 提供最新位置，等接收端拖动结束和原手势恢复两件事都完成后再恢复输入。不要合成第二次按下。
4. **传递文件。** 每次拖放用 `isolated_files` 建一个独立的文件交换，使用 `transfer::kind::DRAG`，只接受文件操作，并保留传入的许可检查。拖放命令和文件请求经 `SESSION`，文件块和流量额度经 `BULK`。不向系统剪贴板发布文件。平台在拥有手势的线程上创建本机文件对象并发送事件，不能在网络收包任务里等待本机粘贴。
5. **被控接线。** `Endpoint::new(Role::Host, backend)` 返回端点和发送队列。用户会话代理通过 `host_policy` 传入当前连接标识、授权和屏幕布局。共享库负责屏幕坐标换算和过期消息处理，平台在发布文件和落点前仍需核对桌面可用性与许可。Windows 的 OLE 对象在[平台适配层](../../src/features/drag_drop/mod.rs)创建。

**线程约定。** 共享库从异步拖放任务调用后端，在阻塞线程上执行 `selection` 和 `FileOffer::prepare`。本机文件对象必须在拥有手势的线程上创建。清理时会同步调用 `OriginalDrag::cancel`、`FileOffer::cancel` 和 `DragSession::cancel`，这些方法应发出取消通知并尽快返回，不能等待窗口线程退出。

[无窗口回环测试](../../crates/client-core/src/features/drag_drop/tests.rs) 使用两端真实状态机和内存文件交换，覆盖文件内容、权限撤回、连接替换、目标屏幕变化和原手势交还。[主控通道测试](../../crates/client-core/src/features/drag_drop/controller.rs) 还检查重绑后忽略旧通道、关闭时立即释放指针。原生窗口间的拖入、拖出、拖回和取消还需在两台设备上用鼠标验证。

### 远程诊断与升级后的重连

- **下载诊断包。** 用户主动发起时调用 [`diagnostics::remote::service::start`](../../crates/client-core/src/diagnostics/remote/service.rs)，传入账号、设备、连接选项和返回本地目录的函数。共享库会刷新设备列表，目前只接受具备诊断能力、在线且可控的 Windows 被控端。检查通过后取得数据租约。收到被控端的许可后才调用目录函数。界面按主控和目标设备 ID 调用 `snapshot` 和 `cancel`，退出时调用 `shutdown_all`。见 [Windows 目录适配](../../src/diagnostics/remote/service.rs)。
- **收取数据。** `channels::bind` 会自动路由诊断帧。`SESSION` 传请求和就绪信息，`BULK` 传数据和流量控制消息，两条通道之间没有先后保证。共享库限制归档最大为 32 MiB，核对长度和 SHA-256 后再把临时文件改成正式文件。下载失败或取消只释放本任务的租约。
- **显示升级状态。** 当前仅在经账号连接到 Windows 被控端时观察本地发起的升级。直连和远程协助不启用此流程。应用通过 `StreamControlHandle::remote_upgrade()` 取得[观察对象](../../crates/client-core/src/features/remote_upgrade.rs)，根据 `started_at()` 显示进度并暂停输入。收到 `HOST_EVENT{UPDATING}` 后，原连接一旦断开就开始检查目标是否恢复。若迟迟未断开，首次通知 21 秒后进入检查，重复通知不会延长等待。主控无法通过这条消息发起安装。

本地唤醒通过 `connection::deliver_local_wake` 接入，服务端回执确认同网段后才调用本机广播。

### 底层接口对照

`SessionPeer` 已经安装轨道、连接状态回调和网络统计。使用完整主控时，这些步骤由共享库执行。自行组装轻量主控时可以按下表逐项接入。

| 阶段 | 共享库提供 | 应用提供 |
| --- | --- | --- |
| 身份与登记 | `account::auth::NativeIdentity`、`account::registration::Registration` | 身份的存储（`IdentityStore`）；登记用的 `DeviceProfile`：设备名、系统版本等可以登记的事实 |
| 服务器与登录 | `account::server::ServerConfig`、`account::compat::check`、`account::login`、`account::client::AccountSession` | 配置目录；登录信息的存储（`SessionStore`）；把这些接到账号会话上（`AccountDevice`） |
| 取得信令连接 | 经服务器：`AccountSession::join_device` 得到票据，`SignalSession::connect` 建立连接。直连：`SignalSession::direct` 接管一条已完成认证的流 | 要连接的设备；取消信号 |
| 开始会话 | `negotiation::build_session_start`、`SignalSession::start_controller`，返回 `ControlSessionInfo` | 本机能解码的格式（`ConnectOptions::decoders`）和用途 |
| 建立连接 | `farwing_net::rtc::controller::ControllerPeer`；`receive::add_tracks` 按约定的顺序加入音视频段；`open_channels` 打开数据通道 | ICE 策略：先用 `ControlSessionInfo::transport` 把服务器的限制和用户的偏好合并；NAT 配置 |
| 接收媒体 | 多轨用 `receive::attach`，只看一条视频用 `receive::video_only` | 实现 `TrackOutput`，或直接从 `video_only` 返回的队列取帧 |
| 协商 | `SignalSession::negotiate`：应答与连接的时限、代次、身份校验、候选交换、错误分类 | 实现 `ControllerEndpoint` |
| 观看 | `ViewerControl`：HELLO、显示列表、选屏、采集请求；`preferred_track` 选轨 | 把 CONTROL 和 SESSION 两条通道的消息交给它 |
| 完整的观看控制 | `controller::handle::StreamControlHandle`：在上一行之上再管画质与帧率、显示设置、控制权、批注、摄像头、麦克风协商、偏好保存 | 本机设备的接口（第 5 节）；没有的设备用 `NoDevice` |
| 键鼠输入 | `features::remote_input` 提供按键归属、指针映射、窗口策略和 `RemoteInput` 发送队列 | 采集本地事件、读取键盘布局、执行输入捕获和释放（第 4 节） |
| 声音与麦克风 | `farwing_audio::playback::AudioPlayback`：收包、抖动缓冲、解码、混音、输出到设备。`farwing_audio::microphone::Microphone`：采集、编码、发送。两者实现了下面两行要用的 `Playback` 和 `Microphone` 接口 | 把它们放进 `ControlEndpoints`；设备选择、音量和电平的界面 |
| 连接对象 | `session::controller::peer::SessionPeer`：RTC 连接、桌面会话的轨道、麦克风发送、统计和关闭顺序都在里面，并且实现了 `ControllerEndpoint`。`install_rtp_forwarder` 给出收到的轨道，声音直接交给播放 | 在 `bind` 回调里打开并绑定通道；NAT 设置（`farwing_net::nat::Config`） |
| 经服务器转发 | `SessionPeer::start_forwarding`：跟随被控的转发指示，加入和离开转发房间、选层、更换帧密钥，画面和声音在关键帧处无缝切换 | 服务器接口（`ServerApi`）、会话号，以及读取“积极打洞”设置的函数 |
| 通道绑定与路由 | `session::controller::channels::bind`：把打开的数据通道接到观看控制、剪贴板、拖放、文件传输、端口转发和远程诊断上，按帧类型分发收到的消息，并启动下面的发送循环 | 应用自己的通道功能（`ChannelFeatures`，可以不提供） |
| 发送 | `session::controller::senders`：会话通道的请求、控制通道的握手、键鼠输入的可靠发送 | 由上一行启动，不需要另外接线 |
| 连接统计 | `session::controller::statistics::sample_network_performance`：每秒取一次选中的路径和往返时延，供统计显示和重传计时，并驱动观看控制的超时 | 使用 `SessionPeer` 时自动启动，手动组装时在连接建立后启动一次 |
| 保存的选择 | `features::viewing_settings::store::ViewingSettingsStore`：每个账号、每台设备的画质、音量、麦克风质量、摄像头参数和设备偏好，`bind` 和 `bind_local_preferences` 在用户改动后自动保存。`features::port_mapping::store::Store`：端口转发规则 | 本配置的数据目录 |
| 运行与退出 | `SignalSession::run_controller`：服务器推送、中继更新、网络变化后的 ICE 恢复、关闭顺序 | 实现 `NetworkEvents`；一个结束信号 |

几个容易出错的地方：

- **先装接收，再装应答。** `receive::attach` 或 `receive::video_only` 要在安装远端描述之前调用；`ControllerPeer::on_state` 要在发出第一个 Offer 之前注册，只注册一次。
- **及时取帧并回报。** `video_only` 的队列没有上限，消费方要及时取走。每一帧解码后用 `completion.complete(...)` 报告结果：成功、需要关键帧或出错。接收端靠这个结果做恢复。
- **收到、解码、呈现是三件事。** 库只知道前两件，画面是否真的显示出来由应用确认。
- **关闭由 `run_controller` 统一执行。** 它依次停止网络控制、让应用收回本地输入、关闭信令、调用 `ControllerEndpoint::close`。你的 `close` 里先结束自己的任务，再关闭连接，参考测试里的 `Viewer` 就是这样做的。
- **不要自己计时。** 等待应答 40 秒、应答后连通 12 秒都在共享的协商里，应用只需要显示进度（`NegotiationReporter`）。

本机能解码什么，由应用如实声明。[`farwing-codec`](../../crates/codec) 自带的软解：

| 格式 | 软解 |
| --- | --- |
| H.264 | 所有架构 |
| AV1 | 仅 x86 和 x86_64 |
| H.265 | 没有，需要平台的硬件解码 |

Windows 的探测逻辑在 [`src/media/decoder/mod.rs`](../../src/media/decoder/mod.rs)，可以对照它决定声明哪些格式、尺寸和位深。

## 5. 应用要实现的接口

| 接口 | 定义在 | 用途 | Windows 的实现 |
| --- | --- | --- | --- |
| `IdentityStore` | [`account/registration.rs`](../../crates/client-core/src/account/registration.rs) | 保存本机的安装身份，包括设备密钥 | [`src/account/auth/mod.rs`](../../src/account/auth/mod.rs) |
| `SessionStore` | [`account/auth/mod.rs`](../../crates/client-core/src/account/auth/mod.rs) | 保存登录 | 同上 |
| `AccountDevice`、`AccountClient` | [`account/client/mod.rs`](../../crates/client-core/src/account/client/mod.rs) | 把登记流程和两种存储交给账号会话 | [`src/account/client/mod.rs`](../../src/account/client/mod.rs) |
| `AssistCodes` | [`account/assist.rs`](../../crates/client-core/src/account/assist.rs) | 保存远程协助用过的访问码 | [`src/account/auth/assist.rs`](../../src/account/auth/assist.rs) |
| `ConnectionPeer`、`ServiceClient` | [`connection.rs`](../../crates/client-core/src/session/controller/connection.rs) | 连接池、账号、信令、设备能力和本机通道 | [主控适配](../../src/session/controller/connection.rs)、[通道绑定](../../src/session/controller/channels.rs) |
| `ViewerClient`、`Presentation`、`VideoPlayer` | [`viewing.rs`](../../crates/client-core/src/session/controller/viewing.rs) | 登录和在线状态、窗口与播放器 | [账号和在线状态](../../src/session/controller/viewing.rs)、[观看窗口](../../src/application/viewer/window.rs) |
| `LocalFiles` | [`file_transfer/storage.rs`](../../crates/client-core/src/features/file_transfer/storage.rs) | 本地路径规则、目录与文件操作、临时文件和写入完成后的落盘 | [`NativeFiles`](../../src/features/file_transfer/local.rs) |
| `HostHistory` | [`transport/direct/client.rs`](../../crates/client-core/src/transport/direct/client.rs) | 低层直连和配对使用的历史接口。`NetworkProfile::records` 已经实现 | [配对接线](../../src/transport/direct/client.rs) |
| `ControllerEndpoint`、`NetworkEvents` | [`session/signal/driver.rs`](../../crates/client-core/src/session/signal/driver.rs) | 协商和保活访问连接的入口；本机网络变化。用 `SessionPeer` 时前者已经实现 | [`src/transport/signal/controller.rs`](../../src/transport/signal/controller.rs) |
| `TrackOutput`、`ReceiveStats` | [`rtc/receive/`](../../crates/net/src/rtc/receive) | 多轨接收时把视频帧和音频交给播放器。用 `SessionPeer` 时前者已经实现 | [`session/controller/tracks.rs`](../../crates/client-core/src/session/controller/tracks.rs) |
| `Playback`、`Clipboard`、`Microphone`、`DragDrop`、`Local` | [`controller/handle/endpoints.rs`](../../crates/client-core/src/features/stream_control/controller/handle/endpoints.rs) | 观看控制和连接对象驱动本机设备时调用的那一部分：声音播放、剪贴板、麦克风、拖放，以及只有应用知道的本机信息。`Playback` 和 `Microphone` 已由 `farwing-audio` 实现 | [`src/features/stream_control/controller.rs`](../../src/features/stream_control/controller.rs) |
| `OutputHooks` | [`crates/audio/src/playback.rs`](../../crates/audio/src/playback.rs) | 可选。平台给声音输出加的东西：系统音量合成器里的会话，以及把通话的声音交给本机的采集去消除。进程启动时用 `set_output_hooks` 登记一次 | [`src/media/audio/mod.rs`](../../src/media/audio/mod.rs) |
| `DeadlineTimer` | [`features/remote_input.rs`](../../crates/client-core/src/features/remote_input.rs) | 可选。鼠标节流用的定时器，不提供时用运行时自带的 | [`src/features/remote_input.rs`](../../src/features/remote_input.rs) |
| `clipboard::Backend` | [`clipboard/transport.rs`](../../crates/client-core/src/features/clipboard/transport.rs) | 本机格式、复制通知、按需读取及系统线程调度 | [`src/features/clipboard/mod.rs`](../../src/features/clipboard/mod.rs) |
| `drag_drop::Backend`、`FileOffer`、`DragSession`、`Portal`、`OriginalDrag` | [`drag_drop/backend.rs`](../../crates/client-core/src/features/drag_drop/backend.rs) | 本机文件对象、指针与原手势的接管和恢复 | [Windows 适配](../../src/features/drag_drop/mod.rs) |
| `ChannelFeatures` | [`session/controller/channels.rs`](../../crates/client-core/src/session/controller/channels.rs) | 可选。共享的 `drag_drop::controller::Controller` 已实现通道绑定、拖放帧分发和关闭处理。未接入时丢弃拖放帧 | [`src/session/controller/channels.rs`](../../src/session/controller/channels.rs) |

存储类接口有两点要照做：

- 密钥和令牌放进系统的安全存储，不写进普通配置文件。其余设置用 [`storage`](../../crates/client-core/src/storage.rs) 写到应用选定的配置目录。
- `clear_if_matches`、`save_if_matches`、`replace_if_matches` 是“比较后更新”。只要同一份配置可能被多个进程使用，例如界面进程和后台进程，比较和写入就必须在同一把锁里完成。

观看控制通过 `ControlEndpoints` 使用本机设备。可先用 `ControlEndpoints::watching()` 接入无声观看，再按需替换其中的 `NoDevice`。仅听声音的模式需要接入真实的 `Playback`。接收统计用 [`diagnostics::performance::PerformanceMonitor`](../../crates/client-core/src/diagnostics/performance.rs)，它实现了 `ReceiveStats`，并给出延迟、卡顿和健康度的快照。

保存服务器地址之前，先调用 `account::compat::check` 和 `account::compat::admit`。它们判断服务器和本客户端的协议版本是否兼容、服务器是否关闭了客户端会用到的功能，并给出可以直接显示的文案。

## 6. 仍在 Windows 程序里的部分

共享库负责在线连接、设备同步、主控会话、重连、通道、观看控制、音频处理、剪贴板交换、拖放会话、文件传输任务与历史、端口转发规则与运行状态。Windows 应用仍负责下列功能。

- 协调同一设备的多个进程，选择前台连接或常驻服务，读取服务快照并转发本机操作。

- Win32 原始输入、钩子、焦点和按键采样、扫描码转换、输入法、光标捕获及快捷键文件监听。网页端的映射在 [`server/web/src/lib/input.ts`](../../server/web/src/lib/input.ts)，消息定义见 [对端消息定义](../protocol/peer-messages.md)。
- 剪贴板格式注册、系统通知、OLE 延迟读取与消息泵，以及拖放窗口、文件对象、选区图像、鼠标状态和原手势的系统操作。
- 文件路径和目录句柄、临时文件提交、文件传输与端口转发的界面。
- 本机解码能力和显示器探测、窗口呈现、网络变化通知、本地唤醒、升级提示与输入拦截、诊断日志脱敏与打包、保存目录选择。
- 系统音频设备接线、按键状态、回声参考、本机摄像头与窗口采集、解码呈现。
- 聊天、通话和设备选择界面，图片纹理、DPAPI 缓存保护、下载路径选择和麦克风试录。
- 设备中心专用样式、系统字体、品牌素材、托盘和窗口循环，见 [`src/ui`](../../src/ui)。
- 被控端的本机采集、编码器接入、输入注入、显示器布局恢复、参与者提示和系统操作。

### 桌面窗口有哪些可以复用

新桌面端可以沿用现有界面和交互设计。下表区分已经放入共享库的代码和仍需从 Windows 根包提取的代码。

| 现有实现 | 新桌面端如何复用 |
| --- | --- |
| [观看会话](../../crates/client-core/src/session/controller/viewing.rs)与[远程输入](../../crates/client-core/src/features/remote_input.rs) | 已可使用。实现 `Presentation` 和 `VideoPlayer`，把本地输入事件交给共享的输入状态机 |
| [桌面界面库](../../crates/ui/src) | 可复用主题、菜单行、输入控件、连接进度、画面标签、标题栏按钮和紧凑性能面板。应用提供本地化标签，参考 [Windows 文案接线](../../src/ui/controls/viewer_caption.rs) |
| [解码切换](../../crates/client-core/src/media/decoder/stream.rs)、[画面队列](../../crates/client-core/src/media/present_queue.rs)与[画面几何](../../crates/client-core/src/media/geometry/viewer.rs) | 可直接使用，平台只需适配解码帧、显示参数和渲染资源。可独立于 egui 使用 |
| [窗口循环](../../src/ui/windows.rs)与[画面呈现](../../src/application/viewer/windows_presenter/renderer.rs) | 已可复用窗口输入策略、重绘调度和全屏工具栏。平台仍负责原生事件循环、窗口创建与销毁、焦点与尺寸操作、设备和呈现 |

要用到其中一项时，不要复制代码。先提一个只做提取的 PR：把与平台无关的部分从根包移到共享库，Windows 的行为不变。它合并之后再提平台侧的 PR。提取类的改动越小越容易合并，一次只动一个功能。

## 7. 协议上要注意的

- **版本必须相同。** 客户端和服务端、客户端和客户端之间都要求协议版本一致，见 [Farwing Protocol 规范](../protocol/farwing-protocol.md) 第 1.1 节。协议升级时所有端一起升级。
- **只声明真正具备的能力。** 设备登记时的能力和 HELLO 里的功能表都是这样。底层回环测试用空的功能表完成了 HELLO 和选屏，共享连接测试只额外声明了文件能力。新平台可以从空表开始，做完一项加一项。
- **被控方向有已知缺口。** 例如直连记录（`DirectRecord`）只带主控的平台，被控会被当成 Windows。接入非 Windows 被控之前要先改协议，这需要单独讨论。
- **共享文案有两种语言。** [`crates/client-core/src/i18n`](../../crates/client-core/src/i18n) 里每条文字都有简体中文和 English，新增时两种都要写，规则见 [界面语言](../i18n.md)。

## 8. 验证

在仓库根目录运行。在目标平台运行各库的测试，可跳过未接入的声音和界面库。最后一条检查独立工程能否拿到同一套 WebRTC 来源。

```sh
cargo test --locked --manifest-path crates/net/Cargo.toml --lib
cargo test --locked --manifest-path crates/client-core/Cargo.toml --all-features --lib
cargo test --locked --manifest-path crates/client-core/Cargo.toml --features controller --test portable_controller
cargo test --locked --manifest-path crates/audio/Cargo.toml --features controller,publish --lib
cargo test --locked --manifest-path crates/ui/Cargo.toml --lib --test viewer
cargo test --locked --manifest-path xtask/Cargo.toml --test rtc_sources
```

然后是应用自己的检查：能登录、能列出设备、连接后出画面、断网再恢复后画面继续、关闭窗口后进程干净退出。

## 9. 提交 PR

- 基于 `next` 分支，一个 PR 只做一件事。
- 共享库的改动和平台代码分开提交。仓库暂时没有 CI，共享库的改动要在 Windows 上复核，请尽量小，并说明改动的原因。
- 平台 PR 不改 `vendor/`、`server/` 和 `crates/protocol` 里的线上类型。
- 说明里写清楚：目标平台与架构、第 8 节的命令各自的结果、手动验证了哪些场景、哪些没有验证。
- 提交信息用英文：一行标题，正文用完整的句子说明改了什么、为什么。
