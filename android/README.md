# Farwing Android

Rust + eframe/glow 的 Android 主控：设备注册、账号登录、设备列表、设备页、全屏观看页与观看设置页。
观看 Windows 被控端的 H.264 画面；控制是另一种连接方式，可使用触摸、实体键鼠、快捷键和手机输入法。
不支持音频播放或作为被控端。

页面与 Windows 端一一对应，返回手势逐级退回：

- 登录（登录信息保存在本地，Token 存 Android Keystore，重开无需再输密码）
- 设备列表 → 设备页（「观看」「控制」与「观看设置」）
- 观看页：画面按原比例留边，操作栏贴边显示，左上角是连接读数
- 观看设置页：画质档位、帧率、弱网策略、游标、自定义码率

横屏时工具栏贴右侧，竖屏优先利用下方黑边。点「操作」可切画质、显隐光标、进入观看设置、
重连或断开。点面板外只关闭面板。没有打开面板且未操作时，工具栏 4 秒后收成贴边小箭头。

- 观看时点画面或小箭头切换工具栏；控制时点画面操作远端，用小箭头、黑边或返回手势找回工具栏。
- 「收起」立即收起工具；触控板指针继续显示。HUD 只拦截实际显示的区域，避免误触远端。
- 屏幕旋转和外接键盘变化由 Activity 接管；观看中横竖屏互换会按新尺寸发起重连。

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
- **输入法**：先点远端输入位置，点「输入法」调出系统键盘。组词在本地完成，点「发送」才提交。
  退格、回车按钮直接作用于远端；关闭时不发送草稿。一次最多输入 4096 个 UTF-16 码元。
  不超过 32 个可打印 ASCII 字符按美式键位发送；若符号不对，检查远端布局和输入法。
  中文、表情或长文本通过远端剪贴板和 Ctrl+V 粘贴，**会替换远端剪贴板**，需被控端允许
  `clipboard` 并开启剪贴板同步，目标程序也要支持 Ctrl+V。不会读取手机剪贴板，不建议用它发送密码。

仅观看时不发送键鼠输入。切换操作方式、进入设置、失焦、断开连接或退出时释放按住的键和鼠标按钮；
按住期间没有其他输入时会发心跳。

## 工具链

- Android SDK：`D:\programming\androidSDK`（Platform 35 和带 D8 的 Build Tools；构建脚本将原生编辑框编进 APK，无需 Gradle）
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

## 链接（deep link）

一套设置也是一条链接，可存成快捷方式或发给别人：

```
farwing://watch/<device-id>?quality=high&fps=30&weak=frame&cursor=1&bitrate=20
```

- `quality`：`auto` / `low` / `standard` / `high` / `ultra` / `custom`（也接受「自动」「流畅」「高清」「超清」「原画」「自定义」）
- `fps`：`0`（或不写）表示跟随屏幕刷新率，最高 240。存储值是 0，发给被控端时换成
  协议上限（被控端按所编码显示器的刷新率收窄）
- `weak`：`frame`（优先降帧率）或 `bitrate`（优先降码率）
- `cursor`：`1` / `0`
- `bitrate`：1–500（Mbps），给出即表示 `custom` 档；单独写 `quality=custom` 而不给
  码率时按被控端接受的最小值 1 Mbps 存

只写设备 ID 时链接只打开设备页；不写设置时不改动任何设置；不写设备时只改默认值。
链接里的观看页只建立观看连接，不申请控制权；要控制请在设备页点「控制」。
无法执行的取值（超范围码率、未知档位）会被拒绝并说明原因，新增字段在旧版本上被忽略。

## 协议用法

- 通道：`INPUT` 走 `farwing.control.v2`；`ControlTurn` 请求、`PERMISSIONS` 与 `PARTICIPANTS`
  都在 `farwing.session.v2` 上收发。
- HELLO 声明 `clipboard: 1`，仅按需提供用户提交的文本，不声明文件能力。使用[标准剪贴板消息](../docs/protocol/peer-messages.md)。
- 取权之后才开始发 `INPUT`（被控端会丢弃非持有者的输入，但手机没必要对空气说话）。

## 传输与解码

Android 与桌面端使用同一份 [RTP 配置与 RTX 还原](../crates/rtc-wire/src/lib.rs)、
[H.264 RTP 包解析](../crates/rtc-wire/src/h264.rs)和 [WebRTC 实现](../vendor/webrtc/Cargo.toml)。
Android 只协商 H.264 和配套 RTX，不协商 RS-FEC、LTR/RFI 或音频。

[Android 接收器](native/src/video_receive.rs)按 RTP 包序和时间戳组帧，保留 H.264 参考帧顺序。
缺包超过重传等待时丢弃不完整的帧，等到完整 IDR 再恢复。MediaCodec 已解码的画面只保留最新一帧，
直接转换到纹理缓冲并唤醒界面；接收、解码、显示和丢帧统计每秒上报。

左上角的 `P2P` / `TURN` 来自实际选中的 ICE 路径。`RTT` 是该路径的网络往返时间；「显示」为每秒提交的画面数，
静止桌面可低于协商帧率。「本机」是组帧完成到提交纹理的耗时中位数，不含网络、远端采集编码及最终屏幕呈现，
不能当作整条链路的输入延迟。读数缺失显示 `—`。

`adb logcat -s Farwing:I` 中，`MediaCodec H.264 decoder` 给出解码器名称；`video local p50` 给出
中位帧的排队（`queue`）、解码器提交至输出（`codec`）、转色（`color`）和等待界面提交（`ui`）耗时。
如果 RTT 低但本机耗时高，先用相同场景对比流畅档、30 FPS 和真机，按分段读数定位。
