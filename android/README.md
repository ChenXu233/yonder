# Farwing Android

Rust + eframe/glow 的 Android 主控：设备注册、账号登录、设备列表、设备页、全屏观看页与观看设置页。
观看 Windows 被控端的 H.264 画面，并可取键鼠控制权，用触摸和按键条操作远端桌面。
不支持音频播放或作为被控端。

页面与 Windows 端一一对应，返回手势逐级退回：

- 登录（登录信息保存在本地，Token 存 Android Keystore，重开无需再输密码）
- 设备列表 → 设备页（「观看」与「观看设置」）
- 观看页：画面独占屏幕并按原始比例留边，控件放在留出来的黑边里，点一下调出、再点一下收走
- 观看设置页：画质档位、帧率、弱网策略、游标、自定义码率

观看页的控件是一套 HUD，不是常驻工具栏：点画面调出，4 秒没有操作自己淡出，只剩画面。
再点一下画面则立刻收走，不用等倒计时；手指还按在屏幕上时倒计时一直往后推，伸手去够
档位不会让它中途消失。

控件放在哪儿是算出来的，不写死（`ui/viewer.rs` 的 `dock`）：画面按原始比例留边，必然有两个
方向的黑边，控件就住在那儿，绝不压在远端桌面上。

- 手机横过来：左右两条黑边变成两条竖栏。左栏是返回、设备名、流状态、重连与观看设置，
  右栏是五个画质档位竖着排。
- 手机竖着：上下两条黑边变成两条横条，退回原来那套布局（读数一行、档位一行）。
- 黑边窄到放不下（画面比例和屏幕几乎一样）：退回浮在画面上方的两张卡片，并留出边距。

旋转由 App 自己接管（`android:configChanges` 含 `screenLayout` 与 `smallestScreenSize`），
转屏不会重建 Activity，正在看的会话不会因为转一下手机就断。

传输不再硬编码：默认 `auto`（由被控端按带宽决定档位），每台设备可单独保存覆盖值，
观看中修改会立刻以 `StreamRequest` 发给被控端，被控端回 `StreamState` 报告实际档位。

## 键鼠控制

观看页的「控制」按钮向被控端申请控制权（SESSION `ControlTurn`，与 Windows 主控、网页端同一套
逻辑，见 [docs/protocol/v2-design.md §4.2](../docs/protocol/v2-design.md)）。被控端同一时刻只把
一位参与者的键鼠注入桌面：别人持有时按钮变灰并写明是谁在控制，设备没有共享控制权时写明没有
权限；申请被拒的原因（`not_allowed`、`held`、`shared`、`declined`、`unavailable`）会翻成中文
显示在读数行。

拿到控制权后，画面上的手指就是被控端的指针，两种操作方式：

| 手势 | 直接触控 | 触控板 |
| --- | --- | --- |
| 一指轻点 | 左键单击 | 左键单击 |
| 一指拖动 | 按住左键拖动 | 移动光标（不按键） |
| 长按不动 | 右键单击 | 按住左键，可接着拖动 |
| 双指滑动 | 滚轮 | 滚轮 |
| 双指轻点 | 右键单击 | 右键单击 |

- **直接触控**：指针落在手指按下处，适合按桌面原样布局点图标。
- **触控板**：指针留在原处、按手指位移移动，并画一个环标出它现在在哪；手指不挡住要点的东西，
  适合点小目标。方式记在本地，下次观看沿用。

直接触控下发 `MouseAbsolute`（归一化到画面，也就是被控端那块屏）＋ `MouseButton`，触控板下发
同一组消息但只有移动；滚动是 `MouseWheel`，单位 1/120 格，不足一格的小数被保留，滚动手感不会
因为取整而一跳一跳。按下即发的绝对位置让被控端在按键前就知道指针在哪。

按住控制权时，画面底下多出一条按键条：`Ctrl`、`Alt`、`Shift`、`Win` 是**粘滞**的——点一下
`Alt`、再点 `Tab`，被控端收到 Alt+Tab，修饰键用过即自清；其余是 Esc、Tab、方向键、回车、退格、
Del、PrtSc、右键。竖屏时按键条是画面下缘横幅里的一行，横屏时它贴着画面底边躺在两条竖栏之间。
手指落在 HUD 上不会漏到远端桌面：控件的位置在绘制之前就算好了，HUD 占的地方不转发。

松手、切模式、退出观看、会话断开都会先松开按住的键与按钮；按住期间每 50 ms 发一次心跳，被控端
的按住超时（`max(150 ms, 3×RTT)`）不会把键松掉。

**没有做的**：文字输入。App 跑在 winit 的 Android 后端上，它丢弃输入法的上屏文字
（`android-activity` 的 `TextEvent` 到不了 `egui`），软键盘弹出来也打不进任何东西；与其摆一个
吞字的输入框，不如先不摆。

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
无法执行的取值（超范围码率、未知档位）会被拒绝并说明原因，新增字段在旧版本上被忽略。

## 协议用法

- 通道：`INPUT` 走 `farwing.control.v2`；`ControlTurn` 请求、`PERMISSIONS` 与 `PARTICIPANTS`
  都在 `farwing.session.v2` 上收发。
- HELLO 不声明任何特性：`input.*` 不由特性门控，控制权由被控端按 `control` 授权放行。
- 取权之后才开始发 `INPUT`（被控端会丢弃非持有者的输入，但手机没必要对空气说话）。

## 传输与解码

Android 与桌面端使用同一份 [RTP 配置与 RTX 还原](../crates/rtc-wire/src/lib.rs)、
[H.264 RTP 包解析](../crates/rtc-wire/src/h264.rs)和 [WebRTC 实现](../vendor/webrtc/Cargo.toml)。
Android 只协商 H.264 和配套 RTX，不协商 RS-FEC、LTR/RFI 或音频。

[Android 接收器](native/src/video_receive.rs)按 RTP 包序和时间戳组帧；超过重传等待时丢弃
可能不完整的帧，等到完整 IDR 再恢复。解码队列有上限，跟不上时不会持续累积延迟。
会话按屏幕尺寸申请自动画质，使用 Android MediaCodec；接收到的画面负载按帧告知被控端。
