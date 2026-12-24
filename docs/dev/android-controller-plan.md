# Android 主控的接入与验收

> **状态**：现行
> **日期**：2026-12-23
> **读者**：Android 开发与测试人员
> **上游材料**：[客户端接入边界](client-core-plan.md)、[Android 使用与构建](../../android/README.md)、[控制协议](../protocol/v2-design.md)
> **相关规则**：[改动归属](../distro/ownership.md)、[界面语言](../i18n.md)、[开发约束](../../AGENT.md)
> **交互改造状态**：`W-01`、`W-02`、`W-04`、`W-06` 已实现且最低验证层（宿主测试与 arm64 构建）通过，WBS 标 `已完成`；其余 10 个工作包（`W-03`、`W-05`、`W-07`～`W-14`）代码与宿主/arm64/Python 验证均已完成、因最低验证层含 ARM 真机/读屏等外部设备条件在 WBS 标 `阻塞`。全部实现按逻辑分类免 PR 分批提交并 fast-forward 合入本地 `main`（未推送远端、未执行真机验收不写真机通过）；进度、完整提交 SHA 与未执行真机场景唯一以 [Android 交互改造 WBS](android-wbs.md) 为准。各节“实现现状”描述当前 HEAD，历史问题背景交给 git。

## 目录

- [平台职责](#平台职责)
- [触控板与输入通道](#输入通道与释放规则)
- [软件触控板手势规范](#软件触控板手势规范)
- [直接触控规范](#直接触控规范)
- [本地文本输入规范](#本地文本输入规范)
- [远端键盘与发送队列规范](#远端键盘与发送队列规范)
- [登录与凭据规范](#登录与凭据规范)
- [系统返回与导航规范](#系统返回与导航规范)
- [窗口生命周期与深链规范](#窗口生命周期与深链规范)
- [文件剪贴板与权限反馈规范](#文件剪贴板与权限反馈规范)
- [视觉尺寸无障碍与国际化规范](#视觉尺寸无障碍与国际化规范)
- [验收边界](#验收边界)
- [设备回归](#设备回归)
- [实施归属与批次规则](#实施归属与批次规则)

## 平台职责

Android 只提供主控。协议与会话策略遵循[公共库边界](client-core-plan.md)。NativeActivity 负责窗口与生命周期宿主；Rust 负责会话状态机、视频呈现协调与输入决策。解码、多轨与画面呈现路径见 [Android 主控说明](../../android/README.md#传输与解码)。IME、Keystore、设备旋转和应用私有目录不进入共享网络库。

输入归属分两类：**远端键盘输入**（向被控发送键鼠或文本，由 `RemoteEditor` 路径负责）与**本地文本输入**（登录凭据、服务器地址、数值设置、文件重命名等，由本地输入框负责）。系统输入法和外接键盘是两条独立输入来源。只有取得并持有控制权后才向远端发送键鼠与文本；退出、失焦、打开阻断面板或失去控制权时要清除远端按下状态；仅观看时不因打开面板、旋转或重连而取得控制权。具体当前交互见[输入说明](../../android/README.md#键鼠控制)。

下面各节规定人体工程学目标规范。每节按“实现现状—规则—判据”组织：实现现状对齐当前 HEAD 并指向源码模块与 [Android 使用说明](../../android/README.md)，规则写成可判条件；实现某一批规则时必须在同一分类提交内把 [Android 使用说明](../../android/README.md) 更新为 HEAD 行为，并同步本节开头的交互改造状态。

## 输入通道与释放规则

### 实现现状

- 输入在 [android_input.rs](../../android/native/src/android_input.rs) 的 `MotionEvent` 分支按四路物理来源分流（[input_router.rs](../../android/native/src/input_router.rs) `SourceGate`）：外接物理鼠标（`Source::Mouse`/`ToolType::Mouse`）走独立指针分支；`Source::Touchpad` 外接触控板流只发指针位置与滚轮不进手机触控板状态机；`ToolType::Stylus` 手写笔独立分流并抑制掌触（降级鼠标位置，不虚报压感）；屏幕手指按模式进入 `trackpad.rs` 或 `direct_touch.rs` 独立状态机。
- 非鼠标触摸处理 `FLAG_CANCELED`（0x20）与 `ACTION_CANCEL`，`TouchRouter` 对主指取消补合成主键抬起与 `PointerGone` 清 `pointer.down`，`drive()` 跳过合成镜像；`ToolType::Palm` 掌心不进手势。
- 远端输入门禁统一由 `ControlChannel::input_blocked` 与 `input_router::key_disposition` 约束触控/画布鼠标/外接物理键盘/软键盘/按键芯片；`held_mouse_buttons` 账本配合唯一 `release_remote_inputs()`（收集本地未发抬起并令 `down:false` 穿透权限/控制权门禁）覆盖失焦、阻断浮层边沿、模式切换、失权、断连与隔离进入。TalkBack 触摸探索隔离时手指触点在 `MotionEvent` 最前被 `motion_should_forward` 拦截且物理鼠标永不隔离。当前行为见 [android/README.md](../../android/README.md#键鼠控制)。

### 设计规则

1. **四类物理来源严格分流，不混用手势状态机**：
   - 软件触控板（屏幕手指进入 Trackpad 模式）：只进软件触控板状态机，发相对移动对应的远端指针位置与离散鼠标键事件。
   - 软件直接触控（屏幕手指进入 Direct 模式）：只进直接触控状态机，发绝对落点与拖动/右键映射。
   - 外接物理鼠标与常规外接触控板（`Source::Mouse`、`ToolType::Mouse`，及未作为裸触点流上报的指针设备）：走独立指针分支，鼠标移动按远端指针位置下发，按键按 `button_state` 位差发 `down`/`up`，滚轮处理 `Scroll` 与 `AXIS_HSCROLL`/`AXIS_VSCROLL`；不经过任何手指轻点、长按或双击识别。
   - 若物理触控板以裸触点形式进入（含指针捕获后 `ToolType::Finger` 的非按压触点流）：单独按触控板流解释或在设置中明确交给系统指针，绝不送入手机屏幕软件触控板状态机。
2. **手写笔与鼠标区分**：`ToolType::Stylus` 不与普通手指混用多指手势（至少支持笔优先、掌触取消时不触发鼠标点击；压感/悬停若未接入远端 `PEN` 能力，须在文档和界面上明示降级为鼠标位置，不虚报支持笔压感）。
3. **取消事件统一语义**：收到 `ACTION_CANCEL`，或 `flags & 0x20`（`FLAG_CANCELED`）非零时，一律走取消路径，绝不进入 `up` 点击分支；软件触控板取消未发出的轻点，已按住的远端键走释放。
4. **修复 egui 指针残留**：保证任何触摸取消序列结束后 `ui.input(|i| i.pointer.any_down())` 为 false。Viewer 画布手势优先直接消费原始触点事件队列；若保留向 egui 转发触摸，必须对 `Cancelled` 补齐主指 `PointerButton(false)` 或在输入层隔离画布触摸与合成鼠标按键。
5. **单一释放账本与唯一释放函数**：维护 `held_mouse_buttons`（真实已向发送层发出且未配对释放的鼠标键掩码），所有退出路径只调用同一个 `release_remote_inputs()`：收集本地未发抬起、发送配对 `UP` 并调用 `ControlChannel` 的输入释放接口。释放事件（`down:false`）必须穿透权限变化与 `Holding` 门禁（或经 `pause_owner` 释放通道）。
6. **必须触发释放的场景**：手指/鼠标 `UP` 与取消、第二指抢占单指状态、切换输入模式、打开或关闭剪贴板卡片与操作面板等阻断浮层（激活沿清理）、点击缩放还原、标注进出、失焦、退后台/`suspended`、失去或暂停控制权、断开与重连。
7. **输入门禁一致性**：剪贴板浮层或阻断面板暂停远端输入时，屏幕触控与外接物理键盘、软键盘同时受同一门禁约束；释放动作除外。
8. **Button 与 Move 顺序**：被控端按键事件在当前远端光标位置生效，任何 `LEFT_DOWN`/`RIGHT_DOWN` 发出前必须先保证目标位置的 `Move` 已排在同批前方（不得把位置猜测放在按键后面）。

### 验收判据

- 用真实 egui-winit 触摸镜像序列测试：任意 `CANCEL` 或带 `0x20` 标志的 `POINTER_UP` 后，不产生任何 `Button(LEFT,true)` 点击，且 `pointer.any_down()` 为 false。
- 随机生成多指按下/移动/抬起/取消与浮层开关、缩放还原、模式切换、失权、失焦事件流，执行任一释放路径后，远端 `remote_held` 鼠标位掩码为 0、本地活动触点集合为空，后续单次轻点仍能完整送达一对 DOWN/UP。

## 软件触控板手势规范

### 实现现状

- [trackpad.rs](../../android/native/src/ui/trackpad.rs) 已实现独立显式状态机（`Idle`、`TapPending`、`MoveOnly`、`SecondTapHold`、`Dragging`、`LongPressConsumed` 与 `last_tap`），与 `direct_touch.rs` 分离；推进使用 `MotionEvent.eventTime()` 确定性硬件时间序列，阈值按截止时刻推进。触控 slop、双击与长按超时经 JNI 读系统 `ViewConfiguration`（含用户自定义长按延迟）并按需刷新。
- 单指轻点抬起即发（不等双击窗口，slop 内不向远端发移动，越 slop 首动补累计残差）、快速双击第二下按住拖（松开即停、无拖移锁定、不续接双击链）、长按仅本地淡出提示圈零鼠标键、双指轻点右键零延迟且与抬指顺序无关、双指平行滚动与捏合按手指数锁定、黑边起始触点不向远端发越界移动或点击。
- Trackpad 开启采集端光标合成（`ControlChannel::sync_trackpad_cursor_policy`），本地触点圈即时反馈；`trackpad_sensitivity`/`trackpad_accel`/`trackpad_natural_scroll` 持久化于 `Preferences` 并提供设置项；三指轻点切键盘、2.5× 用面板缩放按钮、可选屏幕鼠标键小组件（左键显式按住且触控块在 `drive()` 前排除）。当前手势表见 [android/README.md](../../android/README.md#键鼠控制)。

### 参考规则来源

- 微软触控板官方调校项：[触控板调校指南](https://learn.microsoft.com/zh-tw/windows-hardware/design/component-guidelines/touchpad-tuning-guidelines)（`TapsEnabled`、`TwoFingerTapEnabled`、`TapAndDrag`、右下角右键区与 `ScrollDirection` 默认方向）。
- Apple 官方：[在 Mac 上更改“触控板”设置](https://support.apple.com/zh-cn/guide/mac-help/mchlp1226/mac)（轻点来点按、辅助点按、自然滚动“窗口内容朝手指方向移动”、智能缩放“双指轻点两下”）与[三指拖移](https://support.apple.com/zh-cn/102341)（触控板拖移样式由用户选择启用）。
- 关键事实：Windows 与 Mac 的物理触控板**没有“手指搭在表面长按就触发点击或拖动”的手势**；触控板区分轻触与物理按压，长按是触屏手势。因此手机软件触控板默认对齐两端时，长按不做鼠标键动作。

### 设计规则

1. **显式状态枚举**：把单指布尔拼盘改为显式状态，与直接触控分开实现：`Idle`、`TapPending`、`MoveOnly`、`SecondTapHold`、`Dragging`、`LongPressConsumed`；跨抬起只保留受时间窗口约束的 `last_tap`（上次有效轻点的抬起时刻与位置）。
2. **默认手势映射表**：

| 手势 | 远端动作 | 可判条件 |
| --- | --- | --- |
| 单指轻点松开 | 在当前远端光标处左键单击一次 | 最后一指抬起；最大偏离未超系统 touch slop；未执行长按消费；非取消事件；**抬起立即发，不等待双击超时，不用 `tapTimeout` 或固定 450ms 判超时**；未移动光标时不额外发 `Move` |
| 单指直接滑动 | 只移动光标（不按鼠标键） | 最大偏离一旦超过 touch slop 立即转入 `MoveOnly` 且本次接触不再具备轻点资格（滑回原点也不点）；slop 内不向远端发移动防止手抖漂移，首次越界补发累计残差增量 |
| 快速双击第二下保持并移动 | 左键按住拖动（无拖移锁定） | 第二下按下距首击抬起在系统 `getDoubleTapTimeout()` 内（且不小于最小间隔）且位置差在双击容差内；按下左键但 slop 内抑制微移，越过 slop 连续发 `Move` 执行拖动；**第二下松开立即停止拖动，不做拖移锁定，不记为下一次双击链起点** |
| 快速双击两下均未移动 | 远端左键双击 | 两次完整点击对由远端操作系统合成双击；第二击位置收敛到第一击落点容差内，保证两击位置与时间间隔满足远端双击矩形 |
| 单指长按停留不动 | 不触发任何远端鼠标键 | 到达 `getLongPressTimeout()` 只进入长按已消费态（可显示本地提示圈淡出），取消本次轻点资格；抬起不再补单击、不发右键、不按左键（已进入双击拖的 `Dragging` 不受长按计时器影响） |
| 双指轻点 | 右键单击（零延迟） | 双指轻点窗口内最后一指抬起时立即发右键；跟踪峰值手指数与每指各自位移 slop，**与手指抬起先后无关**；任一手指超过 slop、已拖动或第一指此前已移动光标则取消双指轻点；移除双指右键的 280ms 延迟与 `PendingTap` |
| 双指平行同向滑 | 滚轮 | 采用方向向量点积判定同向滚动，单指静止另一指位移需超 2×touchSlop 才判捏合；判定后锁定到手指数量变化；拖拽中抑制惯性滑动干扰 |
| 双指捏合/张开 | 缩放本地画面 | 以远端光标或双指中点为锚缩放本地视口（与设置语义一致），不发送远端鼠标键，判定后锁定到手指抬起 |
| 手指在画面外黑边滑动 | 不发远端移动也不点击 | 黑边起始标记与长按消费标记分离；黑边触点仍可作为多指成员参与滚轮/缩放 |

3. **参数取自系统而非硬编码**：通过 JNI `ViewConfiguration.get(context)` 读取 `getScaledTouchSlop()`（返回 px，在本地原始像素位移平方距离上比较，不与远端桌面像素比较）、`getDoubleTapTimeout()` 与 `getLongPressTimeout()`（后者读取用户在系统中设置的长按延迟，默认随 Android 版本变化）；每次进入会话或配置变化后刷新。
4. **时间源确定性**：手势推进使用 `MotionEvent.eventTime()` 单调硬件时间（映射到 Rust `Instant` 基准），不使用帧级统一 `now`。处理每个事件前先 `advance_to(event_time)` 把早于该事件到期的定时器按截止时刻执行，最后推进到当前帧时间；同一事件序列无论被切成几帧或是否卡顿，产出的远端动作序列字节级一致。
5. **多指存在性统计**：屏幕原始触点总数统一计数（含落在 HUD 上的触点），只要同时存在不少于 2 个触点，未发出的单指轻点立即失去点击资格；第 2 指落下时取消未发出的单指轻点，正在进行的单指左键拖拽按明确策略立即释放（推荐）后进入多指态。
6. **光标与触控反馈**：Trackpad 模式开启采集端光标合成（`StreamSettings.cursor`），不在画面上再画一个独立漂移的本地白色鼠标箭头；手指触屏即时反馈用短暂淡出的本地触点圈（本地 DOWN 即画，不等远端 RTT）。
7. **配套可配置项**（在观看设置或连接前设置页可预设，不只藏在会话内面板）：
   - 触控灵敏度倍率与加速曲线档位（替代固定 1.6 硬编码，支持保存记忆）；
   - 2.5× 放大默认放在操作面板已有的「全图 / 2.5× / 4×」缩放按钮与底部缩放还原胶囊；双指缩放只保留捏合，取消与双指轻点右键冲突的“双指双击 2.5×”手势；
   - 三指轻点默认用于呼出/收起远端输入软键盘（与面板“键盘”按钮同一入口）；
   - 双指滚动方向提供“自然滚动方向（Mac 风格）”开关：默认 Windows 触控板方向（手指上滑内容下滚），开启后为 Mac 自然方向（内容朝手指方向移动），设置说明写明方向；
   - 可选可收起的屏幕鼠标键小组件（左/中/右键），左键提供显式“按住”态供特殊框选使用，作为双击拖之外的可选补偿，默认收起。
8. **文档同步**：手势实现的分类提交批次内同步更新 [android/README.md](../../android/README.md#键鼠控制) 的手势表与说明，并同步改写对应行为测试。

### 验收判据

- 固定硬件时间戳的事件序列在“逐事件帧推进”与“多事件同帧乱序绘制帧”两种喂法下，输出到 `ControlChannel` 的动作序列完全一致。
- 覆盖以下用例且全部确定性通过：448–455ms 边界按压不丢动作；滑走 >slop 后停住任意时长再抬起不发任何鼠标键；slop 内来回微动画圈不产生“挪了光标又点击”；双击第二下移动超 slop 恰好一次 `LEFT_DOWN` 和一次 `LEFT_UP`；双击不动松开形成两连击；第 1 指滑过后第 2 指轻碰不出右键；两指任意顺序抬起双指右键均触发；第 2 指落 HUD 上抬起不触发单指单击；黑边滑动远端动作列表无 `Move`。

## 直接触控规范

### 实现现状与规则

- **实现现状**：直接触控由独立的 [direct_touch.rs](../../android/native/src/ui/direct_touch.rs) 状态机实现（显式状态含 `PendingTap`/`LeftDrag`/`LocalPan`/`LongPressPending`/`Consumed`），与 Trackpad 状态机不共享内部标志；当前手势映射表见 [android/README.md](../../android/README.md#键鼠控制)。
- **规则**：直接触控状态机独立实现，状态至少显式区分 `PendingTap`、`LeftDrag`、`LocalPan`、`LongPressPending`、`Consumed`，模式内规则固定并在 README 用一张表说清：
  1. 点在画面内按下即定位；未超 touch slop 且未触发长按就抬起发左键单击；
  2. 放大超过 1× 时，默认单指移动优先平移本地视野还是直接拖动远端，必须二选一并写清（推荐默认：放大时单指滑动平移视野、双击按住拖远端，或显式提供“锁定平移”开关，不在 180ms 前后突然切换语义）；
  3. 右键只通过长按右键（长按触发后松开不再补左键，抬起若 tick 未跑则补且仅补一次右键）或双指轻点右键触发，同一接触绝不产生两个动作；
  4. 黑边起点只参与本地缩放/多指，绝不向远端发越界 clamp 的移动或点击。
- **判据**：长按 `tick` 与 `up` 任意先后顺序组合下，一次长按只产生一次右键，不产生左键；放大平移过程中远端左键从未按下。

## 本地文本输入规范

### 实现现状

- 本地文本与数值输入由挂在 Activity 主窗口下的可见原生 `FieldOverlay.java` `EditText` 承载：Rust 侧 [native_fields.rs](../../android/native/src/native_fields.rs) 纯注册字段描述与 [overlay_bridge.rs](../../android/native/src/overlay_bridge.rs) 驱动原生框对齐与文本镜像（`textToken` 防用户输入期被旧 Rust 串覆盖）；隐藏透明 `FieldIme` 输入框与自绘粘贴气泡已退役。文本与选区主权归原生 `EditText`，自带手柄、系统浮动剪切/复制/粘贴菜单与放大镜；链接复制用 `intent::set_clipboard_text` 写系统剪贴板，失败弹可选中全文浮层。
- 按字段类型配置键盘与属性：服务器框 URI 类禁纠错 + Next，用户名普通文本禁纠错 + Next，密码框密码变体 + `NO_PERSONALIZED_LEARNING` + Done 与眼睛切换 TransformationMethod（不改 `inputType`、保选区），数值框数字/小数键盘 + Done 与越界固定槽提示；组字未结束 Enter 只结束组字不提交登录，提交/Next/Done 前先 `pull_java_texts_now` 拉最新 Java 文本；收起键盘后原位置再点字段可重新弹键盘。
- 单一 IMM 通道（`o.ime=None` 屏蔽 egui/winit 自动 IME，只由 `FieldOverlay` 控制 IMM）；[InsetsBridge.java](../../android/native/java/InsetsBridge.java) 推送 24 槽物理 px 快照（`ime`/`systemBars`/`cutout`/`systemGestures`/density/`fontScale` 等），表单页 `content_safe_rect` 与 `scroll_delta_to_reveal` 避让、Viewer `avoid_ime=false`。本地与远端输入互斥；Autofill 由 `AutofillCoordinator` 在真实密码登录成功且代次匹配后 `commit`（失败/取消 `cancel`、登出/重置 `reset`）；密码 `show_password` 在登出/回登录/登录成功/退后台强制复位并清撤销快照，`allowBackup=false` 由清单后处理强制。当前行为见 [android/README.md](../../android/README.md)。

### 设计规则

1. **原生可见输入承载**：新增 Java 原生覆盖层（如 `FieldOverlay.java`），在 Activity 主窗口内放真实可见的原生 `EditText`（圆角背景样式与深色卡片协调），精确对齐 egui 绘制的字段位置与尺寸（密码显隐眼睛用原生 trailing `ImageButton` 或框内按钮）。**文本与选区的编辑主权归原生 `EditText`**，不复制第二份字符串互相拼增量；Rust 在 `afterTextChanged`（非组字破坏场景下）接收镜像用于按钮可用态预校验，提交登录/保存时直接读取 Java 当前文本。原生 `EditText` 自带光标手柄、选择手柄、浮动剪切复制粘贴工具栏和放大镜，废弃自绘粘贴气泡与 `alpha=0` 清空草稿模式。
2. **按字段类型配置（原生 `EditText` 属性）**：

| 字段类别 | `inputType` | `imeOptions` | Autofill | 校验与动作规则 |
| --- | --- | --- | --- | --- |
| 服务器地址 | `textUri`（不设 `AUTO_CORRECT`） | `actionNext` | 不设凭据 hint | `Next` 时本地预校验 `ServerConfig::new` 后 `requestFocus` 用户名；supporting text 显示规范化后的目标 origin；`http://` 明确提示必须用 `https://`；粘贴 URL 若子路径会被 `ServerConfig` 丢弃须提示 |
| 用户名 | `text`（支持邮箱登录可用 `textEmailAddress`） | `actionNext` | `autofillHints="username"`、`importantForAutofill=AUTO` | `Next` 校验非空、无控制字符、长度（复用 `Credentials::new` 规则：用户名 ≤128 字节、密码 ≤1024 字节）后跳密码；`Tab` 同样跳下一项 |
| 密码 | 默认 `textPassword` + `IME_FLAG_NO_PERSONALIZED_LEARNING`；提供“安全键盘兼容”开关应对国产 ROM 密码安全键盘劫持 | `actionDone` | `autofillHints="password"` | 眼睛只切换 `PasswordTransformationMethod`（不改 `inputType`、保存恢复光标 selection）；`Done` 提交登录（原生 `EditText` 组字期间 Enter 先由 IME 上屏，不在组字未提交时触发登录）；粘贴含换行明确报错提示，不静默改空格；禁 cut/copy 但保留 paste |
| 数值（码率/帧率等） | `number`（需要小数时加 decimal） | `actionDone` | 无 | 单位单独作后缀文本，hint 只放纯数字示例；非法输入保留草稿并提示合法范围，超范围明确提示或显式恢复原值，不静默吞掉 |
| 文件名/新建文件夹/重命名 | `text`（去自动路径分隔符纠错） | `actionDone` | 无 | `Done` 直接执行确定并收键盘；有未提交草稿时按返回先关闭表单（有改动可确认放弃） |

3. **键盘与 IMM 单一通道**：本地文本输入开启期间，屏蔽 winit/egui-winit 自动对 `decorView` 的 `set_ime_allowed` show/hide（不让 egui `PlatformOutput.ime` 重复触发平台 `decorView` 键盘），IMM 焦点、`showSoftInput`/`hide` 只由 Java `FieldOverlay` 负责。`softInputMode` 在窗口创建初期确定（自定义主题或 Java `attach` 早期设置），不在第一次输入后才异步改。Android 9+ 若有自定义代理 View 必须重写 `onCheckIsTextEditor() = true`；禁用 `SHOW_FORCED`。字段打开 Next/Done 由原生焦点直接完成，无焦点断链。
4. **Autofill 与密码管理器**：用 Activity context 创建输入 View；登录经服务端验证**成功后**调用 `AutofillManager.commit()` 触发保存提示（密码错误时不提前 commit；用户取消/清空时 `cancel()`）；服务器地址变更后自动填入的密码提交前让用户看清目标服务器；若额外接入 Credential Manager（非必需），只放真实支持的凭据类型、用户取消静默恢复且绝不自动重弹，必要时用 `android:isCredential` 防双弹窗；内网 IP 不强推 Passkey。
5. **密码隐私与显隐状态**：登出、回到登录页、登录成功提交、退后台时强制恢复掩码（`show_password = false`）；若 egui 文本框路径仍用于密码，提交或失焦清理对应 widget 的 `TextEditState` undoer。原生模式下登录成功清空 `EditText` 密码文本。评估密码明文显示期间的 `FLAG_SECURE` 取舍。
6. **系统剪贴板唯一真实通道**：凡写剪贴板必须走 Android `ClipboardManager` JNI（`intent.rs` 的既有接口），不使用 `egui::Context::copy_text` 作为跨应用复制；复制链接失败也不回退到进程内假剪贴板，改用系统分享 `ACTION_SEND` 或展示可选中全文。

### 验收判据

- 三个字段键盘分别显示 Next / Next / Done，键盘类型分别为 URI、普通文本（关纠错）、密码；按 Next 依次跳转不丢焦点，密码 Done 执行登录；`Tab` 顺序一致。
- 中文输入法拼音打到一半直接按物理 Enter 或 IME 键：不把拼音字母写进字段正文，不触发残缺密码登录；收起键盘后在原位置再点输入框立即弹出键盘。
- 开启系统密码管理器后能自动填入已存账号密码、登录成功后收到保存提示；登出或杀掉进程后重新进入登录页，密码掩码处于关闭（隐藏）状态。
- 服务器地址长按弹出系统原生剪切/复制/粘贴菜单并能复制到外部 App。

## 远端键盘与发送队列规范

### 实现现状

- `ControlChannel` 内实现统一有界串行键盘 FIFO：剪贴板文本严格按 offer → 等待窗口 → 一次 Ctrl+V → 沉降后出队，后续按键排在之后不插队；`pasting()` 期间持续排空 Java 消息入本地队列；`Coalesce::clear` 在用户取消/收起/切方式/失权/失焦/阻断时清空待发草稿不发送，释放类输入穿透门禁。
- [RemoteEditor.java](../../android/native/java/RemoteEditor.java) 改为主窗口 `android.R.id.content` 下的**非模态底部输入条**（非 `Dialog`），`barBounds()` 供触控排除防穿透；键盘打开时可直接点击远端画面移动远端焦点继续打字，外接物理键盘按键经 `input_router::key_disposition` 单一路由发远端不重复；工具条显示模式/剪贴板/队列状态独立说明行，按钮热区 ≥48dp；静止时事件驱动唤醒重绘（`nativeEditorWake`），无固定 25ms 空转。
- Direct 去掉默认 `VISIBLE_PASSWORD`、维护干净文本镜像按码点处理组字差量与 `deleteSurroundingText` 前后删除、支持 `NUMPAD_ENTER`、未处理键交 `super`、强制 4096 UTF-16 码元上限；Segment 空草稿禁用发送、序号去重防双回调、纯可打印 ASCII（含长密码）分段 HID 不占用剪贴板、密码模式掩码 + 眼睛与关闭复位，含控制字符给可见原因；按钮/提示文案由 `UiStrings` 双语渲染并可随 `prefs.language` 实时刷新（`setLanguageTag` → `refreshOpenDialogs` → `refresh_status_now`）。当前行为见 [android/README.md](../../android/README.md)。

### 设计规则

1. **远端发送单一串行队列**：远端文本、剪贴板粘贴、按键放入同一个有序队列，按序出队执行：
   - 对一条需要剪贴板发送的文本，必须完成 `提交 offer → 等待粘贴窗口到点（或远端确认拉取）→ 发出 Ctrl+V 并留出该次点击完成时间 → 本条标记完成`，才处理下一条命令；后续 `Backspace`/`Enter` 排在它之后，绝不插队先执行。
   - Java 消息队列持续排空到本地有界队列（设最大积压上限并在工具条显示“发送中 N 项”），`pasting()` 期间不得停读导致爆发乱序；`Closed` 不丢弃同批未处理且顺序在前已确认的项。
2. **草稿生命周期一致**：给 `Coalesce` 增加不发送的清空方法。用户主动取消或收起键盘（返回、系统收起、`Closed`）统一清空待发草稿**不发送**，与 README 一致；`stop_input`、切输入方式、失权、失焦、退后台统一调用清空。若产品希望保留“发出去”的入口，显式提供文字标明“发送并关闭”的按钮，绝不由“关闭”隐式发送。
3. **Segment 整段输入语义**：
   - 输入框内文字只有点“发送”（或键盘 `Done`/发送动作）才发往远端；
   - 本地“退格”只编辑本地 `EditText` 文本（可直接删掉这个按钮交给系统键盘退格，界面更简洁）；远端特殊键（如显式“远端回车/Esc”）如保留，放在单独标注的“远端按键”区，使用警示样式区分；
   - 空草稿时“发送”禁用（热区保留、视觉弱化），绝不发 Enter；发送动作做单次去重，不受 IME 双回调重复触发；含不可发送控制字符时用可见提示说明原因；关闭有草稿时保留草稿到下次同模式或明确提供“清空”，不再静默丢弃；
   - 提供明确的密码输入模式（本地 `EditText` 默认 `textPassword` 掩码 + 眼睛切换，`NO_PERSONALIZED_LEARNING`），纯可打印 ASCII 密码不受 32 字符剪贴板门槛限制（可分段按 HID 发送，长度受 4096 总上限约束），避免长口令被强制覆盖远端剪贴板；
   - 压缩底部按钮数量，每个按钮热区 ≥48×48dp 且间距 ≥8dp，剪贴板权限和“中文/长文本将覆盖远端剪贴板”状态放在不被截断的独立说明行。
4. **Direct 直输 InputConnection**：去掉默认 `VISIBLE_PASSWORD`（常规文本使用普通文本 inputType 与适当禁纠错配置，密码输入引导到显式密码模式或专用密码键盘模式）；在本地维护干净文本镜像（可让 `BaseInputConnection` 正常管理 `Editable`，再对真实新增提交/删除差量发远端，或完整实现 `getTextBeforeCursor`/`getSelectedText`/`setComposingText`/`commitText`/`finishComposingText` 的一致状态机），保证：
   - `setComposingText` 内容可追踪，组字上屏与取消不重复发字；
   - `deleteSurroundingText(before, after)` 处理 `before` 与 `after`（`after` 发 Forward Delete），按码点（或正确的 UTF-16 码元换算）计数；
   - `sendKeyEvent` 只消费实际处理并转发的按键，其余交 `super`；支持 `NUMPAD_ENTER`；
   - 直输同样强制 4096 UTF-16 码元上限。
5. **非模态键盘交互与焦点**：去掉模态 `Dialog` 对远端画面的遮挡，把远端输入法连接放进**主 Activity 窗口内底部非模态输入条/代理 `EditText`**（与本地 `FieldOverlay` 同一窗口管理思路）：软键盘打开时用户可以直接点击远端画面上的下一个输入框移动远端光标并继续打字，不必先关键盘。键盘打开时外接物理键盘按键有明确路由直接发远端（同时注意不与 IME 捕获重复发送）。工具条实时显示当前模式、是否走剪贴板、`can_paste` 权限状态与队列状态；发送失败保留可重试内容并给明显提示。键盘打开静止时取消固定 25ms 重绘（改为事件驱动刷新，降低发热耗电）。

### 验收判据

- 直输输入“你好”后 20ms 内按退格和回车：远端收到的顺序严格是 `粘贴出“你好”完成 → Backspace → Enter`，不出现先删原字后粘字。
- 直输输入一段中文后按返回收起键盘：远端没有多出这段文字；随后打开其他面板再回来打开键盘，旧文字不会突然粘出。
- 键盘保持打开状态下点击远端画面另一个输入框：该点击送达远端并移动远端输入焦点，键盘保持打开且后续输入进入新焦点；外接物理键盘字母可正常输入远端。
- 输入 64 位纯 ASCII 密码在整段密码模式发送：不以覆盖远端剪贴板方式发送（在无剪贴板权限环境也可完成），本地框默认掩码。


## 登录与凭据规范

### 实现现状

- 自签名证书信任：登录页「服务器证书与指纹」面板用共享 `probe_certificate` 探测规范化 origin 的完整 SHA-256、subject、issuer、UTC 有效期与根信任状态（握手验签照常、不发应用数据）；用户确认后才把 `规范化 origin -> sha256` 持久化进 `Preferences.certificate_pins`，`server_config` 传给 `ServerConfig::new`；登录前 pin 预检区分 `TlsUntrusted` 与 `PinChanged`，支持核对后更新或移除 pin，正式构建不启用 `local-test-tls`（详见 [android/README.md](../../android/README.md#自签名证书与指纹固定)）。
- 登录/恢复任务持有句柄、`CancellationToken` 与代次：≥48dp 取消按钮与 SignIn Back 取消在途请求并递增代次丢弃迟到结果，`try_recv` 显式处理 `Disconnected` 复位 `busy`/`restoring` 并提示；busy 行真 `Spinner` + 阶段文案占固定高度。
- Keystore 与 token 生命周期：device-key 缺失或读取失败自动重建写 Keystore、清旧 `device_id`/服务器绑定重新 `DEVICE_INIT` 并原子作废旧 token（后台 presence 并发不删共享新 token），Keystore 不可用回退私有文件并显式降级警告与「重置本机登录身份」；空/坏 token 立即清整个 `session` 并落盘（`SavedIdentity::load_for_account` 只读加载）；`allowBackup=false` 由打包后处理强制并 CI 断言。
- 离线、预填与登出：独立持久化 `last_server`/`last_username`，设备列表非敏感缓存与同步时间落盘，`Unreachable` 提供免密重试（带一次退避）与密码登录入口、离线缓存列表；登出有确认并尽力调 `ServerApi::logout()` 吊销服务端会话、保留服务器/用户名；`presence_loop` 401/403 停止重试回登录页，深链错误独立提示字段不污染 `login_error`。
- 字段预校验复用 `ServerConfig`/`Credentials` 规则，字段修改即清字段错，原生 `FieldOverlay` 用固定 supporting/error 槽替换显示而不推挤登录按钮；`save_preferences` 写盘失败推 `prefs-save` 持久警告并在成功保存后自动清除。
- 说明：服务端 `totp_required` 仅在 `AdminAuth`（`/api/v2/admin/*` 管理控制台）检查管理员 MFA，普通登录、用户中心与设备列表（`AccountAuth`/`AnyAuth`）不要求 TOTP。Android 登录链路因此不增加普通登录 TOTP 框。

### 设计规则

1. **自签名与私有 CA 证书信任（纯 Android 侧接入共享 API，不改协议）**：
   - 复用 `client-core` 公开的 `probe_certificate(address)` 与 `ServerConfig::new(address, pinned_sha256, ca_pem)`；探测后展示完整 SHA-256 指纹（分组便于核对）、subject、issuer、有效期与系统信任状态。
   - 用户在 Android UI 显式点“信任此服务器证书”后，才将 `规范化 origin（scheme://host:port） -> sha256` 存入私有 `Preferences`（非协议状态）；`server_config()` 按规范化 origin 查 pin 传给 `ServerConfig::new`，并核对 `tls()` 中 pin 与根证书参数的配合语义。
   - 绝不静默信任陌生证书（`local-test-tls` 保持只用于回环开发，正式包绝不启用）；已信任 pin 后续不匹配时显示“服务器证书已变更”安全告警并允许核对后更新，不笼统报“网络失败”。
2. **登录任务状态机与取消**：明确 `Idle → Authenticating → Connected / Failed`，点击即置 in-flight 锁；`start_login` 守卫同时检查 `busy` 与 `restoring`；保存任务句柄或取消令牌 + `generation`，提供 ≥48dp“取消”按钮且 Back 在登录/恢复中取消当前任务并中断后台请求（代次递增防过期结果覆盖新表单）；`try_recv` 显式匹配 `TryRecvError::Disconnected`，复位 `busy`/`restoring`/`refreshing` 并给可重试错误。busy 按钮保持固定高度（≥48dp），用真 `egui::Spinner` + 阶段文字（“正在连接服务器…”/“正在验证账号…”）；输入框可保持只读可查看而不必全部 `enabled=false`（`enabled=false` 同时禁用无障碍）。
3. **Keystore 自愈与备份隔离**：`SavedIdentity` 在 `keyring=true` 时先试读私钥，缺失或不可用时重新生成 DeviceKey 写入 Keystore（写失败才回退私有文件并在 UI 提示本机安全存储降级），清空旧 `device_id`/`server` 重新 `DEVICE_INIT`，作废绑定旧设备身份的 session token；提供“重置本机登录身份”兜底入口。关闭 `allowBackup` 或配置 `fullBackupContent`/`dataExtractionRules` 排除 `identity.json` 与 `preferences.json`（经打包清单后处理并 CI 断言）。清理坏 token 时清整个 `session` 并立即 `save_preferences()`，`SavedSession::token()` 对空串视为无效，`net::restore` 不把本地参数非法归 `Unreachable`。
4. **离线恢复、预填与退出**：
   - 独立持久化非敏感 `last_server`、`last_username`（退出登录不清这两个字段，密码绝不明文落盘），首次未提交的服务器/用户名草稿在暂停/销毁前保存；
   - `Restored::Unreachable` 提供免密“重试恢复登录”按钮和“使用密码登录”入口，网络恢复可带退避自动重试一次；持久化非敏感设备列表缓存与 `last_synced_at`，冷启动不可达时进入 `Devices` 离线模式（横幅显示上次同步时间与“重试连接”按钮，“观看设置”可用）；
   - 登出按钮加文字标签或明确提示、与刷新拉开 ≥8dp 间距，点击弹确认；登出前尽力携带旧 token 调 `ServerApi::logout()`（短超时，失败仍清本地并提示“本机已退出，服务端注销未确认”）；
   - `presence_loop` 与设备列表刷新识别 401/403（复用共享层 `retires_account()` 等判断）停止无限重试，切回登录页并提示“登录已失效，请重新登录”，区分服务端拒绝与临时网络错误。
5. **字段校验与错误展示**：
   - 按钮可用与失焦/Next 预校验复用 `ServerConfig::new`（纯解析）与 `Credentials::new` 规则；字段设置合理字符上限；在输入阶段不做实时报错，只在失焦、Next、提交失败或服务端拒绝后展示字段级错误，用户修改该字段即清除对应旧错误。
   - 错误文案按类型给中文可执行建议：地址/协议错误挂服务器字段；证书问题进指纹确认卡片；网络不可达/超时给重试；账号密码错误挂密码字段并保留已输密码聚焦密码框，绝不自动重试密码错误；设备注册失败解析共享 `ErrorBody`/`ApiFailure` 翻译原因。
   - 视觉与布局：按 M3 规范字段间距预留 supporting/error text 空间（字段净间距 ≥20dp），出错时**用错误文本与错误图标替换 supporting text**，不在按钮上方插入额外横幅把按钮推走；`login_error`、深链错误与列表错误分状态字段，登出时清干净；`save_preferences` 写盘失败在界面显示警告而非只打 log。

### 验收判据

- 正式 release 构建连自签名服务端：首次提示证书指纹核对与确认；确认后重登直接通过；服务端更换证书后提示指纹已变更，不静默通过；错误网络地址仍明确区分超时与证书不受信任。
- 模拟 Keystore `device-key` 被删除后，App 自动重建密钥并完成设备注册登录，不出现永久英文报错死锁。
- 模拟后台登录任务 panic（sender 断开）：界面在一个刷新周期内退出 busy 状态并允许重试；正常慢网登录可点取消或 Back 立即中止等待并恢复表单。
- 退出登录确认后服务端会话被注销（旧 token 再请求返回未授权），重启后服务器与用户名仍预填。

## 系统返回与导航规范

### 实现现状

- 统一返回决策为 [back.rs](../../android/native/src/back.rs) 纯函数 `compute_back`（覆盖 IME 收起标记、模态/弹层/深链确认、标注/局部手势、缩放还原、HUD 隐藏唤出、登录/数值草稿处理、Viewer 离开确认、根页退后台等 24 个优先级分支）与 `BackPreview` 预测性返回状态。
- [BackBridge.java](../../android/native/java/BackBridge.java) 在高版本 API 内部隔离类中以 `OnBackInvokedCallback` 注册返回（不拦截 `KEYCODE_BACK`），回调把请求/完成/取消事件入线程安全队列并唤醒 Rust UI；Android 12 及以下未处理返回在输入队列显式退到后台。
- 根页（登录/设备列表）无子层时执行 `moveTaskToBack`；Viewer 返回不直接断开会话（关局部覆盖层、唤出 HUD、还原缩放，最后才离开到设备详情），有活动文件传输时弹“继续后台 / 取消传输并退出”三按钮确认；设置子页 header 返回箭头与系统 Back 同走 `compute_back` 并按 `Id` 调 `force_commit_draft_id` 先提交数值草稿；非文本焦点不再吞返回，`poll_input` 与 `handle_back` 有同帧 IME 消费标记防穿透。当前行为见 [android/README.md](../../android/README.md)。

### 设计规则

1. **统一入口与纯函数决策**：把返回决策抽成纯函数 `compute_back(state) -> BackAction`（不依赖 egui 上下文副作用），由执行器统一执行副作用，便于单元测试完整覆盖优先级。
2. **返回优先级链（自上而下，一次返回只命中一层）**：
   - 软键盘显示中：交给系统/IME 收起键盘（并记录本次已消费标记，修掉 `poll_input` 先收键盘与 `handle_back` 同帧重复消费穿透）；
   - 模态对话框 / 剪贴板卡片 / 操作面板等覆盖层：关闭最上层覆盖层；
   - 局部临时模式：退出画笔标注（走已有暂停/恢复控制流程）、清除锁定修饰键或取消未确认的手势状态；
   - 缩放与工具栏找回：正在本地放大则还原缩放；**HUD 隐藏则唤出 HUD（`chrome.show()`），绝不因 HUD 隐藏而断开连接**；
   - 进行中连接或草稿：连接中按返回取消本次连接回设备详情；子设置页先保存数值草稿后回分类列表；文件页有新建/重命名表单时先关闭表单；
   - 离开远控会话：回设备详情并断开会话必须是明确决策；**存在活动文件上传/下载任务时必须弹出确认框**（提供“继续后台/取消传输并退出”选项，只有确认后才关会话）；建议另提供显式“返回设备页（保留/断开会话）”入口，不把误触返回与不可逆断开绑死；
   - 根页面（设备列表、登录页）无子层时：显式退到后台（`Activity.moveTaskToBack(true)`）或 `finish()`，交还系统预测性返回桌面行为。
3. **接入 `OnBackInvokedCallback` 而非拦截 `KEYCODE_BACK`**：官方迁移方向明确不再支持靠 `KEYCODE_BACK` 拦截返回。在 Java 侧对 API 33+ 的 `Activity.getOnBackInvokedDispatcher()` 以 `PRIORITY_DEFAULT` 注册应用回调（需要优先于普通页面的菜单覆盖层可用 `PRIORITY_OVERLAY`），回调把 Back 请求投递到线程安全队列并唤醒 UI；Android ≤12 对未处理 Back 让输入队列返回未处理或执行显式退后台。不用 `enableOnBackInvokedCallback=false` 作为长期方案。
4. **预测性返回安全规则**：手势预览/进度阶段只改本地视觉位移或透明度，绝不提前断开网络、释放控制或关闭会话；手势真正完成才执行 `BackAction`，取消时复位预览。核心回退逻辑不依赖 API 34 才有的进度回调（Android 13 必须能完整执行完成态回退）。
5. **消除干扰分支**：去掉非文本控件 `memory.focused()` 吞返回的逻辑（文本输入焦点已由 IME 分支覆盖）；统一工具列、顶栏和系统 Back 的层级行为；子页 header 返回箭头与系统 Back 走同一个 `compute_back`。不把 Back 标志在读出后因临时条件直接丢弃（未处理条件放在消费判断之前）。

### 验收判据

- Android ≤12 与 Android 13+ 上：登录页和设备列表页按返回/侧滑返回可正常退到后台；会话中开面板、放大、HUD 隐藏时侧滑返回分别只关面板、还原缩放、唤出工具栏，均不断开会话。
- 返回手势滑到一半取消：所有界面状态、缩放与连接保持不变。
- 有活动文件传输时点显式断开或走离开会话路径：弹出确认提示，未确认前传输不中断。

## 窗口生命周期与深链规范

### 实现现状

- 窗口外壳与 Insets：安装包主 Activity 为 `cool.cnb.yonder.YonderActivity`（继承 `NativeActivity`），`styles.xml` 的 `YonderTheme`（深色 `NoActionBar`）经 `Cargo.toml` `theme` 元数据与清单后处理写入，`allowBackup=false`、`hasCode=true`；`InsetsBridge` 在 decorView 安装 `OnApplyWindowInsetsListener` 与 API 30+ 动画回调推送 24 槽边距快照，`Layout` 安全区、HUD/胶囊位置与 `display_pixels` 均按 `content_safe_rect` 计算；`YonderActivity` 提供 `setWindowImmersive`/`setWindowKeepScreenOn`，Viewer 活跃沉浸与常亮由 `window_mode_plan` 边沿驱动（退出 Viewer 或非视频页收回）。
- 旋转与配置连续性：`orientation` 为 `fullUser`(13) 尊重系统旋转锁，Viewer 面板提供内存态临时横/竖锁（`session_orientation_lock`/`orientation_choice`，离开会话恢复 13 不写持久偏好）；13 项 `config_changes`（含 `uiMode`/`density`/`fontScale`/`locale`/`layoutDirection`/`colorMode`）配合 `ADJUST_NOTHING` 使尺寸/字号/深色变化不重建 Activity；尺寸变化只做本地 letterbox/`constrain` 与 `sync_display_size`（`start_connect` 不挂载在尺寸变化路径上）。
- 析构与任务属主：`Drop for ControllerApp` 取消并 abort `presence`/会话/认证任务、`release_remote_inputs`、关闭 `videos`（`hud_task` 用 `AbortTaskOnDrop` 跟随取消）、`file_manager.shutdown` 与视频/音频/传输 FGS 释放、原生覆盖层 `cleanup` 与无障碍桥 `detach`，清理窗口沉浸/常亮/方向锁与弱 Activity 引用；不写偏好盘也不 `block_on` 运行时。
- 控制权状态与恢复：会话内经 `RestoreEpochGate`/`RestoreGate` 在满足焦点、首帧、非菜单/标注/sheet/IME 过渡与连接 epoch 门禁时调用 `restore_input_control_once`；会话内「申请控制」与「交还控制」走 `ControlChannel`/`suspend_control_session`（不覆盖 `device_preferences` 持久配置）并先释放远端按住键；Viewer 四态常驻控制胶囊（控制中/仅观看可申请/取权中/不可用原因+重试）配 `RefusalLatch` 不随 HUD 4 秒隐藏消失，并注册进 `Layout.capsules` 防穿透。
- 深链与单实例：`launchMode=singleTask`，`YonderActivity.onNewIntent` 把非空深链入队，Rust 经 `intent::poll_deep_links` 消费、`decide_deep_link`/`route_deep_link` 决策；`devices_loaded_once` 与 `pending_link` 保证冷启动设备列表未就绪时延后补执行，`pending_link_switch`/`BackAction::CloseDeepLinkConfirm` 处理跨设备确认切换，深链解析错误写专属提示不污染 `login_error`；全局 Activity 引用改为弱 `GlobalRef` 加 `with_activity` 存活校验。
- 后台与隐私：`KEEP_SCREEN_ON` 只在 Viewer 有活动视频且无覆盖遮挡时开启；退后台远端声音默认暂停（`background_audio` 默认 false 可开保留）并释放音频焦点，回前台恢复；Viewer 常驻可点击麦克风上行与静音徽标并复用权限机入口，`AudioUiStatus` 区分静音/暂停/异常/播放/空闲；活动文件传输由 `TransferFgController` 驱动 `TransferService` `dataSync` 前台服务（前台才新起、节流刷新、5.5h 预算主动停并提示、失败不阻塞传输）与完成/失败通知。当前行为见 [android/README.md](../../android/README.md)。

### 设计规则

1. **Insets 直接桥接**：在 Java 根 `View` 安装 `OnApplyWindowInsetsListener` 与（API 30+）`WindowInsetsAnimationCallback`，读取 `systemBars()`、`displayCutout()`、`systemGestures()`、`mandatorySystemGestures()` 与 `ime()` 的边距和 IME 可见性，按 density 换算成逻辑点推给 Rust；页面 margin、卡片高度、HUD `bar/rail/handle/zoom_pill/readout` 位置和 `display_pixels` 全部按安全区计算，聚焦输入字段显式 `scroll_to_me`。不在根 View 随意 `consume` insets 阻断兄弟分发（Android 10 及以下兼容注意）。
2. **软键盘 adjust 策略二选一不叠加**：登录等本地表单页用 `adjustResize`（配合内部滚动）或 `adjustNothing` + 手动 `ime()` 避让选一套彻底实现，禁止系统 resize 与全量 inset 再叠加造成双倍抬高；全屏远控画布优先保持画布尺寸稳定（`adjustNothing`），只把本地特殊键条/输入条用 `ime()` inset 抬到键盘顶面，避免键盘动画不断 resize 画布改变触点坐标映射。自定义深色 `NoActionBar` 主题（`res/values/styles.xml`）明确 `windowBackground` 与状态栏外观。Viewer 活跃时用 `WindowInsetsController` 做沉浸隐藏系统栏，退出 Viewer 恢复。
3. **系统手势安全区**：工具列、把手、底部胶囊避开 `systemGestures()` 缩进；把手和触控目标 ≥48dp。仅对确有必要的远端右缘精准操作小矩形、按需临时使用 `setSystemGestureExclusionRects`（API 29+），不把整块左右边缘排除（保证用户可正常侧滑返回），底部 Home 手势不可排除必须避让。
4. **Manifest 与打包工具链约束**：`cargo-apk`/`ndk-build` 元数据不支持的字段（如 `launchMode`、`allowBackup`、备份规则、`<service>` 等）通过打包流程的确定性清单后处理写入，`Application` 主题用 `Cargo.toml` 支持的 `theme` 字段指定自定义 `@style/...`。CI 对正式 APK 执行 `aapt2 dump xmltree` 断言关键属性存在且值正确。所有新增用户可见文案提供简中+英文并遵循归属要求（打包脚本与品牌身份属发行内容按 `ownership.md` 处理）。
5. **旋转与配置生命周期**：默认 `orientation = "fullUser"` 尊重用户系统旋转锁；Viewer 内提供“跟随系统 / 临时锁定横屏 / 临时锁定竖屏”运行时开关（`requestedOrientation`，离开会话恢复）。显示尺寸变化优先经共享层在线更新采集/显示尺寸或本地重新 letterbox，**不销毁会话与 `FileManager`**；必须重连时保留画面偏好、缩放与未发输入草稿并防抖。`config_changes` 补齐 `uiMode|density|fontScale|locale|layoutDirection|colorMode`。
6. **资源与任务释放**：实现 `Drop for ControllerApp` 取消并中止 `presence_task`/`session_task`、释放远端输入与音频会话（或将 presence 与会话提升为进程级单例，Activity 重建不中断也不复制）；所有后台 `spawn` 句柄有明确属主和取消路径。
7. **控制权状态与恢复**：
   - 在 Viewer 满足 `restore_input_control()` 契约时调用它（有焦点、已出首帧、不在本地菜单/标注等过渡态，每次恢复的连接尝试一次，不循环重试），修复瞬断掉权；
   - 提供会话内“申请控制 / 交还控制”入口（权限允许且共享控制协议支持时无需拆连接重建），设备页主按钮突出“连接并控制”，次入口“仅观看”；
   - 控制状态 UI 至少区分四种并常驻可见（不随 HUD 4 秒隐藏而消失）：控制中、仅观看（用户主动选择，附“申请控制”按钮）、取权中、控制不可用/被拒（显示具体原因如他人持有/无权限/传输恢复中，并附允许的“重试申请”）；核查取权对共享 `device_preferences` 持久化的影响，会话级临时取还不意外覆盖桌面长期偏好。
8. **深链与单实例**：设 `launchMode="singleTask"` 并处理 `onNewIntent` 投递到运行中的实例；移除可被新实例覆盖的全局 Activity 裸指针，改用带存活校验的 `WeakGlobalRef` 或按调用上下文获取安全 Activity 引用。深链统一进事件队列：刷新后补全待执行目标，设备不存在/无权限给出明确横幅；指向新设备或控制请求时若已有会话或来自外部链接自动拉起，先提示确认再切换；解析失败只写列表/深链专属提示，不污染登录错误字段。
9. **后台与隐私可见性**：`KEEP_SCREEN_ON` 只在 `Viewer` 有活动视频画面时开启，离开即清除；退后台明确远端声音策略（默认暂停远端播放，可选保留后台声音开关）；Viewer HUD 显示常驻“麦克风正在上行”（点击可立即关）与“已静音”徽标，Audio 页状态文字区分静音与正在播放；若承诺后台持续文件传输，提供符合 Android 版本要求的 `dataSync`/`mediaPlayback` 前台服务与进度/结果通知，处理 `POST_NOTIFICATIONS` 权限（拒绝通知权限不阻塞传输本身）。

## 文件剪贴板与权限反馈规范

### 实现现状与规则

1. **文件页会话归属与删除确认**：文件页的选择、表单草稿与确认状态严格属于当前会话，不跨设备或跨代次复用（`FilesPageState` 绑定 `device_id` 与代次，在 `close_session`/切设备/新 `FileManager` 时重置）。
   - **规则**：`FilesPageState` 绑定所属 `device_id` 与会话代次，在 `close_session`、切换目标设备、创建新 `FileManager` 时重置；删除确认使用固定位置的模态确认框（显示目标数量和代表文件名、固定宽度“取消”和“确认删除”按钮、位置不随文案改变），确认记录完整路径快照并在选择集任一变化或超时（如 5 秒）后立即解除；文件页返回先关闭新建/重命名表单，草稿不跨设备残留。
2. **文件页布局、虚拟化与 SAF**：当前文件页已实现宽屏真双栏（宽度 ≥840 或宽度 ≥720 且横屏）、窄屏“远端/本机/任务”三 Tab 与跨 Tab 常驻已选数/目标路径、行虚拟化（`show_rows`）、上传主入口 SAF 系统选择器（全文件权限移入进阶可选）与 Viewer 活动传输角标（详见 [android/README.md](../../android/README.md#文件传输)）。
   - **规则**：宽屏/横屏做真左右双栏（各自路径栏+滚动区+底部固定任务栏），窄竖屏用“远端/本机/任务”Tab + 常驻已选数与目标路径；列表行虚拟化；整行点名称进目录/预览，勾选热区 ≥48dp；取消任务二次确认或给撤销提示；Viewer 显示活动传输角标与完成/失败通知；上传手机文件默认走系统文件选择器（SAF `ACTION_OPEN_DOCUMENT` / 照片选择器，只授权选中 Uri），全目录浏览与 `MANAGE_EXTERNAL_STORAGE` 作为进阶可选项；修正 README 对当前实际布局的描述。
3. **剪贴板卡片结构**：剪贴板浮层当前由 `ClipboardCardMode`（Expanded/Capsule）与卡片容器驱动（安全区约束、48dp 关闭与动作热区、Back Expanded 折 Capsule 而 Capsule 穿透且不打断远端输入，详见 [android/README.md](../../android/README.md#剪贴板)）。
   - **规则**：剪贴板卡片使用标准窗口或底部面板容器：右上角 48dp X、安全区内 `max_height`、内部 `ScrollArea`；offer、下载进度、错误、通知分独立条目；下载进行中默认折叠为不阻断远端触控的吸底进度胶囊（点击展开详情/取消），完成/失败发通知；明确区分“忽略本次文件 offer”和“最小化面板”；关闭同步清理对应状态；卡片最小化时下载结果可找回。
4. **权限流程与结果回写**：权限请求当前统一经 `PermissionMachine`/`perm_bridge.rs` 先查被控能力与必要性再请求系统权限，挂起意图在授权或系统设置返回时自动完成一次；异步结果写入全局 `NoticeQueue`（详见 [android/README.md](../../android/README.md)「统一通知、权限反馈与设备列表状态」节）。
   - **规则**：请求权限前先检查被控端能力与必要性；记录挂起的用户意图（如 `pending_mic_enable`），在权限结果回调或权限状态轮询确认授权后自动完成原操作；等待授权用中性/琥珀提示；永久拒绝分支给“前往系统设置”按钮并处理返回后状态恢复；权限和异步操作结果统一写入**当前页面确实渲染的通知状态**（或全局通知队列）。
5. **统一错误与通知机制**：通知当前统一由 `NoticeQueue` 与 `ui/notices_ui.rs` 渲染（分级 `NoticeLevel`、TTL/持久条件项、动作分发、原始技术细节折叠进可展开“详情”；旧的 `input_error`/`clipboard_note`/`settings_notice` 散落字段已移除，`stop_input` 不清通知）。
   - **规则**：建统一分级通知队列（info/warning/error + TTL + 动作按钮如“重试/去设置/查看详情”），权限、证书、控制权受阻等持续性原因做成常驻状态胶囊直至消除；原始技术错误链收进可展开“详情”，主文案用本地化分类短句（简中/英文）；设备列表空态区分加载中/离线无缓存/请求失败/真无设备，刷新成功同步更新设备数量与 `last_synced_at`，刷新加载指示不挤走刷新按钮位置，重试开始时清旧列表错误；纯图标按钮提供触屏可见的说明入口，被截断的详情值提供点击查看全文而非仅 hover tooltip。

## 视觉尺寸无障碍与国际化规范

### 实现现状

- 触控热区：`theme::CONTROL_HEIGHT` 与关键行/返回/缩放胶囊均为 ≥48dp、把手 48×64、画笔色块 48×48 且按钮间距 ≥8dp（快捷键 `KEY_COLUMNS=3` 文字限宽裁剪），有四种分辨率几何断言 `all_touch_targets_48_and_gap_8`。
- 对比度与色彩：`ThemePalette`（19 色 token，由 `contrast::DARK`/`LIGHT` 构造）与 `pal()` 全量替换硬编码颜色；主按钮用高对比 `primary_fill`（白字 ≥4.5:1）品牌 `accent` 仅装饰，禁用原因恒用 `MUTED`（≥4.5:1），选中对勾/边框与选中底门禁保证可辨，画笔色块带色名与高对比对勾（不依赖 hover tooltip）。
- 无障碍（不依赖 `accesskit`）：自研 `A11yOverlayView` + [a11y.rs](../../android/native/src/a11y.rs) + `a11y_core.rs` 虚拟节点树：稳定虚拟 id、屏幕物理 px bounds、密码脱敏、原生 `FieldOverlay` 可见 `EditText` 不重复暴露、label 不含“按钮”；`ACTION_CLICK` 经 `ClickLatch` → egui `FAKE_PRIMARY_CLICKED` 触发原控件同一 `.clicked()` handler 不注假 `PointerButton`；Custom 13 项与 Viewer「无障碍动作」面板（3 列 48dp 高/8dp 间距，无控制权禁用输入项并显示原因）共用 `run_a11y_custom_action`；`ACTION_CLICK` 与面板双击释放清理完备；TalkBack 触摸探索默认隔离远端触点（`prefs.allow_remote_touch_with_a11y` 默认 false）且进入沿单次释放全部远端输入、物理鼠标永不隔离（详见 [android/README.md](../../android/README.md)「无障碍」节）。
- 字体缩放与主题：`fontScale` 从 `InsetsBridge` 槽 21 读取并按 `metrics::scaled_font_size` 缩放 TextStyle 字号（基准 13/16/26pt，最小 ≥12pt，`zoom_factor` 恒 1.0），弹性行高与上下堆叠在 `fontScale > 1.25` 或窄屏启用；`prefs.theme` 提供跟随系统/深色/浅色三选一（默认跟随系统，入 `anything` 保存不重连），`sync_appearance` 按 `fontScale` 与 500ms 节流 `uiMode` 实时应用 `DARK`/`LIGHT` 调色板。
- 字体与国际化：编译内嵌 `android/native/fonts/` 的 `NotoSansSC-Regular.ttf`/`Bold.ttf` 子集（`src/fonts.rs` `include_bytes!`，不依赖系统 TTC index 0；`Proportional` 西文在前 `noto-sc` 末尾、`Monospace` Hack 首位后接 `noto-sc`、`Strong` 族用 Bold 子集，9 处 `.strong()` 配套 Bold family）；文案抽至纯 `std` `src/i18n/` 六模块与 `login_strings` 及 Java `UiStrings`，`prefs.language`（`system`/`zh-CN`/`en`）入 `anything` 保存链且只保存不重连，`sync_language` 按顺序同步本地、core 与 Java（同 `REMOTE_CLASS` loader 的 `UiStrings`）语言；19 个核心文件非测试非日志代码中文硬编码字符串字面量为 0，业务比较只认协议码或枚举（`online`/`offline`、`TaskState`、`PadMouseKind`）。
- 触控震动：`haptics.rs` 按 API 常量下限逐级回退、`flags=0`，同时受 App `gesture_haptics`、View 震动开关与系统 `HAPTIC_FEEDBACK_ENABLED` 三层门禁，连续移动/滚动零震动、开关切换给 `ToggleOn`/`ToggleOff`。

### 设计规则（阈值与验收值）

1. **触控目标**：所有触摸交互元素可点热区 ≥**48×48dp**（可视图标可 24dp，用容器和 padding 补足），相邻目标净间距通常 ≥**8dp**；精确鼠标/触控笔指针目标 ≥**44×44dp**。快捷键与画质选项改 3–4 列多行不挤 5 列，chip 文字按矩形裁剪；把手、胶囊、画笔工具条、气泡按钮、小窗按钮全部达标；设置类 `menu_row`/`switch_row` 现有达标尺寸保留。
2. **对比度与状态线索**：普通文字与背景对比 ≥**4.5:1**、大字/粗体 ≥3:1、图标与状态指示 ≥**3:1**；禁用行只弱化标题/图标，右侧“为什么不能用”的原因文字保持 ≥4.5:1（如用 `MUTED`）；`ACCENT` 主按钮加深填充或改深字使白字 ≥4.5:1，选中行文字与对勾用高对比浅色；状态不只靠颜色区分（同时用文字/图标/对勾），画笔给当前颜色名和选中标记，开关用标准开关样式；浮层文字放在不透明底衬上防止远端白底画面拉低对比。
3. **字体与主题**：通过 JNI 读取 `Configuration.fontScale` 应用到 egui 字号/缩放与行高（同时纳入配置变更处理或在线响应），消除 10–11px 微小正文，容器高度允许随大字号换行伸缩、热区仍 ≥48dp；提供浅色/跟随系统（本地页面至少支持）与深色选项；随包内嵌简体中文 SC 子集 Regular 与 Bold 字体（存放于 `android/native/fonts/` 并由 `src/fonts.rs` 编译期 `include_bytes!` 内嵌，附 OFL 许可）保证任何 ROM 简中字形正确且有真粗体，西文与中文回退顺序合理（西文优先用清晰西文字形），不依赖单一系统 TTC 路径和 index 0。
4. **国际化**：遵循 `AGENT.md` 与 [界面语言](../i18n.md) 约定，用户可见新文案同步提供简体中文与英文；业务判断用枚举/错误码/协议 reason，不解析翻译后的字符串（逐步把存量硬编码中文与 Java 原生按钮文案抽入资源表，支持跟随系统语言）。
5. **无障碍**：本地控件对用户辅助服务可见、可操作、有唯一且表达动作的 `contentDescription`（不含“按钮”二字，如“显示密码/隐藏密码”动态切换，“连接 客厅电脑”而非重复“连接”）。在 egui 壳下短期挂自定义 `AccessibilityNodeProvider` 或语义覆盖 View 暴露节点，中期评估原生 UI 壳或 `android-game-activity` + AccessKit；为拖放/多指/长按手势提供 `addAccessibilityAction` 或无障碍菜单替代动作（放大、缩小、复位、左/右键、双击、呼出键盘、Esc/Tab 等），与手势调用同一内部函数；TalkBack 触摸探索开启时隔离“浏览本地控件”与“远控直通触控”，避免盲人滑屏浏览时远端鼠标乱飞。自定义 View/控件把 `DPAD_CENTER` 与点击/`ImeAction` 一致处理（不单独映射成远端 Enter）。
6. **触觉反馈**：使用 `View.performHapticFeedback` + `HapticFeedbackConstants`（无需 `VIBRATE` 权限），同时检查系统 `HAPTIC_FEEDBACK_ENABLED` 与 App 内“震动反馈”开关；绝不使用忽略系统设置的标志；按 API 级别判断常量可用性（低版本跳过或退到已有低版本语义常量）；遵守“少即是多”，连续移动/滚动不震，单击极轻反馈，长按/拖拽阈值确认一次反馈，开关切换在 API 34+ 用 `TOGGLE_ON/OFF`，不用长波形嗡嗡震动模拟按键。

## 验收边界

构建、运行与测试命令只在 [Android README](../../android/README.md) 维护，本文只规定各层证据能证明什么、不能证明什么。

| 验证环境 | 需要的证据 | 不能据此判断 |
| --- | --- | --- |
| 宿主机 `host-preview`（按 README 主机测试说明） | 控制状态、输入转换、状态机时间序列、页面布局与决策纯函数测试；**不编译任何 `.java` 文件，也不执行 Android IMM/Insets/窗口分发** | Android 原生库能否链接、Java 语法与 DEX 编译、软键盘与真机触控表现 |
| Android arm64 交叉构建（按 README 构建说明） | Rust 动态库链接、全部 Java 类通过 `javac` 与 D8 打包、DEX 嵌入与 APK 生成；可用 `aapt2 dump xmltree` 断言正式包 Manifest 属性 | APK 安装到手机后的实际登录、输入、返回与画面恢复；`local-test-tls` 在正式包的可用性 |
| 调试 APK 产物 | 包身份、ABI、入口、权限与原生库符合[清单](../../android/native/Cargo.toml)及发行构建脚本要求 | 真机上的输入法兼容、Autofill、权限弹窗、TOTP/管理员接口行为与外设分流 |
| ARM 手机或平板真机（模拟器限制见下） | 下列场景在具体系统版本、导航模式、ROM 与输入法下的实测记录 | 未测设备与未测输入法的兼容性；仅观看测试不能证明控制释放 |

- **模拟器构建限制**：x86_64 AV1 解码内核的非 PIC 汇编限制见 [Android 构建说明](../../android/README.md#构建)，不能把“Windows 模拟器未跑”写成通过，也不能绕过 NDK 环境裸跑交叉 `cargo build`。真机回归优先使用 ARM 真机；无连接设备时结果只记到“宿主机测试 + arm64 构建通过”，真机项明确标未执行。
- **设备结果记录**：按 [Android 主控说明](../../android/README.md#主机测试) 与 `ownership.md` 要求，把真机测试执行的设备型号、Android 版本、导航方式、输入法、对端版本和结果记入对应提交说明或 CNB Issue/PR（免 PR 本地流程记入对应提交说明与 WBS 备注），未执行的测试不记为通过。

## 设备回归

以下每条为可判验收场景。实施对应批次时必须执行相关分组，未覆盖的组合就地注明所缺的设备或输入法依据。

### 基础会话与离线

1. 注册并登录，重启后恢复会话；服务器离线时冷启动进入保留上次同步状态的设备列表（标「上次在线/上次离线」与同步时间、显示不可连接原因），提供免密重试连接；恢复登录时可取消，不卡死在禁用表单。
2. 分别以仅观看和申请控制连接 Windows：验证权限拒绝、他人持有、控制被撤销与网络瞬断后控制自动恢复（或明确的一键恢复）；仅观看连接打开面板/旋转/重连后不会自动变成控制；会话内申请/交还控制在权限允许时不重建连接。
3. 检查 H.264 首帧、弱网后关键帧恢复；横竖屏翻转、切系统深色模式、调系统字体大小后不拆会话或文件传输不中断，画面比例与触控映射正确（扣除了系统栏/挖孔安全区）。

### 触控板、触控与外设

4. 软件触控板逐项测：快击左键（零双击等待）、滑走后停住 1–3 秒再抬起只移光标不点击、小幅手抖微移不点、快速双击后按住移动左键拖且抬手即停、快速双击不动触发远端双击、长按不动无任何远端鼠标键、双指轻点右键零延迟且左右手任意抬指顺序一致、双指捏合缩放本地画面不发滚轮、双指滑动滚轮与捏合互斥不误判、黑边单指滑不吸远端光标、调节“自然滚动”开关方向与说明一致。
5. 软件触控板各打断路径（手指拖拽中另一指操作工具栏、弹剪贴板卡片、点缩放还原、切模式、退后台、锁屏、失去控制权、系统 `ACTION_CANCEL` 与掌触 `FLAG_CANCELED`）：远端鼠标键全部释放，之后单次轻点正常；egui 工具栏在停止触摸 4 秒后仍能正常自动隐藏。
6. 直接触控测落点单击、长按右键只触发一次、放大视野平移与远端拖拽不混用；外接物理鼠标测绝对定位、左中右侧键、双轴滚轮方向；外接触控板在真机记录 `source`/`toolType` 确认走指针分支，双指滚动和悬停有效，不误入手机长按/捏合状态机；手写笔测试手掌接触不触发远端左键点击。

### 本地输入、远端键盘与密码管理

7. 在至少覆盖原生/Gboard 与两类主流中文第三方输入法（如搜狗、讯飞或厂商自带）下验证：服务器 URI 键盘与 Next、用户名 Next、密码 Done、密码管理器自动填入与登录成功保存提示；拼音组字中回车上屏不丢字也不直接登录；连续删除 emoji 不多删；收起键盘后原位置重点能弹键盘；横屏键盘提取模式下输入框和按钮可触达。
8. 自签名证书与私有 CA 正式包验证（见登录验收判据）；密码显隐切换保持光标与键盘布局，登出/回后台恢复掩码；多行密码粘贴明确报错而非静默改空格；长按服务器/用户名用系统菜单复制到外部记事本验证剪贴板真实写入。
9. 远端键盘：直输连续输入中文、英文、表情后紧接退格与回车，远端顺序与本地输入顺序严格一致；打开键盘直接点远端另一个输入框可连续填两个字段；关闭/取消键盘草稿不发且切页不留残留；整段输入本地退格只改草稿、空发送不动作、密码模式掩码、>32 字符纯 ASCII 密码无需剪贴板权限即可送达；长文本不可发送字符给明确原因提示。

### 返回、窗口、权限、文件与无障碍

10. 在 Android 12 与 Android 14/15（或更高）设备上分别测三键导航与手势导航：登录页/设备列表返回退后台；会话中覆盖层→画笔→缩放→HUD→子页逐级回退；侧滑返回中途取消不执行动作；有活动文件传输时离开会话弹确认。
11. Android 15 edge-to-edge 设备竖屏与横屏检查：登录标题/返回键不撞状态栏，登录按钮与底部输入框不落三键导航区，密码报错展开后按钮不被推出可视区且位置不跳动；横屏工具列、把手、胶囊避开右缘返回手势与底部手势区，Reader/读数不叠状态栏时钟；Viewer 沉浸正常进入与恢复。
12. 麦克风权限拒绝/允许/不再询问三分支：不支持麦克风的对端不弹权限；允许后自动开启无需再点；永久拒绝给去设置入口且回来状态正确；存储权限反馈在当前页可见。麦克风上行与静音在 Viewer 有常驻徽标，非观看页屏幕可自动熄屏，退后台音频行为符合设定。
13. 文件页：在设备 A 打开重命名/选中文件后返回并进入设备 B 文件页，B 上不出现 A 的路径、选择或已武装删除确认；同页改选同数量不同文件会解除删除确认；删除确认框按钮位置固定；大目录滚动流畅；点目录名进目录；使用系统文件选择器选照片/文档上传无需全文件权限；跨设备深链 `watch` 与切换会话按确认执行且不叠第二个 Activity。
14. 系统“字体大小”调最大档：登录 label、字段错误、设置原因与主要按钮文字不截断不重叠，键盘弹起可滚到提交；浅色/深色与语言切换后文案成对显示（无未翻译新增中文），简中常用字字形与西文显示正常；TalkBack 开启可聚焦本地主要按钮与开关、读出动作与选中状态，触摸探索本地工具栏时远端鼠标不乱动，自定义动作菜单能执行缩放与左右键。

## 实施归属与批次规则

1. **任务拆解与进度出处**：具体的 WBS 工作包编号、前置依赖、热文件冲突协调、验收标准与认领状态只在 [Android 交互改造 WBS](android-wbs.md) 维护，本文不保留第二份批次表。
2. **归属规则**（按 [改动归属](../distro/ownership.md)）：
   - `android/` 下的主控实现、原生桥、状态机与 `android/README.md` 行为同步属核心代码（`layer = "fork-core"`）；新增逻辑补丁按 `ownership.md` §5 在 `docs/distro/patches.toml` 登记（实现提交落地后再写 `source_commits` 与合法 `paths`），每个分类提交的提交说明写明 `Patch-ID`、归属、上游链接（或平台专属不能提上游的原因）、负责人、复审日期与验证证据（含真机未执行边界）。
   - 本方案默认**不修改上游 `crates/client-core`、`crates/net` 与协议代码**：证书 pin 用已有 `ServerConfig` 参数、`restore_input_control()`、`ServerApi::logout()` 和 `ControlTurn` 取还均为现成接口。若后续确有必须改共享层的需求，按 `ownership.md` §1 先拆干净独立的上游改动（不夹带品牌配置，遵守 `AGENT.md` 角色边界与 `#![forbid(unsafe_code)]`），Yonder 侧再按公共库接口接入；上游不接收且不兼容私有扩展不得另起语义分叉。
   - 打包流程、CI 清单断言与应用 Manifest 身份/打包适配按 `ownership.md` §3 归对应发行内容或核心构建适配处理；`patches.toml` 中涉及手势行为或测试数量的 `include`/`verify` 描述在对应实现分类提交内或随后的登记提交内同步更新当前真实口径，不保留过期数字；`paths` 与 `source_commits` 严格按 `scripts/ci/patches.py` 的 `check_sources` 顺序维护（先提交进 `source_commits` 再更新 `paths`）。
3. **文档同步纪律**：代码与文档冲突时先判定方向再动手（`AGENTS.md` §5）：实现目标规范时，在同一分类提交内把 `android/README.md` 覆盖更新为新的 HEAD 行为（WBS 状态与 SHA 可随代码提交填写真实 SHA 或紧接的登记提交补齐）；若维护者修改目标规范，直接更新本文对应规则。阈值参数只在本文定义一份，其他文档用链接指向。
