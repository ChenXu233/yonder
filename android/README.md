# Yonder · 彼方 Android 主控

Yonder 是基于 Farwing 的独立发行版，由 ChenXu233 维护，详见[发行说明](../FORK.md)。
应用名为 `Yonder`，包名为 `cool.cnb.yonder`。可与 Farwing 并存，应用私有数据和 Android Keystore
相互隔离。首次使用需单独登录并注册设备。

Rust + eframe/glow 的 Android 主控支持设备注册、账号登录、设备列表、设备页、全屏观看和观看设置。
可观看被控端画面（H.264，以及手机 MediaCodec 探测支持的 H.265 / AV1、HEVC 10-bit 硬解与 H.264 4:4:4 软解无损），
支持双向声音（播放被控声音、监听被控麦克风、手机麦克风上行）、多屏切换与画中画、显示设置与虚拟屏拓扑、查看被控摄像头、
文件传输、文字/图片/文件列表剪贴板、协同画笔标注和内置画面工具；控制连接支持触摸、实体键鼠、快捷键和手机输入法。
手机摄像头推给被控桌面不提供：会话协议 `SessionBody` 没有主控到被控的摄像头视频上行消息类型。外部原生插件也不提供：
桌面 `src/plugins/` 是 Windows DLL 与子进程 ABI 宿主，Android 10 起禁止从应用数据目录执行原生二进制，故画面增强以纯本机模块实现。
Android 当前只提供主控。

登录 token 与设备密钥保存在 Android Keystore，重开可恢复登录。设备页提供「观看」「控制」「观看设置」与「文件传输」（点「文件传输」建立观看会话后自动打开文件页）。
服务器连接正常且目标设备在线时，两个连接入口才可用，无法连接时会显示原因。服务器断线后，
列表保留上次同步状态与上次同步时间，标记为「上次在线」或「上次离线」。观看设置支持离线修改。

登录页与设备列表的凭据、离线与登出行为：

- **登录中可取消与可恢复**：登录或恢复期间主按钮位置固定显示阶段文案与「取消」按钮（也可按系统返回键取消），任务带取消令牌与代次递增，取消或超时后迟到结果不会写入表单；后台通道断开（如任务 panic）下一刷新周期即退出忙碌状态并提示可重试。
- **字段校验与固定错误槽**：服务器仅接受 `https://` 主机（或主机:端口，不要含 `http://`、路径参数或账号密码；路径参数会被忽略并在说明行提示），用户名 ≤128 字节且无控制字符，密码 ≤1024 字节；错误文字占用固定 supporting 说明槽（替换普通说明，不额外插入横幅推高按钮），修改对应字段即清除该字段旧错误。密码错误保留已输密码并聚焦密码框，绝不自动重试密码。
- **凭据持久化与恢复**：非敏感的 `last_server` / `last_username` 独立落盘（首次未提交的草稿在退后台时保存），密码绝不明文落盘，退后台、登出、登录成功提交都会复位密码掩码并清除密码编辑器的撤销历史（Ctrl+Z 不能恢复已清密码）。冷启动恢复遇到网络不可达且本机有保存 token 时，提供免密「重试恢复登录」（带单次退避自动重试）与「使用密码登录」两个入口；若本机有该服务器的设备缓存则直接进入离线模式设备列表（横幅显示「上次同步」UTC 时间与「重试连接」按钮），无缓存时显示「服务器不可达，暂无缓存设备」，不冒充真无设备。
- **会话失效与登出**：`presence_loop` 遇到 401/403 或服务端注销原因立即停止重试，切回登录页、清掉内存/落盘/Keystore 中的会话 token 并显示「登录已失效，请重新登录」（503 等临时网络错误仍按有界退避重试）。设备列表顶栏的「退出」与刷新图标拉开间距并弹确认框；确认后尽力携带旧 token 调用 `ServerApi::logout()` 注销服务端会话（短超时失败仍完成本机退出并提示「本机已退出，服务端注销未确认」）。登出保留 `last_server`/`last_username` 供下次预填，清除 `login_error` 与深链提示。
- **身份兜底与深链错误隔离**：登录页「重置本机登录身份」二次确认后删除本机设备密钥与 token、清旧 `device_id` 与服务器绑定，下次登录重新注册（保留服务器与用户名）。深链无法解析或设备不存在写入独立 `link_error` 浮层（关闭或登出即清除），绝不写入 `login_error` 冒充登录错误。登录页新增文案提供简体中文与英文。

观看页的画面等比居中，工具列贴边，操作面板按分区展开。控件位置由
[`native/src/ui/layout.rs`](native/src/ui/layout.rs) 统一计算，点击范围按实际绘制的控件逐个判断。

| 位置 | 竖屏（竖着拿的手机） | 横屏（横过来的大屏） |
| --- | --- | --- |
| 画面 | 居中，按原比例留黑边 | 同左 |
| 顶栏 | 上方黑边：返回、设备名、上限与「控制中 / 观看中」 | 无（横屏没有上方黑边，顶栏会盖住远端窗口标题） |
| 工具列 | 下方黑边：操作 / 键盘 / 快捷键 / 收起 | 右侧边缘：同上 |
| 面板 | 贴在工具列左侧 | 贴在工具列左侧 |

- **安全区布局**：`Layout.safe`（由 `Layout::new_in_safe_area` 计算）取 `InsetsSnapshot.content_safe_rect(w, h, avoid_ime=false)`，扣掉 `systemBars` 与 `displayCutout` 并避开左右 `systemGestures` 返回手势区与底部 Home 手势边距（`bottom_chrome_margin`/`back_gesture_margins`）；顶栏读数、工具列、把手、缩放还原胶囊、屏幕鼠标键和工具面板均基于安全矩形布局，交互热区 ≥48dp。向远端请求的采集尺寸 `display_pixels` 同样按安全区换算（**不扣 `ime` 软键盘 inset**，避免弹键盘触发远端采集分辨率抖动）。
- **沉浸与屏幕常亮**：主 Activity 使用 `@style/YonderTheme`（自定义深色 `NoActionBar` 主题）并声明 `hasCode=true`。`window_mode_plan` 边沿触发窗口标志（`YonderActivity.setWindowImmersive` / `setWindowKeepScreenOn`）：仅当处于观看页且有活动视频画面时开启沉浸（经 `WindowInsetsController` 隐藏系统栏，API 30 以下走兼容标志）与 `FLAG_KEEP_SCREEN_ON`；离开确认/深链切换确认模态框打开时临时退出沉浸但不撤常亮；**工具栏/HUD 自动显隐不改变沉浸状态**（防系统栏弹跳）。离开观看页、结束会话或画面停止时立即恢复系统栏并清除 `FLAG_KEEP_SCREEN_ON`（登录、设置和设备页不再永久常亮）。
- **返回与弹窗门禁一致**：深链切换确认、离开确认与链接复制兜底弹窗打开期间，`intent::modal_blocks_remote_input` 同时作用于 `route.input_blocked` 与 `control.set_input_blocked`（新远端按下/移动被拦截，已按下的释放 `up`/`cancel` 穿透防卡键），弹窗关闭后恢复。

点「操作」打开面板。

- **控制与输入** 提供直接触控、触控板、直输与整段输入，选中的方式以高亮表示。
- **画面缩放** 提供「全图 / 2.5× / 4×」本地画面缩放档位，标题右侧显示当前缩放倍率。
- **双指与反馈** 提供「智能双指」「双指右键」「震动反馈」三个独立开关，点亮高亮表示开启，默认全开。
- **显示** 提供画质档位和观看设置。
- **设备与工具** 提供声音、屏幕/小窗、摄像头、显示/拓扑、画笔标注、文件传输六个入口。
- **会话** 提供重新连接和断开连接。

只观看的连接不显示输入方式与打字方式切换，其余提供画面缩放、双指与反馈、显示、设备与工具和会话（具体能力受被控端权限与协议协商约束）。键盘和快捷键通过侧栏打开，快捷键包含修饰键和三行按键。

- 点面板外关闭面板，这次点击由面板消耗，远端不会收到点击。
- 点「收起」立即收起工具，没有打开面板且未操作时，工具栏 4 秒后收成贴边小箭头。
- 观看时点画面切换工具栏。控制时点画面操作远端，用小箭头或黑边找回工具栏。
- **统一返回状态机与预测性返回**：系统返回（手势或按键）与预测性返回回调统一由 `back.rs` 的纯函数 `compute_back` 决策，优先级依次为：显式覆盖、输入法已消费返回、关闭离开确认框、设备页登出确认/重置身份确认/证书弹窗、取消进行中的登录或恢复（保留已输入草稿与已保存会话）、关闭远端键盘（清空待发送队列，不发送残留按键）、文件页最上层弹窗或表单（`files_has_open_layer`，清空未提交草稿）、收起本地输入法、观看页浮层（剪贴板展开卡片折叠为 Capsule 或关闭（Capsule 态不拦截返回） → 工具面板 → 退出画笔标注并恢复鼠标控制 → 取消未确认手势）、清除 latch 修饰键。预测性返回（Android 13+ 系统回调）只展示本地预览进度与边缘方向，手势中途取消不修改任何会话或界面状态；Android 12 及以下回退到普通 `onBackPressed` 分发。返回分发与前台/焦点/弹窗状态自动对齐注册优先级。
- **观看页返回不直接断开会话**：连接中按返回取消连接；本地画面放大时先「还原缩放」回到 1× 全图；随后按 HUD 当前显隐唤出或收起工具栏（HUD 隐藏时按返回优先唤出工具栏）。显式离开观看页（离开入口或面板中的离开/断开操作）走统一离开门禁 `request_leave_session`：若 `FileManager` 有活动传输任务，弹出固定三按钮模态框——「继续后台」（保留会话与 `FileManager` 后台传输、释放远端输入并回设备详情页）、「取消传输并退出」（取消全部活动传输任务并结束会话）、「取消离开」（关闭弹窗留在当前画面，再按返回、Esc 或点遮罩也只关弹窗）；无活动传输时立即结束会话并按目标返回设备详情页或设备列表。
- 设备根页（Devices）与登录页（SignIn）按返回调用系统 `moveTaskToBack` 将任务退到后台，不销毁会话、不清除已保存登录状态。设备详情页（Device）返回设备列表（若有该会话的活动后台传输同样先经离开确认门禁）；声音、屏幕/摄像头、显示与拓扑子页面按返回回来源页；设置页有未提交数值草稿先强制按草稿 Id 提交、有分类子页先回分类列表、再离开设置；文件页弹窗/表单与来源导航同上。

- 触控板模式显示远端画面内的合成光标与本地淡出触点圈（不画独立本地白箭头）。失去控制权时快捷键面板关闭。
- **旋转与配置变化不拆会话**：Activity 在 `config_changes` 中接管 `orientation`/`screenSize`/`screenLayout`/`smallestScreenSize`/`uiMode`/`density`/`fontScale`/`locale`/`layoutDirection`/`colorMode` 等变化，不销毁重建 Activity。观看中横竖屏互换只按新视野更新本地 letterbox/视图，**绝不调用 `start_connect` 重连、不重建 `transport` 或 `FileManager`、不中断文件传输、不丢未提交草稿**；本地缩放比例与中心语义保持（切换被控屏幕仍自动回全图）。
- **Viewer 临时方向锁**：观看页操作面板首段提供「屏幕方向」三选项（`跟随系统` / `锁定横屏` / `锁定竖屏`），分别对应 `ActivityInfo` 的 `FULL_USER`(13) / `LANDSCAPE`(0) / `PORTRAIT`(1)。该选择只在当前会话内存中有效（`orientation_choice`，不写入 `Preferences`），离开观看页、结束会话或应用销毁时立即恢复 `13`（`fullUser`，尊重系统旋转锁）。
- **资源与任务析构兜底**：`Drop for ControllerApp` 先取消全部取消令牌再 `abort` 所有后台任务句柄（presence/login/restore/refresh/probe/session），随后释放远端输入与本地触控板/latch 按住态，执行 `FileManager::shutdown`、`videos.shutdown`、`transport.close_gracefully`、控制挂起与音频释放，幂等 `overlay_bridge.cleanup()`（销毁原生 `FieldOverlay` 并 detach `InsetsBridge`），Android 上恢复系统栏/清除常亮/方向恢复 13 并清弱 Activity 引用。**`Drop` 绝不写偏好磁盘（`DROP_SAVES_PREFERENCES = false`）、绝不 `block_on`**。`net/rtc.rs` 的 HUD 指标循环用 `AbortTaskOnDrop` 守卫，外层会话任务被 abort 时自动一并停止，不会残留每秒空转的僵尸任务。

观看设置的人体工程学参照电脑端（左侧分类导航 + `menu_row` / `switch_row` / 子页选择列表），按触屏尺寸放大：
顶部是单行四分类栏「画质 / 编码 / 声音 / 扩展」，切换分类时内容区各自保留独立的滚动位置；分组卡片内行与行用细分隔线相连，
布尔项统一用整行可点的右侧胶囊开关，选项类设置用「左标签 + 右侧当前值 ›」的行进入该选项的子页勾选（选中即保存并回到分类列表）。
不可用的选项保持显示但置灰，并在右侧或说明里写明原因（如未开 4:4:4 软解时的无损画质开关）。修改自动保存，无需手动点保存。

各分类内容：
- **画质**：画质档位勾选列表（自动 / 流畅 / 高清 / 超清 / 原画 / 自定义 / 无损，含被控端实际执行档位读数）、自定义码率步进与预设、帧率步进与预设（含被控端实际帧率读数）、弱网时优先降低策略子页、分享链接与「复制链接」。
- **编码**：优先编码格式子页（自动 / 优先 H.264 / 优先 H.265 / 优先 AV1）、10-bit 解码、4:4:4 软解、无损画质、原画质档位 4:4:4、请求 HDR，以及当前开关组合下声明的解码器摘要。
- **声音**：被控端音量（0–200%）与静音开关、影院模式开关、「后台继续播放声音」开关（`background_audio` 默认关闭，即退后台暂停远端声音）；会话内麦克风监听与手机麦克风上行在观看页「操作 → 声音」面板控制。
- **扩展**：剪贴板同步（文字与图片、文件列表）与手动拉取被控端剪贴板、内置画面工具（锐化、色彩滤镜列表、准星、三分网格）、所有文件访问权限状态与开关及系统权限设置入口。

编码偏好、10-bit 或 4:4:4 许可在会话进行中修改时会保存后自动重连，以更新 HELLO 解码器声明；普通画质、帧率、HDR、4:4:4 色度、音量与静音可即时下发或生效。

## 键鼠控制

观看和控制是设备页上的两种不同操作。点「观看」只建立观看连接，不申请控制权；点「控制」会
建立连接，并在被控端报告本次能力后自动申请控制权（SESSION `ControlTurn`，与 Windows 主控、
网页端同一套逻辑，见 [docs/protocol/v2-design.md §4.2](../docs/protocol/v2-design.md)）。
被控端同一时刻只把一位参与者的键鼠注入桌面：别人持有时显示谁在控制，设备没有共享控制权时写明
没有权限；申请被拒的原因（`not_allowed`、`held`、`shared`、`declined`、`unavailable`）会翻成
中文显示在读数行。

初始连接意图由设备页「控制」（自动申请控制权）或「观看」（只看不申请）决定；**同一会话内可以
不拆连接地申请或交还控制**（不结束视频、不中断 `FileManager` 文件传输）：

- **四态常驻控制胶囊**：Viewer 在安全区内显示常驻控制胶囊并加入 `Layout.capsules`（自动纳入 `Layout::regions()`，所有画布触点归属与 `ui_rects` 命中均排除它，点击不穿透远端），高度 ≥48dp，**不随 HUD 4 秒自动隐藏而消失**。胶囊由 `lifecycle_core::classify_capsule` 输出四态：控制中（点击交还）、仅观看（点击申请控制）、取权中（等待应答/连接恢复）、控制不可用或被拒（显示具体原因如被他人持有、无控制权限、传输恢复中，附允许的「重试申请」）。被拒原因由 `RefusalLatch` 跨 HUD 隐藏与通知 TTL 保留，拿到控制权或离开会话才清除；顶栏控制状态标签与胶囊同源。
- **申请控制**：按 `plan_request_strategy` 决策——无 `CONTROL` 能力（`granted == Some(false)`）直接禁用申请并显示原因；默认 `TakeLocal` 走 `control.take()`（`MouseMode::Local` 绝对指针 + neutral 光标确认，与触屏坐标模型一致）并把会话内控制标记置为控制态；深链等外部入口不调用申请接口。触控板光标合成策略在持权且触控板模式下重新生效。
- **交还控制**：严格按 `release_control_steps()` 顺序——先 `release_remote_inputs` 在仍持令牌时把线上全部已按鼠标键/键盘/触点释放（并清触控板本地按住态），再 `suspend_control_session()`（`suspend_mouse_control()`）。`suspend_mouse_control` 不会把内存 `device_preferences.control_enabled` 改为 `false`、也不触发偏好 publish，Android 侧也不写磁盘 `Preferences`；同时清理 Trackpad 光标合成状态但**不会把鼠标模式改回 `Local`**，保证交还后真正处于观看态。后续同会话内可再次点击申请控制。
- **瞬断恢复控制权（`restore_input_control`）**：每个恢复连接周期（按会话代次变化或 `transport_connected` `false→true` 边沿划分的 epoch，由 `RestoreEpochGate` 计数）最多调用一次上游 `StreamControlHandle::restore_input_control()`。调用前必须通过 `RestoreGate` 全部门禁：会话活跃、传输已连接、会话 ready、已出首帧、窗口有焦点，且没有打开菜单/工具面板/sheet、画笔标注开启或切换中（上游在此态会清 pending 甚至禁用鼠标）、剪贴板阻断卡片或输入法切换过渡。门禁暂不满足时不消费本 epoch 机会，条件满足后再尝试；上游内部已保证多人房间不自动夺权，若未恢复则常驻胶囊提供一键手动申请。

画面支持本地放大观看（只改变手机上的视野缩放与位置，不修改被控端分辨率、不触发重连或改协议坐标）。拿到控制权后两种操作方式：

触控板与直接触控各自有独立显式状态机（`src/ui/trackpad.rs` 与 `src/ui/direct_touch.rs`）。触控参数取自系统 `ViewConfiguration`（`getScaledTouchSlop()`、`getDoubleTapTimeout()`、`getLongPressTimeout()`，并在设置变更后自动刷新），手势定时推进使用 `MotionEvent.getEventTime()` 硬件时间戳：同一触摸序列无论分几帧投递、中途是否卡顿，远端动作序列完全一致。

| 手势 | 直接触控 | 触控板 |
| --- | --- | --- |
| 一指轻点松开 | 左键单击落点（在画面内按下即定位） | 最后一指抬起立即在当前远端光标处左键单击一次（零双击等待；未移动光标时不额外发 `Move`） |
| 一指直接滑（未放大 1×） | 按住左键拖动（目标位置移动排在按下前） | 超过 touch slop 立即转纯移动、本次接触不再具备轻点资格；slop 内零漂移，首次越界补发累计残差增量 |
| 放大（>1×）后一指直接滑 | 只平移本地视野（不按远端左键） | 移动光标（不按键），放大后光标靠近屏幕边缘时本地视野自动跟随光标 |
| 快速双击第二下按住并移动 | 按住左键拖动远端（越过 slop 连续移动，松开即停） | 第二下按下即发 `LEFT_DOWN` 进入拖动（无拖移锁定；slop 内抑制微移、越界补残差），松开立即停止且不记为下一次双击起点 |
| 快速双击两下均不移动 | 两对完整 `LEFT_DOWN/UP` 由远端合成双击（第二击落点收敛到第一击容差内） | 同左 |
| 长按不动（系统长按超时） | 右键单击一次（`tick` 与抬起 `up` 任意先后顺序下都恰好一次右键，绝不补左键） | 不触发任何远端鼠标键，仅进入长按已消费态（本地提示圈淡出），松开也不补单击 |
| 双指捏合/张开 | 以双指中点为锚缩放本地画面（判定后锁定到抬起，不发滚轮） | 以远端光标为锚缩放本地画面（间距变化超 2×touchSlop 判捏合并锁定） |
| 双指平行滑 | 滚轮 | 滚轮（方向向量点积判定同向；单指静止另一指需超 2×touchSlop 才判捏合；方向受「自然滚动」开关控制） |
| 双指轻点 | 最后一指抬起立即右键单击（零延迟，无 280ms 延迟窗；受「双指右键」开关控制） | 最后一指抬起立即右键单击（跟踪峰值手指数与各指位移 slop，与两指抬起先后无关；第 1 指已移动光标、滑入多指滚动/缩放或某指落 HUD 均取消） |
| 三指轻点 | — | 呼出/收起远端输入软键盘（与工具栏「键盘」按钮同一入口） |
| 放大预设 2.5× / 4× | 「操作 → 画面缩放」按钮与底部缩放还原胶囊 | 同左（触控板不再用双指双击触发 2.5×，避免与右键冲突） |

- **多指存在性**：屏幕原始触点统一计数（含落在 HUD 上的触点），第 2 指落下立即取消未发出的单指轻点并按策略释放进行中的单指拖拽；双指判定在平行滚与捏合间一旦锁定，直到手指数变化前不互相切换。黑边起点触点只参与本地视口平移/缩放与多指统计，绝不发送远端越界 `Move` 或点击。
- **屏幕鼠标键小组件**：触控板画面左下角提供默认收起的可展开鼠标键组件（左键点按、左键显式「按住」供框选、右键、中键与收起按钮），热区均不小于 48dp；组件区域点击不穿透到远端画布，按住态在统一释放路径中一并释放，且不依赖 4 秒自动隐藏的工具栏保持可见。
- **光标合成与触控反馈**：触控板模式下通过 `MouseMode::Remote`（保持 `relative=false` 绝对定位）开启采集端光标合成（`StreamRequest.cursor=true`），由远端画面自带真实光标，本地不再绘制独立的白色鼠标箭头避免双光标漂移；手指触屏即时反馈只画短暂淡出的本地触点圈（本地下落即画，不等远端 RTT）。离开触控板或交还/暂停控制时恢复原鼠标模式并释放已按输入。
- **缩放边界与复位**：本地缩放范围为全图 1× 至 6×；放大后屏幕底部中央显示「当前倍率 × 还原」胶囊（点一下回全图，首次放大还会短暂显示一行手势提示），「操作 → 画面缩放」可随时选全图 / 2.5× / 4× 或按系统返回键退出放大。横竖屏保持当前缩放语义，切换被控屏幕时自动回到全图。
- **仅观看（未持控制权）**：双指捏合缩放、双指平行滑动平移画面和（放大后）单指滑动平移画面都在本机生效，不发送任何远端输入；单指轻点画面仍用于切换工具栏显隐。
- **触控归属与 HUD 隔离**：每个触点按下时记录归属（远端画布 / 本地 HUD 与工具按钮 / 本地视口平移），后续移动与抬起严格按归属路由并清理归属表，不再出现在 HUD 按下却在画布派发 `up`/`move` 的错配。HUD 按钮的按下、抬起与工具栏计时独立工作，不会误发远端点击。震动反馈统一由 `src/haptics.rs` 走 `View.performHapticFeedback(code, 0)`（`flags=0`，无需 `VIBRATE` 权限），可在「双指与反馈」关闭。「双指右键」关闭时双指轻点不发右键。
- **触控板参数与持久化**：连接前「设置 → 扩展 → 触控板」和会话内「操作 → 触控板」均可调触控灵敏度与加速档位及「自然滚动方向（Mac 风格）」开关（默认关闭即 Windows 方向：手指上滑内容下滚；开启后内容朝手指方向移动）。参数持久化在 `Preferences`（`trackpad_sensitivity` 默认 1.0、范围 0.5–3.0，`trackpad_accel` 默认 1，`trackpad_natural_scroll` 默认 false），修改即保存，不触发重连。锁定的 latch 修饰键会包裹触控板点击（含双击拖与鼠标键小组件），消费一次后自动清除。
- **输入源四分流**：物理鼠标（`Source::Mouse` / `ToolType::Mouse`）走独立指针分支，按画面绝对定位，支持左、中、右、侧键、拖动与 `AXIS_HSCROLL`/`AXIS_VSCROLL` 双轴滚轮，不经过手指轻点/长按/双击识别；外接触控板（`Source::Touchpad`）只按指针/滚轮处理，其非按压裸触点流不进入手机软件触控板状态机；手写笔（`ToolType::Stylus`）优先于手指（笔落下时取消进行中的手指手势并抑制后续掌触误点），当前未协商远端 PEN 压感注入时笔位置降级按鼠标绝对位置与按键发送；系统 `ACTION_CANCEL` 与 `FLAG_CANCELED`（掌触拒绝）一律走取消路径释放已按按钮、绝不触发点击。
- **实体键盘**：按物理键发送，字符由远端布局和输入法决定。支持按住、重复和左右修饰键；Esc 发给远端，
  Android 返回、音量等系统键留在本地。剪贴板展开卡片（Expanded）、画笔标注、工具面板（操作/快捷键）打开期间外接物理键盘同样暂停发送（吸底进度胶囊 Capsule 不阻断）（Esc 优先用于本地关闭浮层；按键释放始终穿透门禁送达远端防卡键）；快捷键面板里的屏幕按键芯片仍可点击。系统或模拟器拦截的按键不会到达应用。
- **快捷键**：点亮 Ctrl、Alt、Shift 或 Win，再点普通键即可组合，例如 Alt → Tab；用后自动清除修饰键。

### 触控热区、对比度与震动反馈标准

- **热区与间距**：交互触控目标 ≥48×48dp（`theme::CONTROL_HEIGHT=48`、`metrics::MIN_TOUCH=48`），相邻独立目标净间距 ≥8dp（`layout` 的 `RAIL`/`CELL`/`ROW`/`BAR`/`TOOL_MIN` 统一按此排布：顶栏返回 48×48、收起把手 48×64、工具列按钮 48×48、缩放还原胶囊高 48、画笔色块与工具按钮 ≥48dp 且行列间距均 8）。快捷键面板改 3 列（`KEY_COLUMNS=3`），chip 文字按 `chip_text_max_width` 截断不溢出；`nav_row` 右侧值限宽（≤42% 行宽）不推挤左标签；画质选项拆行显示且保持 `Tier` 顺序；设置开关/滑块/提交按钮高度均 ≥48dp。测试 `all_touch_targets_48_and_gap_8` 在 360×640、640×360、1080×2400、320×640 分辨率下实测真实绘制矩形达标。
- **对比度与状态线索（`src/contrast.rs` + `ui/theme.rs` `ThemePalette`/`pal()`）**：语义色统一走 `pal()`（按当前生效主题在 `contrast::DARK` 与 `contrast::LIGHT` 两套 WCAG 达标调色板间实时切换）。品牌 `accent`（`#009993`）仅用于图标/装饰，**带白字的主按钮填充统一用 `primary_fill`（`#007772`，白字对比 5.41:1 ≥4.5）**；禁用行的原因/说明文字恒用 `MUTED`（`reason_text()`，绝不使用低对比 `DISABLED`，禁用只弱化标题/图标）；`menu_row` 只有 `selected && enabled`（`metrics::menu_row_paints_selection`）才刷选中底色（避免 `MUTED` 在选中底上掉到 4.5 以下），选中行与 chip 对勾用高对比 `accent_text`、选中边框与焦点描边用 `border_focus`（组件对比 ≥3:1）；浮层读数/胶囊用不透明 `wash` 底衬防止远端白底画面降低文字可读性。画笔工具条显示当前颜色名称文本（不只靠颜色或 hover），6 个 48×48 色块按 `annotation_check_mark` 画高对比对勾并带 `swatch_border_color` 边框。开关行/胶囊用滑块位置或高亮填充+文字双重区分状态。
- **震动反馈规范**：所有震动经 `haptics::perform` 调 `View.performHapticFeedback(code, 0)`，**flags 恒为 0**（绝不传忽略视图或全局设置的标志）；执行前同时要求 App「震动反馈」开关（`gesture_haptics`，实时同步到 `haptics` 原子开关）、`View.isHapticFeedbackEnabled()` 与系统 `Settings.System.HAPTIC_FEEDBACK_ENABLED` 三者全开。常量按 API 级别下限选值并逐级安全回退（`javap` 实测值：`VIRTUAL_KEY=1` API 5+、`CLOCK_TICK=4` API 21+、`CONTEXT_CLICK=6` API 23+、`VIRTUAL_KEY_RELEASE=8` API 27+、`CONFIRM=16`/`REJECT=17` API 30+、`TOGGLE_ON=21`/`TOGGLE_OFF=22` API 34+，低版本回退到已支持的低常量或跳过）。连续移动、滚动、平移过程中不震动；拖拽锁定/捏合锁定等阈值确认一次接触只震一次；设置开关行切换经队列触发 `ToggleOn`/`ToggleOff` 轻反馈。

### 外观主题、内嵌简中字体与系统字号缩放（fontScale）

- **主题选择（跟随系统 / 深色 / 浅色）**：「设置 → 扩展 → 外观」首组提供三选一（词条来自 `i18n::settings`：`appearance_theme`/`theme_system`/`theme_dark`/`theme_light`），持久化在 `Preferences.theme`（字符串 `"system"`/`"dark"`/`"light"`，默认 `"system"`，serde 缺省回填，非法值按 `System` 处理；用户选择才写盘，系统深色切换本身不改动 `prefs.theme`）。选择后立即保存并实时应用（不拆会话、不重连）：`ui/theme.rs` 的 `apply(ctx, choice, font_scale, system_night)` 根据 `resolve_dark(choice, system_night)` 调 `apply_palette_index` 切换 `pal()` 到 `DARK` 或 `LIGHT`（`ACTIVE_PALETTE` 为 thread-local `Cell` 避免并发串色），并通过 `set_theme` 与两套 `set_style_of` 同步 egui 的 `Visuals`（`DARK`/`LIGHT` 两套 `ThemePalette` 的文本、`MUTED`、`primary_fill` 白字、`border_focus` 均通过 WCAG 对比断言；原 `configure(ctx)` 签名保留并转调 `apply(ctx, ThemeChoice::Dark, 1.0, true)`）。原生窗口底色仍用 `YonderTheme` 深色防启动闪白。
- **内嵌简中子集字体与真粗体（`src/fonts.rs`）**：字体直接通过 `include_bytes!("../fonts/NotoSansSC-Regular.ttf")` 与 `include_bytes!("../fonts/NotoSansSC-Bold.ttf")` 内嵌进二进制（各约 2.3MB 的简中子集，附 `OFL.txt`），不复制到 `assets/`、不依赖系统是否预装 CJK 字体。字体族规则：`Proportional` 以 `Ubuntu-Light` 等西文/emoji 字体在前（西文 `A` 命中西文字形），`noto-sc` **追加在末尾**（绝不 `insert(0)` 污染西文，系统 `NotoSansCJK-Regular.ttc` 仅在最末兜底）；`Monospace` 保留 `Hack` 首位后追加 `noto-sc`；真粗体族 `FontFamily::Name("Strong")` 列表为 `["noto-sc-bold", "Ubuntu-Light"]`（不加假斜体/加粗缩放，由子集自带 Bold 字重渲染）。代码里全部 9 处 `.strong()` 均配套 `.family(bold_family())`（`bold_family_for` 在未装字体的裸测试 `Context` 上兼容回退），有源码扫描测试保证无遗漏。启动时 `ControllerApp::new` 在 `configure` 前调 `fonts::install_fonts`（每个 `Context` 只装一次），全平台生效。
- **系统字号缩放 `fontScale`（Option B：`zoom_factor` 恒 1.0）**：`zoom_factor` 始终固定为 `1.0`（1pt = 1dp，画布 letterbox、远端触点映射与 `display_pixels` 不随系统字体大小变化）；字体大小改由 `text_styles` 缩放——基准 `Small`/`Monospace` 13pt、`Body`/`Button` 16pt、`Heading` 26pt，经 `metrics::scaled_font_size` 缩放并钳制最小 ≥12pt（`fontScale` 小于 1 也不低于 12pt；`Spinner.size` 直径不当作字号缩放）。同步逻辑 `sync_appearance` 在 `ui_body` 最前执行：`fontScale` 直接读 `InsetsBridge` 快照的 `font_scale`（槽 21），`system_night` 由 `probe_system_night` 以 500ms 节流读 `Configuration.uiMode`（`(uiMode & 0x30) == 0x20`）；只有 `(theme_pref_id, font_scale_milli, system_night)` 缓存键变化时才调一次 `theme::apply`，`fontScale`/`uiMode` 已在 `config_changes` 中不会重建 Activity，也不会写盘 `prefs.theme` 或中断会话。
- **大字体弹性行高与标签/详情堆叠**：`menu_row`/`switch_row`/`nav_row`/`submit_row` 在 `fontScale ≤ 1.25` 且宽度足够时保持紧凑行高（单行裁剪）；当 `fontScale > 1.25` 或文本宽度超出并排空间时，`metrics::should_stack_detail` 触发标签在上、详情/值在下的**上下堆叠全宽换行**（`switch_row` 右侧开关轨道固定在 48dp 槽内居中，文字区与轨道留 ≥12dp 间距）。行高经 `metrics::elastic_row_height` 计算始终 ≥48dp 并容纳多行内容，绘制矩形由 `row_label_detail_rects` 计算保证 label 与 detail 互不重叠、均在行框内；chip 文字继续限宽裁剪不溢出。测试覆盖 `fontScale` 1.0/1.3/2.0 下 galley/矩形不重叠、`zoom_factor==1.0` 与双主题 WCAG 对比。

### 界面语言与国际化（i18n）

- **语言选择与持久化**：「设置 → 扩展 → 界面语言」在外观主题组之后提供三选一（跟随系统 / 简体中文 / English，词条来自 `i18n::settings` 的 `ui_language`/`theme_system`/`lang_zh_cn`/`lang_en`），行高按弹性高度 ≥48dp、间距 8dp 并带选中对勾。选择持久化在 `Preferences.language`（字符串 `"system"`/`"zh-CN"`/`"en"`，serde 缺省回填 `"system"`，反序列化与 `set_language_choice` 自动把非法值归一为 `"system"`），经 `ExtraSettingsAction.language` → `next_prefs.set_language_choice` → `anything` → `save_preferences` 立即写盘；`start_connect`（`live && (codec_changed || caps_pref_changed)`）与 `apply_stream`（`live && (stream_changed || cinema_changed)`）守卫都不含 `language`，因此**切换语言只重绘本机 UI，绝不拆会话、不重连、不重载流参数或重建 `FileManager`**。
- **语言解析与每帧同步顺序**：`i18n::resolve_language(pref, system_tag)` 对 `"zh-CN"`/`"en"` 直接给 `Lang::Zh`/`Lang::En`，对 `"system"` 走 `Lang::resolve_system`（`zh`/`zh-`/`zh_` 前缀归中文，其余语言归英文）。`ControllerApp::sync_language` 在 `ui_body` 中紧跟 `sync_appearance` 之后、派生 `form.language_en`/`set_ui_english`/`native_fields::set_lang_en` 之前执行：`system` 模式下以 800ms 节流经 JNI `Locale.getDefault().toLanguageTag()` 探测系统语言（非空才更新缓存），用 `language_key_for` 生成缓存键（非 `system` 时键的系统部分置空，改系统 locale 不会引起固定语言界面抖动）。键变化时严格按顺序执行：① 设置本地 `i18n` 原子语言（`GLOBAL_LANG`）→ ② `farwing_client_core::i18n::set(ZhCn/En)`（同帧随后的 `form.language_en`/`UI_EN`/`native_fields` 语言标志随之同步）→ ③ `editor::apply_java_language` 设置 Java 语言并刷新已打开输入条 → ④ 若远端输入条打开，用 `refresh_status_now` 强制重推本地化状态行文本 → ⑤ `ctx.request_repaint()`。只有 Java 应用返回成功才记录 `last_language_key`（Activity 暂不可达时下一帧自动重试），该过程不写盘 `prefs`、不触碰 transport/session/file_manager。
- **Java `UiStrings`/`RemoteEditor` 单一 ClassLoader 切换**：`RemoteEditor` 由 `editor.rs` 的 `ensure_remote_class` 用单一进程级 `InMemoryDexClassLoader`（加载 `OUT_DIR/classes.dex`）加载并缓存在 `REMOTE_CLASS`，`Editor::start` 也复用同一个 `ensure_remote_class`。`apply_java_language` 在 `intent::with_activity` 内从 `REMOTE_CLASS`（`Class` 对象）调 `getClassLoader()` 取得**加载 `RemoteEditor` 的同一个 loader**，再用该 `loader.loadClass` 加载 `UiStrings`（全局缓存 `UI_STRINGS_CLASS`），保证 `UiStrings.overrideTag` 与 `RemoteEditor` 读取的是同一个 `Class` 静态字段，绝不因跨 loader 加载而分裂。调用顺序严格为先 `UiStrings.setLanguageTag(tag)`、后 `RemoteEditor.refreshOpenDialogs()`（其内部 `refreshStrings` 重设全部按钮文本/描述并 `refreshNote()`）；`PENDING_LANG_TAG` 在 Activity 尚未就绪时保存目标 tag，并在后续重试与 `Editor::start` 新建输入条实例后补应用，因此**键盘从未打开过或正打开时切语言都立即生效**。
- **词条表覆盖与中文业务比较清零**：核心界面与错误/状态文案统一取自纯 `std` 词条模块 `src/i18n/`（`files`、`settings`/`display`/`controls`、`viewer`/`panels`/`session`/`annotation`/`control_capsule`/`a11y`、`devices`、`clipboard`、`sysmsg`）与登录词条 `login_strings`（`auth_flow::strings_for`）。P3 新增 92 个 `&'static str` 字段（`SettingsText` 增至 179、`DisplayText` 114、`ViewerText` 75、`FilesText` 248 个字符串字段，测试字段列表/数量断言同步更新）与 26 个 `fmt_*` 函数，ZH 文案与原中文逐字一致、EN 全部纯 ASCII（无 CJK/全角标点/弯引号/省略号）。业务分派只认协议码或枚举、绝不比较翻译文案：`controls::is_online`/`status_color` 只判 `online`/`offline` 协议码；设备状态标签由 `i18n::devices::status_label(lang, status, server_online)` 按码映射；文件任务状态由 `TaskState` 枚举经 `task_status_label` → `files::task_status_text` 渲染（`state_text` 只用于显示不做比较）；Viewer 鼠标键面板 `draw_mouse_pad` 改按 `PadMouseKind` 枚举五臂分派；`keys`/`panels`/`settings_extra` 的静态标签表改为按语言生成的函数/`OnceLock` 缓存（`bar_chips()`/`operations()`/`filter_rows()`）。
- **i18n 测试与并行安全**：`w14_p3_tests.rs`（18 项）用花括号配对剥离 `#[cfg(test)]` 模块后扫描 19 个核心源文件（`ui/login.rs`、`ui/devices.rs`、`ui/controls.rs`、`ui/settings.rs`、`ui/panels.rs`、`ui/viewer.rs`、`ui/keys.rs`、`ui/gesture.rs`、`ui/trackpad.rs`、`ui/transport.rs`、`ui/hud.rs`、`ui/viewport.rs`、`session_actions.rs`、`pages.rs`、`settings_extra.rs`、`display_ui.rs`、`files_page.rs`、`file_transfer.rs`、`lib.rs`），非 `log::` 代码中的 CJK 字符串字面量为 **0**（白名单 0 条，扫描器自带防误删生产代码自检），同时断言新 `fmt_*` 英文输出与 EN 表无 CJK、`UiStrings` 加载顺序与 loader 一致、语言保存不重连及 `Category::Extra` 实点写盘。测试从不切换进程全局语言到英文（英文断言全部走显式 `lang: Lang` 纯函数），确保并行测试零互相污染。真机 Java 同 loader 静态共享、系统语言切换跟随与切语言不断会话仍列入 WBS `W-14` 真机验收项。
### 本地原生输入覆盖层、键盘与 Insets 避让

所有本地文本/数值输入框（登录服务器/用户名/密码、设置数值草稿、文件新建/重命名）由挂在 Activity `android.R.id.content` 下的真实可见原生 `EditText`（`FieldOverlay.java`，每字段一个原生框，精确对齐 egui 卡片外框）承载，不再使用透明 2×2 隐藏输入框或自绘粘贴气泡。文本与选区编辑主权归原生 `EditText`（自带光标手柄、选择手柄、系统浮动剪切/复制/粘贴菜单和放大镜）；egui 只绘制字段背景/边框与**固定高度的 supporting 说明/错误槽**（有错误时替换普通说明，不额外插入横幅推挤「登录」等按钮位置），不重复绘制同位置文本造成重影。

- **字段类型与动作**：服务器框 `textUri`（关自动纠错）+ `Next`，经 `ServerConfig::new` 预校验后跳用户名，`http://` 明确提示必须 `https://`、URL 子路径/查询参数被规范化源忽略时明确提示、supporting 槽显示目标 `origin`；用户名框普通文本（关自动纠错）+ `Next`，校验非空/无控制字符/≤128 字节后跳密码；密码框 `textPassword` + `IME_FLAG_NO_PERSONALIZED_LEARNING` + `Done`，`Done` 提交登录但**组字未结束时的 Enter 只结束组字绝不触发登录**；密码眼睛按钮只切换 `TransformationMethod` 不改 `inputType`（保持光标选区、不闪键盘）；密码粘贴含换行时在固定错误槽明确报错、不静默改空格；密码框禁剪切/复制但保留粘贴。数值框用 `number`（或小数）+ `Done` 与单位后缀，越界保留草稿并在固定槽提示范围不静默吞掉；文件表单文本用 `text` + `Done` 直接执行确定。提交登录/数值草稿或响应 `Next`/`Done`/`Tab` 前先从 Java `getText` 拉取最新文本（返回键提交数值草稿同样先 `pull_java_texts_now`），用户输入期间以原生 `textToken` 保护不被旧 Rust 字符串回写覆盖。
- **单一 IMM 通道**：屏蔽 winit/egui `PlatformOutput.ime` 与 `decorView` 的自动键盘 show/hide（`o.ime=None` 并在 `raw_input_hook` 清理 IME/safe-area 抖动事件），IMM 焦点与 `showSoftInput`/`hide` 只由 `FieldOverlay` 负责；`softInputMode` 在桥挂载时尽早设定，`EditorInfo` 用 `NO_FULLSCREEN` 不用 `NO_EXTRACT_UI`。收起键盘后在原位置再点字段通过原生槽位点击重新请求 `requestFocusAndKeyboard` 立即弹出键盘。本地字段与远端输入条互斥（聚焦本地字段先收起远端输入条/键盘，聚焦远端输入条先 blur 本地字段）。
- **密码隐私与兼容开关**：`show_password` 在登出、回到登录页、登录成功提交、退后台（`WindowFocused(false)`）一律强制复位为隐藏并清理密码撤销快照，登录成功同时清空原生密码框文本。「设置 → 扩展 → 本地键盘」提供「安全键盘兼容」开关（`prefs.secure_keyboard_compat` 默认 `false`），应对部分国产 ROM 密码安全键盘劫持时切换兼容 `inputType`，本地掩码与禁剪切/复制保持不变。
- **Autofill 密码管理器**：服务器框不设凭据 hint，用户名/密码分别声明 `autofillHints`（`username`/`password`）且 `importantForAutofill=AUTO`。仅在服务端验证真实密码登录成功且代次匹配（`AutofillCoordinator` 按 `auth_generation` 单次门控）后调用 `AutofillManager.commit()`；密码错误、取消或重新发起登录先调 `cancelAutofill()`，登出/重置身份 `reset()`。本地字段原生 `EditText` 位于主窗口真实 bounds 下，可被密码管理器直接识别与自动填充。
- **Insets 实时快照与避让**：`InsetsBridge` 在 decorView 上设置 `OnApplyWindowInsetsListener`（并在 API 30+ 经内部隔离类注册 `WindowInsetsAnimationCallback`），向 Rust 推送 24 槽物理像素边距快照（`ime`/`systemBars`/`displayCutout`/`systemGestures`、density、`fontScale` 与 `ime` 可见位）；Rust 经 `scaled_to_points` 一次换算后使用，不重复乘 density。本地表单页 `avoid_ime=true`：内容可用区取 `content_safe_rect`（`ime`/`systemBars`/`cutout` 各边取最大值不重复累加），聚焦字段被键盘遮挡时按 `scroll_delta_to_reveal` 自动滚动露出；Viewer 画布 `avoid_ime=false`（软键盘不挤压视频画面），HUD/底部控件/缩放还原胶囊/屏幕鼠标键避开 `bottom_chrome_margin` 与左右 `back_gesture_margins` 系统返回手势区。本地原生字段/输入法可见时按系统返回先执行 `DismissIme`（`FieldOverlay.hideKeyboard()`）收起键盘，再进入页面/弹层返回优先级。
- **事件驱动刷新**：`FieldOverlay`、`InsetsBridge`、`RemoteEditor` 在 Java 事件投递后调用导出符号 `nativeWake`/`nativeInsetsWake`/`nativeEditorWake` 唤醒 Rust `request_repaint`；界面空闲时不保留 25 ms 固定重绘，仅按发送队列/合并窗口精确到期时间与过渡动画请求帧。复制分享/深链链接一律通过 `intent::set_clipboard_text`（Android `ClipboardManager`）写**系统剪贴板**，绝不回退到 egui 进程内假剪贴板；系统拒绝写入时弹出可选中全文浮层（返回键或按钮可关闭）。

### 输入法：远端键盘（非模态底部输入条）

先点远端输入位置，再点工具列上的「键盘」（或触控板三指轻点）调出系统键盘。「控制与输入」区的按钮决定键盘上传文字的方式，选定后记在本地。

远端输入连接挂在主 Activity 窗口底部的**非模态输入条**（`RemoteEditor` 直接作为子 View 放进 `android.R.id.content`，不是模态 `Dialog`，无点外部关窗、无遮罩变暗），底部实时贴 `ime` inset 顶面、不被软键盘遮挡。输入条打开期间 Viewer 的输入路由窗口保持开启（画布输入门禁与 IME 可见性解耦）：用户可直接点击远端画面上的另一个输入框移动远端光标并继续打字，键盘保持打开不收起；输入条本身矩形（由 `barBounds()` 上报窗口物理像素）与上方状态行属于本地 UI 热区，落在其上的触摸不会穿透到远端画布。远端输入条打开时外接物理键盘字母/符号键由 native 层统一消费进键盘发送队列并返回 `Handled`（Java 侧不再二次消费 `onKeyDown` 防双发），软键盘 IME 的 `commitText`/组字/删除差量由 Java `InputConnection` 处理。

- **直输**（默认）：普通文本 `inputType`（关闭自动建议，去掉 `VISIBLE_PASSWORD` 与全屏提取标志），维护文本镜像
  按组字边界差量上传：拼音组字过程不逐段发字，提交/上屏只发一次；退格与光标后删除（Forward Delete）按完整
  Unicode 码点处理，支持数字小键盘回车；未处理的物理按键交系统默认处理。适合日常连续输入。
- **整段输入**：本地输入框草稿只有点「发送」或键盘 SEND 才发往远端；空草稿禁用发送且绝不发空回车；发送即清框
  并按序号去重，组字中或含换行/控制字符时拒发并在独立三行状态行给出原因；远端退格/回车/Esc 单独放在警示色
  「远端按键」行。提供密码模式：本地 `textPassword` 掩码 + 眼睛切换（仅切显隐保选区），密码草稿与显隐在关闭时
  复位；非密码草稿关闭后下次同模式回填（可点「清空」）。

上传通道与上限：纯可打印 ASCII（含空格与符号）无论长短（不超过 4096 UTF-16 码元总上限）都分段按美式键位 HID
发送，**不覆盖远端剪贴板、不需要剪贴板权限**（若符号不对，检查远端布局和输入法）；非 ASCII 的中文、表情等通过
共享剪贴板交换送出（CF_UNICODETEXT 的 offer，**会替换远端剪贴板**），需要被控端协商 `clipboard` 且本机持有控制权。
不建议用直输发送密码 —— 密码请用「整段输入」的密码模式。

统一串行发送队列：键盘文本、剪贴板粘贴和按键进入同一个有界队列（上限 256 项 / 256 KiB）严格按序出队；剪贴板
粘贴执行「提交 offer → 等约 150 ms 粘贴窗口 → 发一次 Ctrl+V → 80 ms 沉降 → 弹出队首」，后续退格/回车绝不插队
先执行；粘贴等待期间持续读取输入法消息入队。无剪贴板权限或粘贴 3 秒未确认时不发后续按键并显示原因，不死锁。
合并草稿在关闭键盘、取消、切换输入方式、失去控制权、失焦或阻断浮层打开时一律清空不发送；阻断浮层期间拒绝新
文本/按键入队并清空待发队列，所有按键释放穿透门禁。输入条上方状态行实时显示当前模式（直输/整段/密码）、是否将走剪贴板（「覆盖远端剪贴板」警示独立成行不截断）、`can_paste` 剪贴板权限状态、发送队列状态（`keyboard_status_text()`「发送中 N 项」）以及发送失败原因与可重试入口（草稿保留不丢）。底部按钮热区均 ≥48×48dp 且间距 ≥8dp。输入条按 Java 事件唤醒与队列精确截止时间刷新，静止时不做空转重绘。

仅观看时不发送键鼠输入。切换操作方式、打开或关闭操作/快捷键/剪贴板/画笔阻断浮层、点击缩放还原或选择缩放档位、进入子页面、切屏、失焦、失去或暂停控制权、返回、断开与重连时，统一释放本地与已交给发送层的鼠标按钮以及键盘按键。剪贴板展开卡片（Expanded）或画笔阻断浮层显示期间，画布触控、画布鼠标、外接物理键盘、软键盘文本与按键芯片统一由同一门禁暂停（操作/快捷键工具面板打开期间同样暂停画布与物理键盘输入；剪贴板吸底进度胶囊 Capsule 期间不阻断，也不阻止 `restore_input_control` 恢复控制权），释放动作（`down:false`）全部穿透权限、控制权和浮层门禁；浮层关闭后无需重连即可正常轻点。系统 `ACTION_CANCEL` 与 API 33+ `FLAG_CANCELED`（掌触/误触拒绝）一律按取消处理不触发点击：整次取消释放所有触点，单指 `POINTER_UP` 取消只取消该指且不影响其余手指，主指取消同时补齐主指针抬起使本地工具栏计时正常恢复、不误放同时按住的外接鼠标按键；系统标记的掌心触点（`ToolType::Palm`）不进入触控手势。键盘按住期间由共享输入层维持心跳；鼠标按钮不靠心跳超时松开，上述路径均显式发送配对释放。日常释放只暂停本机输入归属，不交出控制令牌，也不改写持久化的「允许控制」偏好。

## 无障碍（TalkBack 语义桥、动作替代与触摸探索隔离）

- **Java 桥与单一 Class 缓存（`A11yOverlayView` / `A11ySnapshotCodec`）**：虚拟视图节点通过挂在 `android.R.id.content` 下的 `A11yOverlayView`（自带 `AccessibilityNodeProvider`，`MATCH_PARENT`、透明、不抢焦点）向系统 TalkBack 暴露，跨语言 JSON 快照由 `A11ySnapshotCodec` 解析。`src/a11y.rs` 的 `A11yBridge` 将 `JClass` 缓存在进程级 `OnceLock`（优先 `activity.getClassLoader()`，找不到时回退到进程内单个缓存的 `InMemoryDexClassLoader` 并持住 loader 引用），保证静态 `isAccessibilityEnabled`/`isTouchExplorationEnabled` 与实例回调落在同一个 `Class` 上；View 实例本身存 `GlobalRef` 字段不存静态。启动首次挂载调用 `attachToContent()` 注册 `AccessibilityManager` 开关与触摸探索监听（失败降级记日志不阻塞 UI），App 销毁 `Drop` 时调 `detach()` 移除监听与视图。动作行从 `pollActions()` 非阻塞排空，经 `a11y_core::parse_action_line` 严格解析帧格式（`c`/`lc`/`f`/`t`/`a`）后才分发。
- **虚拟节点收集与稳定 ID**：`lib.rs` 在 `ui_body` 最前调 `sync_a11y`（先 `controls::begin_a11y_frame` 清空上一帧收集缓冲和点击锁存器），帧末调 `publish_a11y_nodes` 汇总本帧节点。`ui/controls.rs` 的 `annotate` 与 `settings`/`viewer` 共享控件（`submit_row`、`icon_button`、`chip`、`back_button`、`nav_row`、`secondary_row`、`sized_button`、`detail_row`、`segmented`、`menu_row`、`switch_row`、密码眼睛、Viewer 返回/缩放还原/鼠标键/音频徽标/控制胶囊等）统一埋点记录 label、role、`enabled`、`checked`/`selected` 与裁剪后的可见矩形；原生 `FieldOverlay` 可见 `EditText` 字段**不重复生成虚拟节点**（原生 `EditText` 直接暴露给 TalkBack），有专门过滤测试。密码节点强制 `password=true` 且 `text` 置空（编码器 `masked_text` 双保险，测试断言 JSON 不含明文）。`label` 经 `sanitize_a11y_label` 清洗保证不含「按钮」字样，眼睛标签按状态动态用 `a11y_t` 的 `show_password`/`hide_password`。节点 `vid` 由 `VirtualIdAllocator` 从 `egui::Id::value()` 映射为正 `i32` 并碰撞线性探测、跨帧稳定；`bounds` 从 points 乘 `ppp` 加 `A11yOverlayView.getLocationOnScreen` 物理像素原点换算到屏幕物理 px。只有 `isAccessibilityEnabled()` 时才收集推送且用 `nodes_digest` 比较——快照摘要不变不跨 JNI；TalkBack 关闭时若上次推过非空树则推一次空数组清空后静默，不为无障碍做无效空转重绘（开启时每 ≤50ms `request_repaint_after` 轮询动作）。
- **普通点击无假指针（`FAKE_PRIMARY_CLICKED`）**：TalkBack `ACTION_CLICK` 收到后仅查 `a11y_targets` 调 `controls::queue_a11y_click_key(key_hash)` 放进线程本地 `ClickLatch`；同帧控件包装里 `annotate` 单次消费 `ClickLatch.take(id.value())`（要求 `response.enabled()`）后仅设置 `response.flags |= egui::response::Flags::FAKE_PRIMARY_CLICKED`。这是 egui `Response::clicked()` 原生支持的无障碍激活位，因此**所有既有 `response.clicked()` 调用点直接触发与手指/鼠标点击完全相同的内部 handler，同时 `ctx.input` 的 `pointer.button_clicked`/`any_click` 保持 false，绝不注入假 `PointerButton`**；按钮禁用或已离屏（ latch 按活节点清理/帧首清空）不会误触发。测试用真实 egui 帧验证鼠标点击与 `ACTION_CLICK` 调用同一计数 handler、不碰指针状态且只消费一次。非 Viewer 节点的 `LongClick` 映射单击，画面根节点 `Click`/`LongClick` 映射远端左/右键（受控制权门禁）。
- **Custom 13 项与「无障碍动作」面板双保险（单一入口 `run_a11y_custom_action`）**：Viewer 画面根节点（`A11yRole::Image`，标签 `a11y_t.picture_label`）携带按当前能力过滤后的 `custom_actions`：缩放三项（`ZoomIn`/`ZoomOut`/`ZoomReset`）、本地键盘切换（`Keyboard`）和本地视口平移四项（`PanLeft`/`PanRight`/`PanUp`/`PanDown`，仅在画面放大 `is_zoomed` 时可用）属于本地动作；远端输入类（`LeftClick`/`RightClick`/`DoubleClick`/`Escape`/`Tab`）**仅在持有控制权且未屏蔽输入**（`State::Holding`、`granted()`、`!input_blocked()`、`!remote_input_modal_open()`）时才会进入节点的 `custom_actions` 列表，无控制权时既不暴露自定义动作也不执行输入。Viewer HUD 另有可开关的非模态「无障碍动作」面板（`ViewerState.a11y_panel_open`）：开关小胶囊自动避让既有 HUD 区域，`a11y_panel_geometry` 在安全区内按 3 列排布全部 13 个 `CustomAction` 按钮（高 48dp、间距 8dp、关闭按钮 64×48），把开关与面板 `rect` 在 `drive()` 前注册进 `hud.add_capsule` 防触控穿透到远端；无控制权时输入类按钮 disabled 并显示 `control_required_hint` 原因文案（缩放仍可用并提示 `view_only_local_zoom_hint`）。面板按钮 push `CustomAction` 后由 `pages.rs` 统一调 `self.run_a11y_custom_action`，Java 自定义动作 `A11yAction::Custom` 校验可用性后同样调 `self.run_a11y_custom_action`——**两条路径严格同源**：缩放调 `viewport.set_zoom`/`reset`，平移调 `viewport.pan_by`，左/右键经 `ControlChannel::send_actions` 发成对 `Button` 动作（不移动光标），`Escape`/`Tab` 调 `control.tap_key(usage::ESCAPE/TAB)`，`Keyboard` 调与主键盘按钮共用的 `open_remote_keyboard`/`close_remote_keyboard`（从 `pages.rs` 键盘开关两臂原样抽取）。双击先立即发第一对完整 `down+up`，第二对完整 `down+up` 以 **80ms** 延迟放进 `PendingTimedActions`（按到期时刻有序排列）并在到期帧重新校验 `remote_input_ok` 后派发；`release_remote_inputs`（含关会话、切页、进入隔离沿等所有释放路径）与 `Drop` 一律清空队列——由于队列里全是尚未发送的完整成对批次，清空绝不会在远端留下半按住的键。`custom action` 标签通过 `setCustomActionLabels` 下发（`"<action_id>\t<label>"`），每帧比对 `a11y_last_labels_lang`，语言切换后自动用新语言重设全部 13 个自定义动作标签。
- **TalkBack 触摸探索隔离**：「设置 → 扩展」提供「辅助服务触摸探索下允许直接触控远端」开关（`prefs.allow_remote_touch_with_a11y`，**默认 `false` 隔离优先**，持久化入 `anything` 保存链不重连，文案用 `settings_t` 的 `touch_explore_direct_touch`/`touch_explore_isolation_note`）。每帧 `sync_a11y` 计算 `want_isolate = should_isolate_touch(a11y_enabled, touch_exploration_enabled, allow_remote_touch_with_a11y)` 交给 `IsolationTracker.update`：在进入隔离的 `Entered` 沿**立即调用一次 `release_remote_inputs()`**（同时释放本地手势/trackpad/鼠标、清空原始触点队列与 latch 并释放全部远端按住键），只触发一次不随帧重复释放；`Exited` 沿恢复且不自动抢回控制权。隔离状态写入 `android_input::Viewer.touch_isolated`（Android 侧）与 `a11y_touch_isolated`，在 `android_input.rs` 的 `MotionEvent` 分支**最前、`motion()` 之前**用 `motion_should_forward(touch_isolated, is_mouse_source)` 过滤：被隔离的手指触点直接 `return InputStatus::Handled` 消费（不进入 `TouchRouter`/`SourceGate`/远端），而**物理鼠标来源永不隔离**照常转发。
## 统一通知、权限反馈与设备列表状态

- **统一分级通知队列（`src/notices.rs` `NoticeQueue`）**：全局所有错误/警告/提示（权限、麦克风开启、切屏/小窗/摄像头异步失败、拉取剪贴板、列表刷新、输入发送、深链/配置告警等）写入 `ControllerApp.notices`。每条通知有 Info/Warning/Error 分级（默认 TTL 分别 5/8/12 秒，`persistent` 项不过期）、本地化分类短句主文案（`notice_text`）、可选「详情」展开区（原始技术错误链放 `detail` 里默认折叠，不再把英文 anyhow 链直接铺满屏幕）、可选动作按钮（15 种 `NoticeAction` 全部接入 `execute_notice_action` 真实处理，如重试切屏/重试权限/去系统设置/重试拉剪贴板/打开剪贴板卡片/重试列表/重试保存/打开传输/重新登录/申请通知权限）和 ≥48dp 关闭按钮（间距 ≥8dp）。非 Viewer 页画在安全区底部固定浮层、Viewer 内常驻绘制（HUD 自动隐藏后也可见，位置避开控制胶囊、屏幕鼠标键、缩放胶囊与远端输入条）。通知矩形纳入 `Layout.capsules`/`regions()` 防穿透，重绘按下一个 TTL 到期时间或权限轮询间隔精确调度。旧的散落字段 `input_error`/`clipboard_note`/`settings_notice` 已全部删除，`stop_input()` 与页面返回不再把刚产生的错误秒清。
- **存储权限与系统设置往返反馈**：跳系统「所有文件访问」设置页成功/失败写 `StorageSettingsOpened`/`StorageSettingsFailed` 可见通知；等待用户去设置授权期间用 `sync_condition("storage-await-return", ...)` 显示持续提示，回前台轮询发现 `MANAGE_EXTERNAL_STORAGE` 已授予时立即清除等待提示、推 `StorageAccessGranted` 并刷新本地权限状态；未授权返回时清掉等待态并只提示一次（不反复自动跳设置）。任何一次性通知同 key 覆盖不堆叠；会话专属通知打 `session_generation` 标记，结束会话时 `dismiss_session(旧 gen)` 清理，全局通知用 `session_gen=0` 不受误清。
- **配置持久化失败可见警告（`prefs_warning`）**：`save_preferences` 写盘失败时写入 `prefs_warning` 并推持久 Warning 通知（key `"prefs-save"`，`NoticeCode::PrefsSaveFailed`，带「重试」`RetryPrefsSave` 动作，`persistent` 不随 TTL 消失），在所有非登录页与设置各分类可见；下一次 `store.save` 成功后自动清空 `prefs_warning` 并 `dismiss_key("prefs-save")`（内存/无存储目录场景不误报）。
- **设备列表四空态与刷新稳定性**：`classify_device_list_state` 区分 ①首次加载中（Spinner + 加载文案，不冒充空列表）②离线且无缓存（离线说明 + 重试按钮）③请求失败（错误说明 + 重试按钮）④真无设备（列表已成功加载、在线且确实为空时的引导文案）。离线展示缓存列表时显示缓存条数与 `last_synced_at` 上次同步时间。顶栏「刷新」（固定 104×48 含可见文字与图标槽）与「退出」（88×48）按钮间距充足，刷新中转圈在固定槽位内替换内容，**刷新前后两帧按钮矩形坐标完全一致不挤跳**。开始新刷新立即清旧 `list_error` 但保留已展示列表不闪空；`refresh_result` 的通道 `Disconnected`（后台任务异常终止）也会立即结束 `refreshing` 并推 `ListRefreshFailed`（带重试）通知。截断的 `detail_row` 支持点击原地展开完整内容（不只靠鼠标悬停）。

## 剪贴板

剪贴板使用共享剪贴板交换（协商 `clipboard`；文件列表另协商 `clipboard.files` 并受权限约束）：
- **文字**：CF_UNICODETEXT（UTF-16LE、CRLF）。拿到控制权且开启「同步剪贴板」时自动双向同步。手机在前台约每 0.4 秒读一次系统剪贴板；进入会话时的初始内容不会主动覆盖被控端。Android 10 起后台应用读不到剪贴板，在别的应用里复制后要回到本应用才会被感知。
- **图片**：本机提供注册格式 `PNG` 与 `CF_DIB`（id 8）；接收被控端图片优先选 `PNG`，其次 `CF_DIBV5`（17）/ `CF_DIB`（8），解码后编码 PNG 写入手机 `MediaStore.Images`，再以 `content://` Uri 写进系统剪贴板（记录自写入 Uri 防止回环重复同步）。
- **文件列表与剪贴板卡片双模式**：本机剪贴板含本地文件 Uri 时复制到临时缓存并作为 `FileGroupDescriptorW` offer 提供，对端 `ListFiles` 返回条目描述、按分块（`FILE_BLOCK`）应答 `ReadFile`。收到被控端文件列表 offer 时弹出剪贴板卡片（卡片只在有待处理 `files_offer`、下载详情或用户主动打开时出现，不因普通文本通知弹出）。卡片分 `Expanded`（展开面板）与 `Capsule`（吸底进度胶囊）两种模式（`clipboard_card_mode`）：
  - `Expanded` 锚定在安全区内并限制 `max_height`、内容放内部 `ScrollArea`（向上生长不会把顶部按钮推出屏幕）；右上角固定 48dp X 按钮在滚动区之外。offer（含「下载到手机」与明确的「忽略本次 offer」）、下载进度（含「最小化」与「取消下载」）、错误与状态条目分独立区块渲染，所有按钮热区 ≥48dp、间距 ≥8dp。
  - **X 关闭与最小化/忽略分开**：右上角 X 关闭视图并同步清理 `files_offer`（非下载中调 `dismiss_files_offer` 释放对应状态防旧 offer 下次重弹；活动下载不取消、继续在后台跟踪）；「忽略本次 offer」只清理当前 offer；「最小化」把面板收成 `Capsule` 保留 offer/下载详情，不取消下载。下载完成或失败都会推 `ClipboardDownloadDone`（可打开传输页）或 `ClipboardDownloadFailed`（可回到剪贴板卡片查看）通知找回结果。
  - **返回与输入门禁**：`Expanded` 时系统返回先折叠为 `Capsule`（若无需保留内容则关闭），下载不中断；`Capsule` 时返回不再拦截而是交给后续返回动作，绝不卡死循环。`Capsule` 恒不阻断远端触控/键盘（`clipboard_blocks_input()` 为 false），也不阻塞 `restore_input_control`。通知条与剪贴板卡片/Capsule 矩形在 `drive()` 前注册进 `Layout.capsules`（自动进 `regions()`），点击按钮、展开详情或点胶囊本身都绝不会穿透成远端点击。完成后 `Release`，文件名自动去重避免覆盖。

## 声音与麦克风

- **被控声音播放与焦点**：`AudioDevices` 把 `farwing-audio` 播放端点接入 `ControlEndpoints::audio`，共享 `PlaybackOutput` 自动把 `audio_0` 送进播放并做音画同步；支持 0–200% 音量、静音与影院模式（音画同步平滑优先）。`AudioBridge` 的类加载器与 `JClass` 在进程级 `OnceLock` 中缓存为同一实例（不再每次调用新建 `InMemoryDexClassLoader` 导致 `static listener` 分裂），`abandonFocus` 调用 Java `AudioManager.abandonAudioFocus` 真正释放音频焦点。
- **后台声音策略与状态文字**：「声音」页「后台继续播放声音」开关（`preferences.background_audio`，默认 `false` 并持久化）控制退后台策略：默认关闭时，`poll_audio_power` / `WindowFocused(false)` 退后台暂停远端播放（`suspend_playback`）并释放音频焦点，回前台 `WindowFocused(true)` 自动恢复播放（`resume_playback`）并重取焦点（`focus_audio`）；开启时后台继续播放。开关切换立即保存不拆会话。播放状态经 `classify_audio_ui_state` 输出 `AudioUiStatus`（`Muted` 已静音 / `Paused` 已暂停 / `Error` 异常 / `Playing` 播放中 / `Idle` 空闲），静音时明确显示「已静音」不再误报「正在播放」。
- **Viewer 常驻声音与麦克风徽标**：Viewer 常驻显示可点的麦克风与静音状态徽标（麦克风上行中 / 等待开启中 / 已静音，点击分别立即关闭上行或取消等待（复用统一 `handle_mic_enable_click` / 取消挂起权限路径，不绕过权限机）、切换静音或恢复音量）。徽标高 ≥48dp，位于安全区内并自动避开控制胶囊、通知卡片、屏幕鼠标键与缩放胶囊，在 `drive()`/`ui_rects` 前通过 `hud.add_capsule` 加入 `Layout.capsules`/`regions()`，点击不穿透到远端画布，且不随 HUD 自动隐藏而消失。
- **收听被控麦克风**：在「声音」页开关调用 `StreamControlHandle::set_listening`，接收被控端麦克风轨（`audio_1`，由 `PlaybackOutput` 路由进语音播放）。
- **手机麦克风上行（先能力后权限 + 授权后自动开启）**：所有开启入口统一经 `PermissionMachine`（`mic_perm`）处理。先通过 `classify_mic_capability` 检查被控端麦克风编码参数协商/可用性与被控端授予的麦克风能力（`caps::MICROPHONE`）——设备不支持或权限策略未放行时直接给 `MicCapUnsupported`/`MicNoPermission` 琥珀 Warning 通知，**不会先弹系统录音权限框**。能力就绪后才检查 Android `RECORD_AUDIO` 运行时权限：
  - 已授权直接开启；未授权弹出系统权限申请（`requestPermissions` 请求码 7001）并用中性 Info 显示等待状态（`persistent` 不受 TTL 过期）；等待用户授权期间把开启意图记在状态机里，授权后（或从系统设置返回触发 `WindowFocused(true)` 立即检查，平时每 180 ms 按需轮询）**自动完成开启，不需要再点一次开关**。
  - 权限被拒用琥珀 Warning（不用红色错误样式）：可再次申请的给「重试权限/开启」动作；永久拒绝（`rationale=false`）给「去系统设置」动作跳 `Settings.ACTION_APPLICATION_DETAILS_SETTINGS` 本应用设置页，从设置页返回若已授权同样自动开启且只触发一次（未授权返回只提示一次，不反复跳设置）。等待协商或系统对话框超时（10 s 协商上限、2.5 s 无对话框上限）收敛为 `MicNegotiationTimeout` 明确通知并停止空轮询。关闭会话执行 `mic_perm.reset()` 并清理 `"mic-perm"` 通知。

## 多屏、摄像头、显示与拓扑

- **多屏与画中画**：`VideoTrackManager` 管理主画面与画中画两路解码桥，共享主画面接收器与统计计数器。「屏幕/小窗」页列出屏幕与摄像头：主画面切换开启目标屏幕采集、等轨道就绪后换接解码 sink 并请求关键帧，不再观看的旧主屏停止本端采集请求；鼠标绝对坐标立即指向正在看的那块屏。画中画可另选一块屏幕在画面右上方小窗显示，点「屏幕/小窗」里对应项可关闭小窗。
- **摄像头**：列出被控端摄像头并打开画面（`open_camera`），支持调节亮度、对比度等参数（`set_camera_params` / `adjust_camera`）。仅把被控端摄像头作为画面观看，不推送手机摄像头。
- **显示与拓扑**：可设置分辨率或 DPI（协议 `apply_display_change` 不接受分辨率与 DPI 同发，界面分开应用）；不在当前屏幕支持列表里的分辨率可经超级屏拓扑应用。可新建虚拟屏幕、二次确认移除虚拟屏幕、进入超级屏与调整超级屏缩放。

## 文件传输

直接复用当前会话的 `FILE v2` 通道（`StreamControlHandle::file_transfer()` 共享传输实例，不另建连接）：分区浏览本机与远端目录、上传与下载队列（最多 3 个并发任务）、暂停/继续/取消/清除、新建目录、重命名与删除。

文件页绑定当前会话的设备 ID 与会话代次：关闭会话、切换设备、同设备重连或创建新 `FileManager` 时会清空上一会话的远端/本机选择、新建与重命名草稿、重命名目标路径和删除确认状态；同一会话内在观看页与文件页之间往返则保留选择和后台传输。远端切换目录会清掉远端选择、删除确认和表单草稿；重命名目标不再是当前唯一选中的远端路径时表单自动关闭。

删除远端选中项先打开固定位置的模态确认框，显示项目数量、最多 3 个代表文件名（更多时另起固定行显示剩余数量）以及位置固定的「取消」「确认删除」按钮。确认框记录打开时的完整远端路径快照，只删除该快照；远端选择集发生任何增减或同数量换选、远端文件权限失效或满 5 秒未操作都会自动解除。点「取消」、点遮罩、系统返回或页头返回只解除确认框，不执行删除。新增与修改的删除确认文案提供简体中文与英文（取消按钮复用共享 `common.cancel`）。

文件页布局、上传入口与任务交互：

- **响应式双栏 / 三 Tab 布局**：文件页解除 640dp 窄列上限（其他页面仍保持原页宽约束，`page_frame_wide` 仅用于文件页），可用宽度满足 `w >= 840dp` 或 `w >= 720dp 且 w > h` 时进入宽屏 `Dual` 双栏（左右两栏 `left`/`right` 各带自己的路径栏、独立 `ScrollArea` 与行虚拟化；右栏顶部可切「本机 / 任务」），最底部为**横跨两栏的固定任务摘要栏**（高 48dp 不随列表滚动，显示活动/完成/失败汇总和「任务列表」按钮，点击切右栏到任务列表）。窄屏/竖屏（宽 <840 且不满足横屏条件）进入 `Tabs`：顶部「远端 / 本机 / 任务」Tab（高 48dp），Tab 下方是**跨 Tab 常驻信息条**（左显示远端/本机已选数、右显示当前远端目标路径，截断不重叠），切到「本机」或「任务」Tab 也能看到目标路径与已选数。所有布局子矩形由 `files_dual_layout_rects`/`files_tabs_layout_rects` 计算，互不重叠且不超出可用区域。
- **行虚拟化与勾选/点击分离**：列表行用 `show_rows` 虚拟化（固定行高 `FILE_ROW_HEIGHT = 64dp`、行内按钮 48dp 垂直居中，相邻行按钮纵向净距 16dp ≥8dp，`id_salt` 带会话代次与路径防切目录串行，适合数千文件滚动）。行首独立 **48×48dp 勾选框**只翻转选择；点目录名称直接进入目录（远端调进目录并触发 `on_remote_dir_change` 清空旧选择/草稿，本机进本机目录）**绝不翻转勾选**；点文件名称弹出该文件的小菜单（下载/重命名/删除/上传等明确动作按钮，热区 ≥48dp），菜单项与勾选框热区互不重叠。任务行「取消」与「暂停」拉开间距。
- **取消二次确认（5 秒超时）与返回层级**：取消活动/排队任务先弹固定位置二次确认（按钮 Id `file-cancel-task-confirm` / `file-cancel-task-cancel`，热区 ≥48dp），满 5 秒或任务已消失/到终态自动解除且不取消任务；取消确认、文件小菜单、新建/重命名表单与删除确认都纳入 `has_open_layer`/`back_step`，系统返回先关闭最上层弹窗/表单/菜单并清其未提交草稿，再按来源返回，不会直接退出文件页或误触删除/取消。
- **SAF 系统文件选择器为上传主入口（免全文件权限）**：主上传入口「从手机选择文件上传」走 `BridgeActivity` 发起的 SAF `ACTION_OPEN_DOCUMENT`（`allowMultiple=true`、`mimeType="*/*"`，只授权选中的 Uri，**无需 `MANAGE_EXTERNAL_STORAGE`**）。点击前用 `PackageManager.getActivityInfo` 探测 `BridgeActivity` 已声明并走 `activity.getClassLoader()`（`PathClassLoader`）加载同一个 `BridgeActivity` 类调用静态方法，保证选择器实例与 Rust 共用同一个静态结果队列；未声明/未后处理包或启动失败时清异常降级并推可见非红警告通知（`SafPickerUnavailable`），本机目录上传兜底仍可用。
- **暂存安全与清理**：SAF 文件先由 `BridgeActivity` 在工作线程拷入 `<local_root>/.saf-staging/<request_id>/...` 批次目录再结束透明 Activity（防临时 Uri grant 失效；清洗文件名、去重上限与空间检查由 `BridgeActivity`/`saf_plan.rs` 执行）。Rust 每 400ms 节流轮询 `pollResults()` 并经 `saf_plan::parse_picker_result` / `plan_saf_upload` 纯决策：**只有当前 `saf_pending` 存在、会话代次与设备未变、远端目标目录未变、`requestId` 匹配且当前可写远端**才调用 `FileManager::upload_staged_files` 入队；否则一律 `Discard`（绝不上传到错设备/错目录）。清理使用受限删除（`is_safe_batch_cleanup_dir` 与 `discard_staging_batch` 复核规范化后必须是 `.saf-staging` 的直接子目录，越界路径、`..`、`staging_root` 本身一律拒绝删除）：批次目录在无任务引用或全部任务到达非重试终态（完成/跳过/取消）时清理，`Failed` 暂存保留供重试直到移除任务/清除已完成/关会话/`shutdown` 释放引用后清理；启动时 `cleanup_stale_staging_at(now)` 清理超过 24 小时的残留批次。`list_local_dir` 始终过滤 `.saf-staging` 不向用户展示。`upload` 返回 `Option<String>`（任务 key）、`upload_many` 返回 `Vec<String>`，同批任务共享批次引用计数。
- **任务汇总、完成通知与 Viewer 角标**：`FileTaskRow` 直接携带 `state: TaskState` 枚举（界面与逻辑不再比较「失败」中文字符串），`task_summary()` 提供 `active/done/failed/total` 汇总，`drain_finished_events()` 每个终态运行只派发一次事件（重试重置标记）。轮询消费事件把完成/失败推入全局 `NoticeQueue`（`TransferFinished` Info / `TransferFailedNotice` Error，动作均为 `OpenTransferList`；**用户主动取消不报失败**），点击通知 `OpenTransferList` 或 Viewer 活动传输角标调用 `open_files_tasks_tab()` 跳到文件页任务列表（不中断会话）。Viewer 在有活动传输时显示常驻「传输中」角标（热区 ≥48dp），在 `drive()`/`ui_rects` 前通过 `hud.add_capsule` 加入 `Layout.capsules`/`regions()` 防穿透并自动避开控制胶囊、音频徽标、通知卡片、鼠标键与缩放胶囊。
- **本机浏览与进阶全文件权限**：默认在本机根目录 `local_root` 下免全文件权限浏览与上传，也可把本地文件导出到系统 `Download` 目录。`MANAGE_EXTERNAL_STORAGE` 开关移在「进阶：浏览整机公共存储」次级区域，仅当用户要浏览本机根目录以外的整机公共存储时开启；权限状态每秒自动刷新，从系统设置返回后自动生效（存储权限设置往返的等待提示与结果走全局通知队列）。后台传输由 `FileManager` 监督运行，切离文件页或返回观看页不会停止；若使用会话离开后台传输确认，退出会话会按选择取消或保留后台传输。

### 文件传输前台服务（FGS）与通知权限降级

传输期间通过 `TransferService`（Manifest `foregroundServiceType="dataSync"`、`START_NOT_STICKY`、处理 `onTimeout`）维持 `dataSync` 前台服务与进度通知（`src/transfer_fg.rs` 的 `TransferFgController` 纯状态机 + JNI 调度）：

- **启动/更新/停止时机**：有活动传输任务时维持服务；**新起 FGS `start` 只在 App 位于前台（`in_foreground`，随窗口焦点维护）发起**，避免触发 Android 12+ 后台启动前台服务限制（已在运行的服务退后台后仍可按节流更新）。`ProgressThrottle` 按 1 秒节流普通进度更新，任务数量变化等关键节点强制立即更新。没有活动任务、结束会话（`close_session`）或应用销毁（`Drop`）时执行 `stop`（幂等，不重复发送停止）。通知标题、正文与渠道名（`TransferService.setChannelName`）全部由 Rust 侧当前语言文案经 JNI 传入，小图标用 `yonder_mark`。
- **5.5 小时主动预算保护**：`FgBudget` 连续运行预算设为 5.5 小时（低于系统 `dataSync` 6 小时硬超时）。到期且仍有任务时主动停止前台服务并做 latch 防后台反复重启（回到前台后重置新预算窗口），同时推 `TransferTimeoutWarning` 警告通知（带「查看传输」动作 `OpenTransferList`），不丢传输任务本身。
- **失败与 `POST_NOTIFICATIONS` 拒绝不阻塞传输**：`TransferService.start/update` 返回 `false`（系统拒绝、后台限制、权限异常等）或 JNI 异常时，**绝不暂停或取消 `FileManager` 传输任务**，只把服务状态置为不可用并推 `TransferFgUnavailable` 持续条件警告（key `"fg-unavailable"`，服务恢复正常或任务结束后自动清除）。API 33+ 未授予 `POST_NOTIFICATIONS` 时也可在前台启动服务（抽屉里不显示通知但任务管理器仍可见运行中服务），只额外给一次可选 Info 提示（`NotificationPermOptional`，key `"notification-perm-optional"`，带「允许通知」`RequestNotifications` 动作申请权限，本会话同状态不反复弹），用户拒绝授权通知权限同样不影响传输与前台服务运行。

## 协作标注与画面工具

- **画笔标注**：走共享 `StreamControlHandle` 的 `annotation` 状态机（被控端 HELLO 声明 `annotation` 且会话就绪时可用），支持画笔、直线、方框、椭圆、橡皮、颜色/粗细、撤销/重做/清空。开启时共享层挂起键鼠控制；画布用 `Order::Foreground` 的 `egui::Area` 盖在画面上截获触控（按层序放过下方背景层、排除同层工具栏窗口），退出标注后待 `toggling` 结束时恢复键鼠控制。
- **内置画面工具**（纯本机显示层处理，不发送额外协议帧）：锐化（3×3 卷积）、色彩滤镜（标准/鲜艳/夜间/黑白/暖色）、准星与三分网格。锐化和滤镜在纹理上传前作用于像素，准星和网格直接叠加绘制。
## 主机测试

在仓库根目录运行 `cargo test --locked --manifest-path android/native/Cargo.toml --features host-preview --lib`。
使用 Rust stable、系统 C/C++ 构建工具和 NASM（x86-64）；Linux 还需 `pkg-config`、Wayland 与 xkbcommon 开发包。
测试不需要 Android SDK、图形会话或账号（`farwing-audio` 仅在 Android target 下链接，宿主测试使用跨平台音频镜像层）；共享主控的回环覆盖（HELLO、单屏捕获和取权）在 client-core 的测试里。

## 工具链

- Android SDK：`D:\programming\androidSDK`（Platform 35 和带 D8 的 Build Tools；构建脚本将输入法编辑框与音频桥 Java 类编进 DEX，无需 Gradle）
- NDK：`D:\programming\androidSDK\ndk\27.0.12077973`
- Android SDK CMake（含 `cmake.exe` 与 `ninja.exe`，如 `cmake/3.31.5`）：`farwing-audio` 的 libopus 与 C++ NetEQ 需要 CMake 和 Ninja 在 `PATH`
- JDK 21；构建 x86_64 目标还需要 NASM
- cargo-apk 0.10
- Rust targets：`aarch64-linux-android`、`armv7-linux-androideabi`、`x86_64-linux-android`

## 构建

```powershell
$env:ANDROID_HOME = 'D:\programming\androidSDK'
$env:ANDROID_NDK_HOME = 'D:\programming\androidSDK\ndk\27.0.12077973'
# 把本机实际安装的 SDK CMake 目录加入 PATH（提供 cmake 与 ninja 给 opusic-sys）
$env:PATH = "$env:ANDROID_HOME\cmake\3.31.5\bin;" + $env:PATH
$env:ANDROID_PLATFORM = 'android-28'
$env:ANDROID_STL = 'c++_static'
Set-Location android/native
cargo apk build --lib --target aarch64-linux-android
```

`cargo-apk`（经 `ndk-build`）会配置 NDK 链接器和 `CC`/`CFLAGS`/`CXX`/`CXXFLAGS`。不要绕过 `cargo apk` 裸跑 `cargo build --target aarch64-linux-android` 而不设置 NDK `CC`/`CXX`，否则 C++ 构建脚本会误用桌面 `clang++` 而找不到 Android sysroot 头文件。

默认 `build_targets` 为 `aarch64-linux-android`（真机 ARM64 64 位新设备），裸跑 `cargo apk build --lib` 即构建该目标；也可显式 `--target armv7-linux-androideabi` 构建 `armeabi-v7a`（32 位 ARM 老设备）。默认输出 `target/debug/apk/Yonder.apk`（debug 模式签名使用本机 debug keystore）。单独指定目标或安装运行到手机：

```powershell
cargo apk build --lib --target aarch64-linux-android
cargo apk build --lib --target armv7-linux-androideabi
cargo apk run --lib --target aarch64-linux-android
```

上游 `farwing-av1` 内核的 x86_64 AV1 汇编符号（如 `dav1d_mc_subpel_filters`）以非 PIC 重定位链接进共享库，链接器报 `recompile with -fPIC`，因此未将 `x86_64-linux-android` 放入默认 `build_targets`；上游修复该汇编的 PIC 属性之前 x86_64 模拟器包不可直接构建。CI `android-arm64` 只构建 `aarch64-linux-android` 做交叉编译门控，正式 Release 流水线则直接产出下面的 arm64 与 arm32 APK。

### 正式签名 release APK 与自动发版

正式版 APK 按 ARM 位数拆成两个独立的单架构包（**不混打成 fat 包**，各自只含一个架构的 `.so`）：

| Release 附件名 | Android ABI | Rust target | 适用设备 |
| --- | --- | --- | --- |
| `Yonder-vX.Y.Z-android-arm64.apk` | `arm64-v8a` | `aarch64-linux-android` | 64 位 ARM 新手机/平板 |
| `Yonder-vX.Y.Z-android-arm32.apk` | `armeabi-v7a` | `armv7-linux-androideabi` | 32 位 ARM 老设备 |

两个包均为 `--release` 优化构建（`CARGO_PROFILE_RELEASE_STRIP=debuginfo` 剥离 DWARF 调试信息），且绝不启用 `local-test-tls`。构建脚本 [scripts/ci/build_android_apks.py](../scripts/ci/build_android_apks.py) 在每编完一个架构后立即另存产物（避免 cargo-apk 共用的 `release/apk/Yonder.apk` 被下一次覆盖），并用 `zipfile` 强制校验包内 `.so` 只属于目标 ABI（混入其它架构即失败）；同时设置 `CARGO_NET_LOCKED=true` 等效锁死 `Cargo.lock`（`cargo-apk` 0.10 CLI 本身不接受 `--locked` 参数）。

本地手动构建两个正式签名 release APK（在仓库根目录执行，需先设好 `ANDROID_HOME` 与 `ANDROID_NDK_HOME`）：

```powershell
# 方式一：直接给本机 keystore 文件路径与密码（cargo-apk 原生环境变量）
$env:CARGO_APK_RELEASE_KEYSTORE = "D:\Android\yonder-release-keys\yonder-release.keystore"
$env:CARGO_APK_RELEASE_KEYSTORE_PASSWORD = "<keystore 密码>"
python scripts/ci/build_android_apks.py
# 可选 --only arm64 或 --only arm32 只出其中一个；默认输出到 target/dist/
```

自动发版由 `.cnb.yml` 的 `v*` `tag_push` `release` 流水线完成：「build android apks」阶段通过 [scripts/ci/build_android_apks_linux_ci.sh](../scripts/ci/build_android_apks_linux_ci.sh) 在 CNB Linux runner 安装 JDK 17、Android SDK 35 / build-tools 35.0.0 / NDK 27.0.12077973 和 cargo-apk 0.10.0，并通过 stage 级 `imports` 从密钥仓库文件 `https://cnb.cool/ChenXu233/secrets/-/blob/main/yonder-android-signing.yml` 读取 `ANDROID_KEYSTORE_BASE64`（keystore 的 base64）与 `ANDROID_KEYSTORE_PASSWORD`（构建脚本解到临时文件，退出即删）。`package_release.sh` 把两个 APK 复制进 Release 附件并写入 `SHA256SUMS.txt`，CNB 附件上传包含 `release-assets/*.apk`。

正式签名证书 SHA-256 指纹（公开校验信息，用于核对安装包确实由正式私钥签名）：`72:9E:63:97:4C:F1:A8:DD:C1:CD:C2:C4:37:C3:F5:C5:4C:91:C1:CF:A3:64:8A:32:6C:13:16:F2:92:FF:51:C9`（验证命令 `apksigner verify --print-certs <apk>`）。注意：早期开发测试包使用本机 debug keystore 签名，与本正式签名不同，首次换正式版需先卸载旧测试版；此后正式版之间可直接覆盖升级。keystore 本地备份与密码说明保存在构建机 `D:\Android\yonder-release-keys\`（仓库外，不入库）。
应用名、包名和链接入口由 [cargo-apk 元数据](native/Cargo.toml) 定义。Rust crate 为 `farwing-android`，
原始 `cargo apk` 产物以 `NativeActivity` 加载 `libfarwing_android.so`；[构建脚本](native/build.rs) 将 `native/java/` 下全部 Java 源（`YonderActivity`、`BackBridge`、`FieldOverlay`、`InsetsBridge`、`BridgeActivity`、`TransferService`、`A11yOverlayView`/`A11ySnapshotCodec`、`RemoteEditor`、`UiStrings`、`AudioBridge` 等）经 `javac` 与 D8 编译合并为 `classes.dex` 嵌入原生库。打包后处理（开发包 `scripts/ci/android_manifest.py`，正式包 `scripts/ci/build_android_apks.py`）再把 `classes.dex` 注入 APK 根目录、把主 Activity 改写为 `cool.cnb.yonder.YonderActivity`（`YonderTheme`、`singleTask`、完整 `configChanges`）并断言 `classes.dex` 含全部声明组件后重签。安装包中 Android 框架用应用 `PathClassLoader` 从根 `classes.dex` 实例化 `YonderActivity`；Rust 侧桥接类通过以 `activity.getClassLoader()` 为 parent 的 `InMemoryDexClassLoader` 加载（ART 父优先委托在根 `classes.dex` 存在时直接复用同一 `Class` 对象，避免静态字段分裂），并缓存 `Global<JClass>` 复用。启动图标沿用 [Yonder 矢量图形](../assets/brand/yonder-mark.svg)。

设备种子由 Android Keystore 加密保存；`identity.json` 只保留 `keyring: true` 和设备元数据。`SavedIdentity` 发现 `keyring: true` 对应的 `device-key` 缺失或读取/解密失败时，自动重新生成 `DeviceKey` 写入 Keystore、清除旧 `device_id` 与服务端绑定并重新 `DEVICE_INIT` 注册，旧 token 一并作废，不会永久卡在英文密钥报错；自动重建写入仍失败才回退应用私有文件，并在登录页显示「本机安全存储不可用，密钥或登录凭据已降级保存在应用私有文件中」告警。Keystore 读 token 失败或空 token 被视为无效会话：立即清掉整个 `session` 并同步落盘，不会带着坏 token 每启动必报错。清单后处理同时强制 `android:allowBackup=false` 并断言，换机备份不会把缺少 Keystore 私钥的 `identity.json` 恢复到新设备。

## 自签名证书与指纹固定

正式包支持用户显式核对的自签名/私有 CA 证书固定（不需要也不允许为正式包开启 `local-test-tls`）：

- **入口与探测**：登录页「服务器证书与指纹」打开证书面板，可「探测证书」/「重新核对」。面板显示规范化 `https://` 来源、冒号分隔的完整 SHA-256 指纹、Subject（颁发给）、Issuer（颁发者）、UTC 有效期、证书是否过期/尚未生效，以及是否受内置 Mozilla 根证书信任（与 `ServerConfig` 实际信任的根一致）。
- **显式确认才保存 pin**：只有用户点击「信任此服务器证书」后，才把 `规范化 origin -> 小写 SHA-256 hex` 保存进 `Preferences` 的 `certificate_pins` 并落盘（支持输入带冒号/空格的指纹归一化核对）；绝不静默信任陌生证书。可随时「移除本机指纹信任」。
- **握手前拦截与变更告警**：`server_config()` 按规范化 origin 把已保存 pin 传入 `ServerConfig::new`；登录和恢复前还会先做 pin 预检——pin 不匹配在 TLS 握手阶段即失败，**不会发出密码或 token 的 HTTP 请求**。首次遇到不受信任证书或已信任 pin 与现网证书不一致时，错误分类显示指纹核对卡片（区分 `TlsUntrusted` 与 `PinChanged`，附当前证书详情与期望指纹），提示「服务器证书已变更，请重新核对指纹；确认前不会发送密码」，用户点「更新信任的证书」显式确认后才替换 pin。超时与网络不可达与证书问题分开提示。

## 本地 server 联调

本地 server 默认使用自签证书；正式自签部署请直接用上一节的指纹核对与固定，无需开启 `local-test-tls`。仅本机回环联调快捷测试时可启用 `local-test-tls`，并反代设备的 8443 到本机：

```powershell
adb reverse tcp:8443 tcp:8443
cargo apk build --lib --target aarch64-linux-android --features local-test-tls
```

服务器地址填 `https://127.0.0.1:8443`。`local-test-tls` 只为回环地址自动探测并临时信任联调服务器的证书指纹，不能证明服务端身份；发布 APK 不得启用。

## 链接（deep link）

观看设置页复制的 `yonder://` 链接可存成快捷方式或发给别人。Yonder 也能打开已有的 `farwing://` 链接。

```
yonder://watch/<device-id>?quality=custom&fps=30&weak=frame&cursor=1&bitrate=20
```

- `quality`：`auto` / `low` / `standard` / `high` / `ultra` / `lossless` / `custom`（也接受「自动」「流畅」「高清」「超清」「原画」「无损」「自定义」）；
  `lossless` 请求无损档位并自动开启本机 4:4:4 软解许可与 `chroma444`
- `fps`：`0`（或不写）表示跟随屏幕刷新率，最高 240。存储值是 0，发给被控端时换成
  协议上限（被控端按所编码显示器的刷新率收窄）
- `weak`：`frame`（优先降帧率）或 `bitrate`（优先降码率）
- `cursor`：`1` / `0`
- `bitrate`：1–500（Mbps），给出即表示 `custom` 档；单独写 `quality=custom` 而不给
  码率时按被控端接受的最小值 1 Mbps 存

`yonder://<device-id>` 打开设备页，`yonder://watch/<device-id>` 进入观看。链接里未指定的流参数保留本机已存偏好（不覆盖成默认画质），无法执行的取值（超范围码率、未知档位）会被拒绝并说明原因，新增字段在旧版本上被忽略。

单实例与路由规则：

- 主 Activity 声明 `launchMode="singleTask"`：应用在后台或已打开时点链接经 `YonderActivity.onNewIntent` 投递到**同一个实例**的事件队列，不会叠开第二个 Activity/会话。冷启动的 `getIntent()` 只在启动时读取一次；运行期 `poll()` 通过 `intent::poll_deep_links` 排空队列，统一进入 `route_deep_link` → `intent::decide_deep_link` 纯函数决策。
- **不静默取权**：来自外部链接的 `watch` 一律 `want_control=false`（只建立观看连接，绝不因链接参数或状态自动升级为控制）。`SameSession`（目标就是当前会话设备）绝不重连、不拆会话、不把仅观看升级为控制，仅应用链接里显式给出的流参数。
- **延迟补执行**：设备列表尚未完成首次加载（用显式 `devices_loaded_once` 判断，空设备账号也算已加载）或 presence 离线时，待处理的观看链接完整保留原始 URL（含画质/帧率/码率参数）在 `pending_link` 中，**只在首次列表加载完成或 presence 由离线恢复在线的边沿重试一次**，不每帧轮询重跑。
- **切换确认**：目标观看链接指向与当前活动会话**不同**的设备时（`ConfirmSwitch`）弹出确认框，说明切换将结束当前会话连接；按返回/Esc/点遮罩（`BackAction::CloseDeepLinkConfirm`）只关确认框，不断开当前会话也不取消文件传输；明确确认「切换连接」后才切换到目标设备观看。
- **错误隔离**：格式错误（`Malformed`）或列表加载后找不到目标设备（`DeviceNotFound`）只写入独立的 `link_error` 浮层（说明具体原因，关闭或登出即清），**绝不写进 `login_error` 冒充登录错误，也不修改全局默认画质设置**。

## 协议用法

- 通道：`HELLO` 与 `INPUT` 走 `farwing.control.v2` 协商的 FCT；`ControlTurn` 请求、`PERMISSIONS` 与 `PARTICIPANTS`
  都在 `farwing.session.v2` 上收发。
- 这些都是共享主控（[client-core 的 controller](../crates/client-core/src/session/controller/mod.rs)）的实现：
  手机提供解码器、音频播放与麦克风、触摸键鼠、剪贴板和本端能力回调（`AndroidLocal`）端点。
  HELLO 声明 `clipboard`（开启文件列表开关时附 `clipboard.files`）、`display.config`、`display.virtual` 和 `files`：
  后三项对应显示设置/虚拟屏拓扑和会话内文件传输。
- 取权之后才开始发 `INPUT`（被控端会丢弃非持有者的输入，但手机没必要对空气说话）。

## 传输与解码

Android 使用 [client-core](../crates/client-core/src/lib.rs) 的共享主控：`ControllerConnection` 建立会话
（一条 `SignalSession`、`ConnectionPeer` 和 `SessionPeer`），由它协商 HELLO、请求屏幕捕获、下发画质
设置并投递输入；[平台接入](native/src/net/rtc.rs)只实现 `ConnectionPeer` 的静态钩子。解码器声明由
[capabilities.rs](native/src/capabilities.rs) 按 `MediaCodecList` 实际探测结果组装：H.264 4:2:0 8-bit 始终声明，H.265 / AV1
在 MediaCodec 报告能解码当前画面尺寸时声明（硬件优先、软件兜底），HEVC Main10 10-bit 硬解在探测到硬件 Main10 且开启 10-bit 开关时声明，
H.264 4:4:4 软解在开启 4:4:4 软解开关时声明；再按会话编码偏好过滤。HDR 显示能力读取屏幕 `HdrCapabilities`（HDR10/HLG）。
初始视频轨由 `VideoTrackManager` 接管解码桥，再把它 `initial_frame_sink()` 传给 `start_video`（保留转发启动、音频启动与关键帧请求）；
之后切屏与画中画通过 `peer.video_tracks()` 订阅各自 `track_index` 并在同一管理器内挂接 sink。10-bit HEVC 由 MediaCodec 以 P010 输出，
在色彩转换时按 BT.2020 / PQ / HLG 映射到屏幕 RGB。

H.264 的参数集取自 SDP；H.265 的 VPS/SPS/PPS 与 AV1 的 sequence header 从首个关键帧里取
（共享的 `extract_parameter_sets`），经 `BUFFER_FLAG_CODEC_CONFIG` 交给 MediaCodec。没有指定编解码器时
（默认）由被控端在双方都能解码的格式里挑。

[Android 接收器](native/src/video_receive.rs)把完整视频帧交给有界解码队列，向共享接收器回报提交结果。
队列溢出或输入过大时等待关键帧恢复。MediaCodec 已解码的画面只保留最新一帧，
直接转换到纹理缓冲并唤醒界面；接收、解码、显示和丢帧统计每秒上报。

Android 本地保留 Keystore、安装身份和首次注册（共享注册器要求 `NativeIdentity` 存储），
以及 MediaCodec 编解码、音频播放/采集、触摸键鼠、剪贴板与文件 SAF/MediaStore 适配。应用不申请网络状态权限，重连由共享驱动按 ICE 和信令状态处理。

左上角的 `P2P` / `TURN` 来自实际选中的 ICE 路径。`RTT` 是该路径的网络往返时间；「显示」为每秒提交的画面数，
静止桌面可低于协商帧率。「本机」是组帧完成到提交纹理的耗时中位数，不含网络、远端采集编码及最终屏幕呈现，
不能当作整条链路的输入延迟。读数缺失显示 `—`。

`adb logcat -s Yonder:I` 中，`MediaCodec ... decoder` 给出解码器名称与 MIME；`video local p50` 给出
中位帧的排队（`queue`）、解码器提交至输出（`codec`）、转色（`color`）和等待界面提交（`ui`）耗时。
如果 RTT 低但本机耗时高，先用相同场景对比流畅档、30 FPS 和真机，按分段读数定位。
