# 多平台解耦收尾审计

接入指南见[新平台接入说明](new-platform.md)。本轮代码范围为 `21fb0f54..13913852`。用 `git log --reverse --oneline 21fb0f54..13913852` 可以按依赖顺序查看十笔提交。判断一个功能能否复用时，先从共享库的入口跟到 Windows 调用方，再用回环、内存设备或实机测试核对行为。文件数量和行数只用于定位仍然集中的实现。

## 职责和验证位置

| 范围 | 新平台可以直接复用 | 仍由应用提供 | 核查入口 |
| --- | --- | --- | --- |
| 媒体与多屏 | 枚举调度、稳定屏幕标识、编码能力缓存、编解码协商、逐轨回退、多人共享与布局恢复决策 | 取帧、纹理交付、硬件编码器、显示驱动和恢复记录存储 | [内存屏幕与双观察者](../../crates/client-core/src/media/publish/pipeline/tests.rs) · [显示布局测试](../../crates/client-core/src/features/host/displays/tests.rs) |
| 输入、协助与系统操作 | 输入队列、按键和触点状态、控制权、准入与撤权、电源和唤醒任务 | 按键与触点注入、桌面状态、确认窗口、电源执行、网卡及驱动 | [输入线程](../../crates/client-core/src/features/host/input.rs) · [协助确认](../../crates/client-core/src/features/host/assist/service/tests.rs) · [系统操作](../../crates/client-core/src/features/host/operations.rs) |
| 账号与常驻 | 初始化合并、设备资料发布、身份切换、在线任务、快照同步和暂停 | 凭据、硬件采样、单实例、服务进程管理和授权的本机通信 | [注册队列](../../crates/client-core/src/account/registration/runtime.rs) · [发布](../../crates/client-core/src/account/client/publication.rs) · [被控身份](../../crates/client-core/src/session/host/identity.rs) · [常驻生命周期](../../crates/client-core/src/session/host/resident/tests.rs) |
| 直连与实时连接 | 双栈监听、请求路由、设备信任状态、ICE 候选和重启、带宽记忆 | 本机地址、设备资料、接口 MTU、节拍定时器和配置目录 | [直连回环](../../crates/client-core/src/transport/direct/host/tests.rs) · [双端 RTC 回环](../../crates/client-core/src/session/host/peer/rtc/tests.rs) |
| 功能通道 | HELLO、绑定代次、文件与端口传输、剪贴板、拖放、批注和诊断传输 | 本机文件操作、剪贴板、拖动对象、绘制窗口、诊断采样与脱敏 | [控制入口](../../crates/client-core/src/session/host/peer/ingress.rs) · [通道绑定](../../crates/client-core/src/session/host/peer/channels.rs) · [文件执行](../../crates/client-core/src/features/file_transfer/host.rs) |
| 音频与转发 | 采集和播放策略、麦克风混音及路由、多人转发、上行分层、反馈处理 | 系统回环、默认音频设备、麦克风和本机授权指示 | [音频后端](../../crates/client-core/src/features/host/audio.rs) · [混音测试](../../src/features/host/microphone/tests.rs) · [转发房间](../../crates/client-core/src/features/host/forwarding.rs) |
| 应用业务 | 聊天请求、账号预检、设备合并、状态优先级、通知票据、观看端多屏停采与恢复 | 页面、系统通知、窗口、解码资源和呈现 | [聊天操作](../../crates/client-core/src/features/chat/service/actions.rs) · [观看多屏](../../crates/client-core/src/session/controller/screens.rs) · [通知](../../crates/client-core/src/features/host/notifications.rs) |
| 被控会话组装 | 参与者记录、连接状态投影、保存代次、媒体准备、失败回滚、任务启动和关闭 | 选择具体后端、准备本机资源、保管授权进程生命周期 | [授权运行时](../../crates/client-core/src/features/host/access/runtime.rs) · [准备](../../crates/client-core/src/session/host/preparation.rs) · [共享连接](../../crates/client-core/src/session/host/peer/runtime.rs) · [Windows 适配](../../src/features/host/peer/mod.rs) |

## 如何复核

1. 按[构建说明](new-platform.md#8-验证)独立运行各库测试。另测 `client-core` 的无角色、`controller`、`publish`、`host`、`controller,publish`，确认独立主控无需被控。检查共享核心和网络库的改动是否引入应用、界面、Win32 类型或系统调用。
2. 在 Windows 分别构建主控、被控、主控加发布、主控加被控、桌面、主控加插件和默认产品。对临时配置执行本机文件上传、下载、内容校验和两个方向的 TCP、UDP 测试。数据接收端和回包目标只放在本机。
3. 让两名观看者请求同一合成源。先由甲观看，再加入乙，满员时拒绝丙。关闭甲，确认乙的会话编号不变。重新加入甲，确认只启动一条共享管线。交替关闭两人，核对每名参与者只释放一次布局引用，最后一个才发起恢复。再次打开窗口应建立新管线。
4. 在支持的显卡上手动启用仓库默认忽略的测试。对无损 HEVC 逐像素比对，切换 QSV 编码帧率和模式，给回放测试提供合成的 10 位 HEVC 样本，逐帧比对参考解码的亮度数据。
5. 分别交叉链接 Linux x86_64 和 ARM64 的共享核心及独立主控测试，检查生成的 ELF 架构。原生执行和真实平台接线单独记录。

## 本轮验证记录

统计 `21fb0f54` 与 `13913852` 两个版本中的 Rust 源文件，含新增和迁移的测试。Windows 根包的 `src` 从 149,951 行降至 127,094 行，其中 `src/features/host` 从 20,937 行降至 5,599 行，`src/transport` 从 1,863 行降至 615 行。这些变化反映代码归属，不能直接换算成移植进度。根包已移除 `reqwest`、`rustls`、`tokio-rustls` 和 `farwing-rtc-wire` 四项直接依赖。共享核心的光标发送沿用仓库已有的 `base64` 版本。提交时按批次执行了 Windows 的 `cargo check --lib --bins --tests`，最终代码与验收时的 289 个变动路径逐一比对，内容一致。

| 验证范围 | 本机结果 |
| --- | --- |
| 角色检查 | 核心 5 种、声音 4 种、Windows 7 种构建均通过。部分非默认组合仍有未使用代码告警 |
| 测试 | 共享核心 416 项、独立主控回环 2 项、网络 100 项、音频 10 项、界面 9 项、RTC 来源 1 项、Windows 库及命令行 71 项通过。另单独运行 3 项硬件相关测试，合计 612 项。仅被控特性的 296 项与全特性套件重叠，单独验证通过 |
| 连接与控制 | 本机直连配对、已信任设备重连、双向路由、真实 WebRTC 初连和重启、旧候选淘汰均通过 |
| 桌面验收 | 临时账号和两扇 Windows 观看窗口使用 1920×1080 合成源。四次首帧呈现成功，实际帧率依次为 29.9、30.0、30.0 和 30.1 fps。达到两人上限时第三人被拒绝。甲退出重连期间乙的会话编号保持不变，编码器共启动一次。全员离开后再连接，启动新的管线 |
| 布局释放 | 修复了正常关闭和析构都释放同一参与者布局引用的问题。甲退出、重连后乙退出、甲最后退出，三次恢复决策分别为 `false`、`false`、`true`。此次验证没有改写物理设备布局 |
| 数据会话 | 同机临时目录上传及下载各 5,243,017 字节，SHA-256 相符。TCP 每向 131,095 字节，UDP 每向 1,024 字节，随机数据回包相符，退出后参与者归零 |
| 设备相关测试 | NVIDIA 编码的 3 帧无损 HEVC 经 NVIDIA 与 Intel 解码后，每帧像素差异为 0。Intel QSV 调整帧率与平滑模式通过。30 帧 10 位 HEVC 回放亮度与 FFmpeg 参考输出一致 |
| Linux 交叉构建 | x86_64、ARM64 各生成核心全特性和独立主控回环测试程序，校验 ELF64 架构和复制前后的 SHA-256。尚未在原生 Linux 执行 |

桌面验收用窗口标识、焦点、快捷键和首帧日志确认行为。只向观看者传送合成视频。Windows 被控进程冷启动时，内置编码器探测可能在本机使用主屏样帧。剪贴板与输入授权逻辑使用内存设备验证，没有改写系统剪贴板或执行真实电源操作。

## 接入前仍需确定的事项

- `DirectRecord` 当前只能携带主控平台。非 Windows 被控上线前需单独评审协议与服务端记录兼容性。本次保持线上格式、服务器和插件 ABI 不变。
- 新端需实现所声明的本机设备和权限。窗口与驱动实现仍有平台差异。应用应按实际能力发布 HELLO，避免声明当前尚未实现的功能。
- 同机回环可以验证授权、传输和生命周期。外网 P2P 与中继的真实双机表现、物理屏幕热插拔和 DPI 恢复、锁屏及服务接管、真实电源和唤醒，以及原生 Linux 执行，需要另行实测。
