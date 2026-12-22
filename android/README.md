# Yonder · 彼方 Android 主控

Yonder 是基于 Farwing 的独立发行版，由 ChenXu233 维护，详见[发行说明](../FORK.md)。
应用名为 `Yonder`，包名为 `cool.cnb.yonder`。可与 Farwing 并存，应用私有数据和 Android Keystore
相互隔离。首次使用需单独登录并注册设备。

Rust + eframe/glow 的 Android 主控支持设备注册、账号登录、设备列表、设备页、全屏观看和观看设置。
可观看 Windows 被控端的画面（H.264，以及手机 MediaCodec 支持的 H.265 / AV1），控制连接支持触摸、实体键鼠、快捷键和手机输入法。
文字剪贴板双向同步已经接入；声音、文件传输、远端屏幕旋转、小窗、按键映射和剪贴板文件同步尚未实现，操作面板仅展示可用功能。
Android 当前只提供主控。

登录信息存储在 Android Keystore，重开可恢复登录。设备页提供「观看」「控制」与「观看设置」。
服务器连接正常且目标设备在线时，两个连接入口才可用，无法连接时会显示原因。服务器断线后，
列表保留上次同步状态，标记为「上次在线」或「上次离线」。观看设置支持离线修改。

观看页的画面等比居中，工具列贴边，操作面板按分区展开。控件位置由
[`native/src/ui/layout.rs`](native/src/ui/layout.rs) 统一计算，点击范围按实际绘制的控件逐个判断。

| 位置 | 竖屏（竖着拿的手机） | 横屏（横过来的大屏） |
| --- | --- | --- |
| 画面 | 居中，按原比例留黑边 | 同左 |
| 顶栏 | 上方黑边：返回、设备名、上限与「控制中 / 观看中」 | 无（横屏没有上方黑边，顶栏会盖住远端窗口标题） |
| 工具列 | 下方黑边：操作 / 键盘 / 快捷键 / 收起 | 右侧边缘：同上 |
| 面板 | 贴在工具列左侧 | 贴在工具列左侧 |

点「操作」打开面板。

- **控制与输入** 提供直接触控、触控板、直输与整段输入，选中的方式以高亮表示。
- **显示** 提供画质档位和观看设置。
- **会话** 提供重新连接和断开连接。

只观看的连接提供显示与会话两块。键盘和快捷键通过侧栏打开，快捷键包含修饰键和三行按键。

- 点面板外关闭面板，这次点击由面板消耗，远端不会收到点击。
- 点「收起」立即收起工具，没有打开面板且未操作时，工具栏 4 秒后收成贴边小箭头。
- 观看时点画面切换工具栏。控制时点画面操作远端，用小箭头或黑边找回工具栏。
- 系统返回先关闭键盘，再关闭面板、收起工具栏，最后返回设备页并断开会话。连接中可直接返回取消。
- 设置页编辑数值时，系统返回先结束编辑并保存，再次返回离开设置。
- 触控板指针显示在画面内。失去控制权时快捷键面板关闭。
- 屏幕旋转和外接键盘变化由 Activity 接管，观看中横竖屏互换会按新尺寸发起重连。

观看设置提供画质、帧率、弱网策略和链接。自定义码率与帧率展示真实数值，也可手动输入。
码率使用 Mbps，帧率设为 0 表示自动。数值在确认或失焦后生效。

画质默认为 `auto`（由被控端按带宽决定档位），每台设备可单独保存覆盖值，
观看中修改会立刻以 `StreamRequest` 发给被控端，被控端回 `StreamState` 报告实际档位。

## 键鼠控制

观看和控制是设备页上的两种不同操作。点「观看」只建立观看连接，不申请控制权；点「控制」会
建立连接，并在被控端报告本次能力后自动申请控制权（SESSION `ControlTurn`，与 Windows 主控、
网页端同一套逻辑，见 [docs/protocol/v2-design.md §4.2](../docs/protocol/v2-design.md)）。
被控端同一时刻只把一位参与者的键鼠注入桌面：别人持有时显示谁在控制，设备没有共享控制权时写明
没有权限；申请被拒的原因（`not_allowed`、`held`、`shared`、`declined`、`unavailable`）会翻成
中文显示在读数行。

两种方式在整个连接期间保持不变，不能中途切换：观看页不提供取权或交还控制的入口。要换一种
方式，先「断开连接」回到设备页重新选择；横竖屏切换或「重连」沿用本次的方式。

拿到控制权后，画面上的手指就是被控端的指针，两种操作方式：

| 手势 | 直接触控 | 触控板 |
| --- | --- | --- |
| 一指轻点 | 左键单击 | 左键单击 |
| 一指拖动 | 按住左键拖动 | 移动光标（不按键） |
| 长按不动 | 右键单击 | 按住左键，可接着拖动 |
| 双指滑动 | 滚轮 | 滚轮 |
| 双指轻点 | 右键单击 | 右键单击 |

- **直接触控**：指针落在手指按下处，适合按桌面原样布局点图标。
- **触控板**：指针留在原处、按手指位移移动，并画出普通鼠标箭头标出它现在在哪；手指不挡住要点的东西，
  适合点小目标。方式记在本地，下次观看沿用。

「操作」可切换直接触控和触控板，也可「断开连接」回到设备页。

- **外接鼠标**：即使手势为触控板，鼠标也按画面绝对定位，支持左、中、右键、侧键、拖动和双轴滚轮。
- **实体键盘**：按物理键发送，字符由远端布局和输入法决定。支持按住、重复和左右修饰键；Esc 发给远端，
  Android 返回、音量等系统键留在本地。系统或模拟器拦截的按键不会到达应用。
- **快捷键**：点亮 Ctrl、Alt、Shift 或 Win，再点普通键即可组合，例如 Alt → Tab；用后自动清除修饰键。

### 输入法：两种上传方式

先点远端输入位置，再点工具列上的「键盘」调出系统键盘。「控制与输入」区的两颗按钮决定键盘上传文字的方式。
选定的方式记在本地，下次沿用。

- **直输**（默认，参考的远程控制台就是这个做法）：系统键盘连到一个没有输入框的编辑连接上，输入法提交的
  内容直接打字到远端光标处，中间没有本机输入框，也就不用点「发送」。退格、回车走输入法自己的那条路；
  一次提交的是一串中文时合成一次粘贴，不会一个字粘贴一次。适合大多数场景。
- **整段输入**（原来的方式）：本机输入框里写好，点「发送」才整段送出去。适合密码这类不应该在远端屏幕上
  一个一个字符显出来的内容，也是唯一能把长文本当成一次粘贴发出去的方式。

两种方式共用的规则：一次最多 4096 个 UTF-16 码元；关闭键盘时不发送草稿；不超过 32 个可打印 ASCII 字符按
美式键位发送（若符号不对，检查远端布局和输入法）。中文、表情或长文本通过共享剪贴板交换送出（CF_UNICODETEXT
的 offer，约 150 ms 后发 Ctrl+V 粘贴，**会替换远端剪贴板**），需要被控端协商 `clipboard` 且本机持有控制权。
不建议用直输发送密码 —— 密码请用「整段输入」。

仅观看时不发送键鼠输入。切换操作方式、进入设置、失焦、断开连接或退出时释放按住的键和鼠标按钮；
按住期间没有其他输入时会发心跳。

## 剪贴板

文字通过共享剪贴板交换双向同步（CF_UNICODETEXT，UTF-16LE、CRLF）：拿到控制权且被控端协商了 `clipboard`
时自动进行。手机在前台时约每 0.4 秒读一次系统剪贴板，变化的内容会作为新的 offer 发给被控端；被控端复制
的文字会写进手机剪贴板。进入会话时已有的剪贴板内容不算变化，不会覆盖被控端。Android 10 起后台应用读不到
剪贴板，所以在别的应用里复制后要回到本应用才会被感知。图片、文件列表等其它格式不交换。

## 主机测试

在仓库根目录运行 `cargo test --locked --manifest-path android/native/Cargo.toml --features host-preview --lib`。
使用 Rust stable、系统 C/C++ 构建工具和 NASM（x86-64）；Linux 还需 `pkg-config`、Wayland 与 xkbcommon 开发包。
测试不需要 Android SDK、图形会话或账号；共享主控的回环覆盖（HELLO、单屏捕获和取权）在 client-core 的测试里。

## 工具链

- Android SDK：`D:\programming\androidSDK`（Platform 35 和带 D8 的 Build Tools；构建脚本将原生编辑框编进 APK，无需 Gradle）
- NDK：`D:\programming\androidSDK\ndk\27.0.12077973`
- JDK 21；构建 x86_64 目标还需要 NASM
- cargo-apk 0.10
- Rust targets：`aarch64-linux-android`、`armv7-linux-androideabi`、`x86_64-linux-android`

## 构建

```powershell
$env:ANDROID_HOME = 'D:\programming\androidSDK'
$env:ANDROID_NDK_HOME = 'D:\programming\androidSDK\ndk\27.0.12077973'
Set-Location android/native
cargo apk build --lib
```

默认构建包含 ARM64 和 x86_64 的 `target/debug/apk/Yonder.apk`。单独构建或运行模拟器版本时添加目标参数。

```powershell
cargo apk build --lib --target x86_64-linux-android
cargo apk run --lib --target x86_64-linux-android
```

应用名、包名和链接入口由 [cargo-apk 元数据](native/Cargo.toml) 定义。Rust crate 为 `farwing-android`，
NativeActivity 加载 `libfarwing_android.so`。[构建脚本](native/build.rs) 将 `cool.cnb.yonder.RemoteEditor`
编译为 DEX 并嵌入原生库，供系统输入法使用。启动图标沿用 [Yonder 矢量图形](../assets/brand/yonder-mark.svg)。

设备种子由 Android Keystore 加密保存；`identity.json` 只保留 `keyring: true` 和设备元数据。Keystore 不可用时才回退到应用私有文件，并在 logcat 里告警。

## 本地 server 联调

本地 server 默认使用自签证书。仅联调时启用 `local-test-tls`，并反代设备的 8443 到本机：

```powershell
adb reverse tcp:8443 tcp:8443
cargo apk build --lib --target x86_64-linux-android --features local-test-tls
```

服务器地址填 `https://127.0.0.1:8443`。`local-test-tls` 只为回环地址自动探测并临时信任联调服务器的证书指纹，不能证明服务端身份；发布 APK 不得启用。

## 链接（deep link）

观看设置页复制的 `yonder://` 链接可存成快捷方式或发给别人。Yonder 也能打开已有的 `farwing://` 链接。

```
yonder://watch/<device-id>?quality=custom&fps=30&weak=frame&cursor=1&bitrate=20
```

- `quality`：`auto` / `low` / `standard` / `high` / `ultra` / `custom`（也接受「自动」「流畅」「高清」「超清」「原画」「自定义」）；
  共享来的 `lossless`（「无损」）按 `ultra` 处理（Android 不声明 4:4:4 / 10-bit 解码能力）
- `fps`：`0`（或不写）表示跟随屏幕刷新率，最高 240。存储值是 0，发给被控端时换成
  协议上限（被控端按所编码显示器的刷新率收窄）
- `weak`：`frame`（优先降帧率）或 `bitrate`（优先降码率）
- `cursor`：`1` / `0`
- `bitrate`：1–500（Mbps），给出即表示 `custom` 档；单独写 `quality=custom` 而不给
  码率时按被控端接受的最小值 1 Mbps 存

`yonder://<device-id>` 打开设备页，`yonder://watch/<device-id>` 进入观看。未指定设置时保留原值，未指定设备时只改默认值。
链接里的观看页只建立观看连接，不申请控制权；要控制请在设备页点「控制」。
无法执行的取值（超范围码率、未知档位）会被拒绝并说明原因，新增字段在旧版本上被忽略。

## 协议用法

- 通道：`HELLO` 与 `INPUT` 走 `farwing.control.v2` 协商的 FCT；`ControlTurn` 请求、`PERMISSIONS` 与 `PARTICIPANTS`
  都在 `farwing.session.v2` 上收发。
- 这些都是共享主控（[client-core 的 controller](../crates/client-core/src/session/controller/mod.rs)）的实现：
  手机只提供解码器、触摸键鼠和系统剪贴板设备。HELLO 只声明 `clipboard`（文字，不声明文件能力）。
- 取权之后才开始发 `INPUT`（被控端会丢弃非持有者的输入，但手机没必要对空气说话）。

## 传输与解码

Android 使用 [client-core](../crates/client-core/src/lib.rs) 的共享主控：`ControllerConnection` 建立会话
（一条 `SignalSession`、`ConnectionPeer` 和 `SessionPeer`），由它协商 HELLO、请求屏幕捕获、下发画质
设置并投递输入；[平台接入](native/src/net/rtc.rs)只实现 `ConnectionPeer` 的静态钩子。解码器由
`MediaCodecList` 探测：H.264 始终声明，H.265 / AV1 在 MediaCodec 报告能解码当前画面尺寸时声明
（8-bit 4:2:0，硬件解码器优先；软件解码器也可以）。轨道布局与桌面主控相同（`SessionPeer` 的音频和视频
transceiver），`prepare_video` 选中一个视频轨，`start_video` 把它的访问单元送进手机的解码队列。

H.264 的参数集取自 SDP；H.265 的 VPS/SPS/PPS 与 AV1 的 sequence header 从首个关键帧里取
（共享的 `extract_parameter_sets`），经 `BUFFER_FLAG_CODEC_CONFIG` 交给 MediaCodec。没有指定编解码器时
（默认）由被控端在双方都能解码的格式里挑。

[Android 接收器](native/src/video_receive.rs)把完整视频帧交给有界解码队列，向共享接收器回报提交结果。
队列溢出或输入过大时等待关键帧恢复。MediaCodec 已解码的画面只保留最新一帧，
直接转换到纹理缓冲并唤醒界面；接收、解码、显示和丢帧统计每秒上报。

Android 本地保留 Keystore、安装身份和首次注册（共享注册器要求 `NativeIdentity` 存储），
以及 MediaCodec、触摸键鼠与输入法适配。应用不申请网络状态权限，重连由共享驱动按 ICE 和信令状态处理。

左上角的 `P2P` / `TURN` 来自实际选中的 ICE 路径。`RTT` 是该路径的网络往返时间；「显示」为每秒提交的画面数，
静止桌面可低于协商帧率。「本机」是组帧完成到提交纹理的耗时中位数，不含网络、远端采集编码及最终屏幕呈现，
不能当作整条链路的输入延迟。读数缺失显示 `—`。

`adb logcat -s Yonder:I` 中，`MediaCodec ... decoder` 给出解码器名称与 MIME；`video local p50` 给出
中位帧的排队（`queue`）、解码器提交至输出（`codec`）、转色（`color`）和等待界面提交（`ui`）耗时。
如果 RTT 低但本机耗时高，先用相同场景对比流畅档、30 FPS 和真机，按分段读数定位。
