# Android 交互与人体工程学改造 WBS

> **状态**：现行
> **日期**：2026-12-23
> **读者**：参与 Android 改造的所有 AI agent 与贡献者
> **文档职责**：本文件是 Android 交互与人体工程学改造**任务拆解、依赖顺序与认领状态的唯一出处**。设计规则与阈值唯一出处是 [Android 主控的接入与验收](android-controller-plan.md)；当前 HEAD 的用户可见行为与构建/测试命令唯一出处是 [android/README.md](../../android/README.md)。本文不复制大段规则或命令。

## 1. 给新进来的 agent：60 秒读懂现状与约束

- **架构事实**：Android 只有主控，宿主是 `NativeActivity`（非 Compose/XML/Kotlin），Rust `eframe/egui` 在 OpenGL Surface 上自绘全部本地 UI；Java 只有少量桥接类，由 `build.rs` 用 `javac + D8` 编成 DEX 嵌入 `.so` 运行时加载。本地输入框走 `FieldIme`（2×2px 透明 `EditText`），远端打字走 `RemoteEditor`（`Dialog`）。
- **当前进度**：`W-01`/`W-06`（`b9e8bc12` 及后续测试稳定化提交）、`W-02`（`791f0ec8`）与 `W-04`（`f15ef8fa`、`d4d962a4`）已完成并标 `已完成`；`W-03`（`04f7371d`）、`W-05`（`f15ef8fa`）与 `W-08`（`30aab043`）代码已提交并通过宿主与 arm64 验证，因最低验证层要求 ARM 真机而标 `阻塞`（外部设备条件）。维护者已决定采用**免 PR、按类别分批 commit、全部完成后 fast-forward 合回本地 `main`** 的个人开发流程；所有实现提交都在同一批历史中保留独立类别与可撤销性，最终统一进入本地 `main`。
- **代码归属**：默认只改 `android/`（Android 主控归本仓库核心代码）。`crates/client-core`、`crates/net`、协议和 `vendor/` 归上游，默认不改；计划需要的 `probe_certificate`、`ServerConfig` pin、`restore_input_control()`、`ServerApi::logout()` 都是现成公共 API，可直接在 `android/` 调用。确需改共享层时按 [改动归属](../distro/ownership.md) §1 先拆干净的上游 PR 并先征得维护者同意，不在本地另起语义分叉。
- **验证红线**：
  1. 宿主机 `host-preview` 测试**不编译 `.java` 文件**。凡改动 Java 或 `build.rs` 的 WBS 项，必须额外执行 `android/README.md` 构建节的 arm64 `cargo apk` 交叉构建，不能拿宿主测试绿了就交付。
  2. x86_64 模拟器包受 AV1 汇编非 PIC 限制打不了（见 `android/README.md` 构建节）。真机验收使用 ARM 手机/平板；没有连真机时只能把结果标到“宿主测试 + arm64 构建通过”，真机项如实写未验证。
  3. 测试覆盖真实行为，不写只断言“某函数被调用/字符串存在”的空测试。测试回归用例通过宿主测试命令运行（命令查 `android/README.md` 主机测试节，不在本文复制）。
- **提交与补丁登记顺序**：按 `ownership.md` §5 执行。`scripts/ci/patches.py` 的 `check_sources` 要求 `[[patch]].paths` 中的每个文件都出现在该条 `source_commits` 的实际改动里——**因此提交前先写代码并用 `Patch-ID` trailer 关联，等提交进入 `source_commits` 后再把新路径补进 `paths`**，绝不能把未提交的新文件路径提前塞进已有补丁的 `paths`。本文自身刻意未塞进 `YD-006` 的 `paths`（尚未有对应提交），后续提交文档/代码时按上述顺序登记。
- **文案与文档同步**：新增用户可见文案同时提供简体中文和英文，业务判断用枚举/reason 不解析翻译文本。实现任一批次时在同一分类提交批次更新 `android/README.md` 使其描述当前代码行为（不保留新旧对照的历史段落），并同步 WBS 表状态与 `android-controller-plan.md` 顶部交互改造状态。WBS/登记表引用代码提交 SHA 时，遵循“先有代码提交、后写 SHA”的顺序，可在紧随其后的文档/登记提交中写入，不写自引用 SHA。

## 2. 已确认的产品决策（实施时不再重新争论）

| 主题 | 已确认的决策 | 详细规则位置 |
| --- | --- | --- |
| 软件触控板单指规则 | 对齐 Windows/Mac 物理触控板：无位移松开=左键单击（抬起即发不等双击窗口）；直接滑=只移光标；快速双击第二下保持并移动=左键按住拖（不带拖移锁定，松开即停）；**长按默认不触发任何鼠标键动作** | [软件触控板手势规范](android-controller-plan.md#软件触控板手势规范) |
| 软件触控板双指规则 | 双指轻点右键**零延迟**且与抬指顺序无关；取消与右键冲突的双指双击 2.5× 缩放手势；2.5× 放大用已有的面板“全图 / 2.5× / 4×”按钮与缩放还原胶囊；三指轻点默认用于呼出/收起远端输入键盘；滚动提供“自然滚动（Mac 风格）”开关（默认 Windows 方向，可切 Mac 方向） | 同上 |
| 本地文本输入框 | 采用**原生可见 `EditText` 覆盖在 egui 卡片输入框位置**（纯 Java View，不引 Gradle/Kotlin/Compose）；文本与选区主权归原生 `EditText`；开启系统 Autofill 与原生选择/复制粘贴工具栏；单 IMM 控制通道 | [本地文本输入规范](android-controller-plan.md#本地文本输入规范) |
| 普通登录与 TOTP | 服务端 `totp_required` 只管管理后台 `/api/v2/admin/*`（`AdminAuth`），普通登录与设备列表走 `AccountAuth` 不要求 TOTP，**登录页不做普通 TOTP 输入框** | [登录与凭据规范](android-controller-plan.md#登录与凭据规范) |
| 返回与断开保护 | 接入 `OnBackInvokedCallback`（API 33+）+ 统一 `compute_back` 优先级；HUD 隐藏时按返回唤出工具栏而非断开；离开会话/中断活动文件传输须明确或确认 | [系统返回与导航规范](android-controller-plan.md#系统返回与导航规范) |

## 3. 认领与状态规则

- 状态只允许：`未开始`、`进行中`、`阻塞`、`已完成`。
  - `进行中`：备注写当前工作分支/批次名与执行范围；同一编号同时只允许一个执行者，认领时立即更新本表。
  - `阻塞`：备注写清具体缺什么外部条件（例如“缺 Android 15 真机验证窗口”），不拿内部代码小问题挂阻塞。
  - `已完成`：代码已分类提交，且主表“最低验证层”列中的全部条件均已实际通过（含“真机”的项目须执行真机验收）；备注填实现提交 SHA（fast-forward 进入本地 `main` 后 SHA 不变）与验证证据。
  - 代码与宿主/arm64（适用时）验证已通过、仅因无连接 ARM 真机而未执行最低验证层中真机部分的项，状态填 `阻塞`（外部设备条件），备注写明已通过层级、实现提交 SHA 和所缺真机型号/场景；代码照常进入分类提交并最终合入本地 `main`，但绝不可写成真机已通过。
- **并行与热文件协调**：表内“前置依赖”为硬依赖（前置项代码未完成并验证不可开工；前置代码已提交并验证即可推进，不等人工 PR）；并行项改同一热文件时必须按函数边界隔离，或先后提交再推进，不要并行大改同一函数：
  - `lib.rs` 是最高冲突文件：`W-03`、`W-04`、`W-10`、`W-11` 都涉及它，排先后或严格按函数边界拆；
  - `pages.rs` 热点：`W-01`、`W-08`、`W-12`；`gesture.rs` 热点：`W-01` 与 `W-07`（故 `W-07` 依赖 `W-01` 且拆新模块）；`android/native/Cargo.toml` 与打包脚本：`W-09`、`W-10`。

## 4. WBS 主表（14 个工作包）

未认领工作包的初始状态为 `未开始`。工作包按逻辑类别组织为少量 commit（不拆 PR）；同类别多个 commit 保持可编译并使用 `Patch-ID` trailer，全部完成后 fast-forward 进入本地 `main`。含真机最低验证层的项目在代码与宿主/arm64 验证通过但未获得真机时按第 3 节标 `阻塞`（外部设备条件），代码层绝不用此状态逃避内部缺陷。

### 阶段 1：P0 止血、返回与登录/文件安全（优先级最高）

| 编号 | 任务与改动要点 | 主要模块（热文件） | 前置依赖 | 验收标准（可判） | 最低验证层 | 状态 | 备注 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| W-01 | 触控板长按左键止血与释放账本统一：删除 Trackpad `tick` 长按发 `LEFT_DOWN`；Trackpad 未移动时不强发 `Move(self.cursor)`（修首点瞬移屏幕中心）；`can_tap` 检查第 1 指已移动；拆黑边 `off_picture` 与 `spent` 使黑边滑不发远端 `Move`；建统一 `release_remote_inputs()`，剪贴板浮层进出、缩放还原、模式切换、`set_holding` 不再丢释放；释放 `down:false` 穿透门禁 | `gesture.rs`、`viewer.rs`、`pages.rs`、`control.rs` | 无 | 长按/滑后停住无远端 Button；首点不瞬移；随机打断 fuzz 后远端 `remote_held` 为 0 且无残留触点；改写旧长按断言测试通过 | 宿主测试 + arm64 构建 | 已完成 | `b9e8bc12a78bb5e629d98e5b91b60a80d0d96dcc`；宿主 286 项 + arm64 `cargo apk` 通过（待最终 FF 到本地 `main`，SHA 不变） |
| W-02 | 系统取消与指针残留修复：`android_input.rs` 读 `event.flags().0 & 0x20` 按取消处理；修 `TouchPhase::Cancelled` 后 egui 主指针 `down` 残留导致 `any_down()` 常真；剪贴板/操作面板期间外接键盘与触控同步受门禁 | `android_input.rs`、`viewer.rs`、`lib.rs`、`pages.rs`（与 W-01 协调 `pages.rs`） | W-01 | `CANCEL` 与 `FLAG_CANCELED` 序列后无点击且 `pointer.any_down()==false`；浮层打开时外接键盘也不发远端（释放除外） | 宿主测试 + arm64 构建 | 已完成 | `791f0ec8d08cb0a6fe1910833687aa6d50aeb5bd`；宿主 298 项 + arm64 `cargo apk` 通过（待最终 FF 到本地 `main`，SHA 不变） |
| W-03 | 统一返回状态机与预测性返回：抽纯函数 `compute_back -> BackAction`；接入 Java `OnBackInvokedCallback`（API 33+，按需覆盖层优先级）及 Android ≤12 根页显式退后台/Unhandled；修 `poll_input` 与 Back 同帧双消费；HUD 隐藏按返回改为唤出 HUD；去非文本 `memory.focused()` 吞返回；统一 header/工具列/系统返回层级；有活动文件任务时离开会话弹确认；断开进显式入口 | `lib.rs`（热）、`viewer.rs`、新增 Java Back 桥、`build.rs` | 无（建议与 W-04 先后合入避免 `lib.rs` 冲突） | Back 优先级纯函数矩阵测试全过；根页可退后台；预测性返回中途取消不断会话；arm64 交叉构建确认 Java/D8 通过 | 宿主测试 + arm64 构建 + ARM 真机（Android 12 与 13+） | 阻塞 | 代码提交 `04f7371da173b5f416944ba91acb0b17f1ceb825`（`Patch-ID: YD-008`，含 `src/back.rs` 纯函数 `compute_back` 24 分支优先级、预测性返回 `BackPreview`、`java/BackBridge.java` API 33/34 高版本隔离回调、Viewer 返回不直接断开会话、活动文件传输三按钮离开确认、根页 `moveTaskToBack`、设置草稿按 Id 强制提交）；已通过宿主测试 387 项全过（另连续 60 轮全量并行压测零失败）、默认与 `ui-preview` `cargo check --locked`、arm64 `cargo apk`（未开 `local-test-tls`）+ `android_manifest.py` dev 后处理（`javac`/D8 含 `BackBridge` 描述符、`zipalign`/`apksigner`）与 rustfmt；外部条件：缺 Android 12 与 Android 13/14+ ARM 真机实测预测性返回中途取消、手势与按键返回优先级、输入法/弹窗叠加返回与退后台场景 |
| W-04 | 登录防死锁/可取消 + Keystore/登出状态一致：`try_recv` 显式处理 `Disconnected`；`start_login` 守卫加 `!restoring`；任务句柄/取消令牌 + `generation` 支持取消按钮与 Back 取消；busy 用真 `egui::Spinner`+文字；Keystore `device-key` 缺失自动重建并清旧 `device_id`；坏 token 立即一致清 session 落盘；独立持久化 `last_server`/`last_username`；`Unreachable` 免密重试恢复；登出确认 + `api.logout()` + `show_password=false` + 清 undoer；401/403 停止 `presence_loop` 无限重试并引导重登；`login_error` 改输入即清 | `lib.rs`（热）、`net.rs`、`prefs.rs`、`ui/login.rs`、`controls.rs` | 无（与 W-03 错开改 `lib.rs`） | 模拟 sender 断开下一刷新周期 `busy=false`；取消任务恢复表单；Keystore 缺 key 自愈测试通过；登出后重启服务器/用户名仍预填且掩码复位 | 宿主测试 + arm64 构建 | 已完成 | `f15ef8fafc310a14a704c7fb3a8f5b2433140293` 与 `d4d962a43de93ab8a95bf69feed427c6b30ba9d4`（密钥重建原子删除旧 token、`account_with` 后台保活/列表只读加载身份消除并发删 token 竞态）；宿主 387 项全过（含 60 轮全量并行压测零失败）、默认 `cargo check`、独立 `ui-preview` `cargo check`、arm64 `cargo apk`（未开 `local-test-tls`）与 rustfmt 均通过；随最终 FF 合入本地 `main` SHA 不变 |
| W-05 | 自签名证书指纹核对与 pin 持久化（纯 Android 侧）：登录页加证书安全入口（及 TLS 错误分类引导）；复用 `probe_certificate` 显示 SHA-256/subject/issuer/有效期与系统信任状态；用户显式确认后按规范化 origin 存 `Preferences` pin；`server_config()` 用 `ServerConfig::new(address, pin, ...)` 传 pin；证书变更提示重新核对；绝不静默信任陌生证书 | `net.rs`、`prefs.rs`、`ui/login.rs`、`pages.rs`（在 W-04 后接入 UI） | W-04 | 自签测试服务完成“探测→确认→重登免确认→证书变更告警”链路测试；正式构建 `local-test-tls` 仍关闭；新增文案中英双语 | 宿主测试 + arm64 构建 + 真机自签服务端 | 阻塞 | 代码已提交 `f15ef8fafc310a14a704c7fb3a8f5b2433140293`（与 W-04 同一「登录与证书安全」分类提交）；已通过本地自签 HTTPS 服务端宿主全链路（探测→确认 pin→免确认重登→换证书握手前拦截零密码发送→更新 pin）与 arm64 交叉构建；外部条件：缺 Android 真机连接自签服务端实测证书面板与系统信任差异 |
| W-06 | 文件页跨会话数据安全：`FilesPageState` 绑定 `device_id` 并在 `close_session`/切设备/新 `FileManager` 时重置；删除改固定位置确认框（显示数量与代表文件名、固定“取消/确认删除”按钮、记录完整路径快照而非数量、选择变化或超时自动解除）；文件页返回先关新建/重命名表单，草稿不跨设备残留 | `files_page.rs`、`lib.rs`（`close_session` 小改） | 无（可与阶段 1 其他项并行，注意 `lib.rs` 小冲突） | A 设备带重命名/已选/确认状态退出后进 B 设备无任何 A 状态残留；改选同数量不同文件解除确认；宿主回归测试通过 | 宿主测试 | 已完成 | `b9e8bc12a78bb5e629d98e5b91b60a80d0d96dcc`；宿主 286 项通过（分支另通过 arm64 构建；待最终 FF 到本地 `main`） |

### 阶段 2：触控板状态机与两端输入重做（核心体验）

| 编号 | 任务与改动要点 | 主要模块（热文件） | 前置依赖 | 验收标准（可判） | 最低验证层 | 状态 | 备注 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| W-07 | 完整 Trackpad 单指与多指状态机：新建 `ui/trackpad.rs`（与 Direct 拆离）实现显式状态枚举；JNI `ViewConfiguration` 读 slop(px)/双击/长按超时；原始触点带硬件 `eventTime()` 队列推进 `advance_to` 消帧竞态；实现已确认的单指/双击拖（位置收敛、slop 内抑制微移、无拖移锁定）/长按无动作；双指轻点去 280ms 延迟与 `PendingTap`、峰值手指数与抬指顺序无关、方向点积+2×slop 消歧；`StreamSettings.cursor` 采集端光标合成并去重复本地箭头（本地触点圈反馈）；触控灵敏度、自然滚动开关与 latch 修饰键作用于画面点击 | 新 `ui/trackpad.rs`、`gesture.rs`（拆离）、`android_input.rs`、`viewer.rs`、`gesture.rs` 接入层 | W-01、W-02 | 同一硬件事件序列不同分帧/卡顿推进输出远端动作字节级一致；软件触控板手势规范验收矩阵全过；面板与 README 手势表同步更新 | 宿主测试 + arm64 构建 + ARM 真机手感 | 阻塞 | 代码提交 `5eb9658c1d3cc44d2ff781bd5c4407dc7e38f333`（`Patch-ID: YD-011`，含 `ui/trackpad.rs` 与 `ui/direct_touch.rs` 独立显式状态机、`eventTime` 确定性推进、`ViewConfiguration` slop/超时参数、单指零延迟轻点与残差、双击无锁拖、长按零点击/单次右键、双指末抬右键与点积锁滚/捏、三指键盘、采集端光标合成去重与触点圈、屏幕鼠标键小组件、鼠标/外接触控板/手写笔分流、`trackpad_sensitivity`/`trackpad_accel`/`trackpad_natural_scroll` 持久化与手势表同步）；已通过宿主测试 389 项全过（多轮全量复跑零失败）、默认与 `ui-preview` `cargo check --locked`、arm64 `cargo apk` + `android_manifest.py` dev 后处理与 rustfmt；外部条件：缺 Android 真机实测触控手感、系统 slop 参数刷新、外接触控板裸触点流/双指滚动悬停与手写笔掌触抑制、采集端合成光标无重影确认（另笔原生 PEN 压感注入未协商时按规范降级鼠标位置） |
| W-08 | 远端键盘语义与串行发送队列：`Segment` 本地编辑键只改本地草稿、空发送禁用、发送去重、密码掩码模式、长纯 ASCII 密码不强制剪贴板、4096 上限全路径落实；`Direct` 去 `VISIBLE_PASSWORD`、修 `deleteSurroundingText` 的 `after`/码点、非处理 `sendKeyEvent` 交 `super`、补 `NUMPAD_ENTER`、可预期 composing；`Coalesce` 关闭/取消/切页/失焦统一 `clear()` 不发（同步改 README 一致与旧测试）；建统一 FIFO（剪贴板 offer→等待→Ctrl+V→后续退格/回车严格顺序），`poll_editor` 不因 `pasting()` 停读积压 | `RemoteEditor.java`、`ime.rs`、`pages.rs`（热）、`control.rs`、`clipboard.rs` | 无（与 W-07 不同文件可并行） | 中文提交后紧接退格/回车远端严格按“粘字→退格→回车”顺序；关闭键盘不发草稿且无跨次残留；64 位 ASCII 密码掩码且不依赖剪贴板权限发送；arm64 构建 Java/D8 通过 | 宿主队列测试 + arm64 构建 + 真机多输入法 | 阻塞 | 代码已提交 `30aab043705d8f6d17ede283de1283020213b83b`（`Patch-ID: YD-012`）；已通过默认 `cargo check`、arm64 `cargo apk`（javac/D8）与宿主队列测试（含 FIFO 粘贴-退格-回车顺序、4096 上限、64 位纯 ASCII 密码免剪贴板、关闭 clear 不发）；外部条件：缺 Android 真机做多输入法（Gboard/搜狗/讯飞等）、外接物理键盘与点远端焦点场景验证（非模态输入条待 W-09 收口后一并真机验收） |
| W-09 | 原生 `EditText` 本地输入覆盖层与键盘遮挡：新增 `FieldOverlay.java`（`build.rs` 编译接入），在 egui 卡片字段位置覆盖真实可见 `EditText`（字段类型配置 `inputType`/`imeOptions`/`autofillHints`、密码 `TransformationMethod` 保光标、服务器/用户名 Next、密码 Done、原生选择复制粘贴菜单、登录成功 `AutofillManager.commit`）；文本主权归原生 `EditText`，提交直接读 Java 值；退役/替换本地 `FieldIme` 隐藏桥；屏蔽 winit 对 `decorView` 重复 show/hide 保持单 IMM 通道；Java 根 View `OnApplyWindowInsetsListener`+动画回调实时推 `ime`/`systemBars` inset 到 Rust，修 `draw_active_screen` 自递归并在 `ui()` 真正接入避让与 `scroll_to_me` | 新 `FieldOverlay.java`、`build.rs`、`field_ime.rs`（退役/缩减）、`ui/login.rs`、`ui/controls.rs`、`lib.rs`（热）、`pages.rs` | W-05（登录表单字段稳定后整体切换）；Insets 部分若先做可拆前置 PR | 多输入法拼音组字回车不截断登录；密码管理器可填充并保存；收起键盘后原位置点击必弹键盘；字段错误不推挤按钮；宿主真实 `ui()` inset 渲染测试通过；arm64 构建通过 | 宿主测试 + arm64 构建 + 多 ROM/输入法真机 | 阻塞 | 代码提交 `bd5ee68fd57900667115a680a1c2a924b7e568d8`（`Patch-ID: YD-013`，另含预构建 `0d3150b8775f76bd60b9fc9f765ebeb4a75a7849`）：`FieldOverlay` 覆盖登录三框/数值草稿/文件表单（`textUri`/`text`/`textPassword`/`number`，Next/Next/Done、组字 Enter 只结束组字、眼睛保选区不切 inputType、换行粘贴报错、固定 supporting 槽、Autofill 代次门控、`secure_keyboard_compat` 开关），`InsetsBridge` 24 槽快照与 `content_safe_rect`/`scroll_delta_to_reveal` 接入 `ui()`，退役 `FieldIme` 隐藏框与自绘粘贴气泡，单 IMM 通道与事件驱动唤醒去 25ms 空转；远端键盘改为挂 `android.R.id.content` 的非模态底部输入条（`barBounds` 防穿透、键盘开着点远端直达不收键盘、物理键盘 native 单一路由防双发、密码模式 HID 直发不覆盖剪贴板、状态行含队列数/权限/重试）；复制链接走 `intent::set_clipboard_text` 真系统剪贴板失败给可选全文兜底。已通过宿主测试 468 项全过（多轮压测零失败）、默认与 `ui-preview` `cargo check --locked`、arm64 `cargo apk` + `android_manifest.py` dev 后处理、29 项 Python 测试与 rustfmt；外部条件：缺多 ROM/多输入法真机验证拼音组字 Enter、密码安全键盘兼容切换、密码管理器 Autofill 自动填充/保存弹窗、非模态远端条开着点远端另一输入框不收键盘且触摸落点准确、系统剪贴板/分享链路 |

### 阶段 3：窗口外壳、深链与生命周期

| 编号 | 任务与改动要点 | 主要模块（热文件） | 前置依赖 | 验收标准（可判） | 最低验证层 | 状态 | 备注 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| W-10 | 主题、沉浸、安全区与深链单实例：自定义 `res/values/styles.xml` 深色 `NoActionBar` 主题并在 `Cargo.toml` 设 `theme`；打包链路做清单后处理补 `launchMode="singleTask"`、`allowBackup=false`（或排除 `identity.json`/`preferences.json` 规则）并在 CI 加 `aapt2 dump xmltree` 断言；处理 `onNewIntent` 深链投递、去全局 Activity 裸指针覆盖（`WeakGlobalRef`/安全上下文）；Viewer 用 `WindowInsetsController` 做沉浸、HUD 与把手避开 `systemGestures` 安全区；`route.control` 在面板态一致；检查并精简打包脚本与发行归属改动 | `Cargo.toml`（热）、`styles.xml`、打包脚本与 CI、`intent.rs`、`lib.rs`（热）、`layout.rs` | W-09（Insets 桥） | CI `aapt2` 断言通过；后台点深链不叠第二个 Activity，旧实例 JNI 不拿错指针；Android 15 edge-to-edge 顶底不遮控件、把手不撞返回手势区 | CI 清单断言 + arm64 构建 + Android 15 真机 | 阻塞 | 代码提交：`d28cfc10e833edfe3196874c8d8d364a2fdcb5b4`（`YonderActivity.java`、`styles.xml`、`intent.rs` 基础）与 `e82f3ebbd34e33d0a0a8b5cc8925102aaa00fec6`（`Patch-ID: YD-014`，`Cargo.toml` 设 `theme=@style/YonderTheme`、`has_code=true`、`cool.cnb.yonder.YonderActivity`、`singleTask`、`fullUser` 与 13 项 `configChanges`；启动永久 `KEEP_SCREEN_ON` 删除改 `window_mode_plan` 边沿触发沉浸/常亮；`Layout.safe`/`new_in_safe_area` 与 `display_pixels` 走 `content_safe_rect(avoid_ime=false)` 避开系统栏/刘海/手势区且不扣 IME；深链统一 `route_deep_link` + `decide_deep_link`，冷启动只读一次 + `onNewIntent` 队列消费、外部链接不静默取权、`SameSession` 不重连不升级、`ConfirmSwitch` 确认弹窗（`BackAction::CloseDeepLinkConfirm` 返回只关弹窗不断会话）、`DeferUntilDevicesReady` 在首载完成/上线边沿补执行、错误只写 `link_error` 不碰 `login_error`，弹窗阻断与 `input_blocked` 一致）；已通过宿主测试 484 项全过（多轮复跑）、默认与 `ui-preview` `cargo check --locked`、arm64 `cargo apk` + `android_manifest.py` dev 后处理（含全部 Manifest 断言与 DEX 类）、29 项 Python 测试（0 skip）与 rustfmt；外部条件：缺 Android 15 真机验证 edge-to-edge 安全区与沉浸切换系统栏外观、后台点链接经 `singleTask`/`onNewIntent` 不叠实例、二次拉起深链确认弹窗与常亮实际效果 |
| W-11 | 旋转、生命周期与控制权连续性：默认 `orientation="fullUser"` 尊重系统旋转锁 + Viewer 内临时锁定横/竖屏开关；尺寸变化走共享在线更新/本地 letterbox 不拆会话、不中断 `FileManager`；补 `config_changes`（`uiMode/density/fontScale/locale/...`）；实现 `ControllerApp::Drop` 或进程级会话单例取消僵尸 `presence_loop` 与旧会话任务；按契约接入 `restore_input_control()`（首帧后、有焦点、非菜单过渡、每恢复连接一次）修瞬断掉权；提供会话内申请/交还控制与四种控制状态常驻显示（不随 HUD 消失）；核查取权对共享 `device_preferences` 持久化副作用 | `lib.rs`（热）、`pages.rs`、`control.rs`、`viewer.rs`、共享接口（若需新共享接口先走上游 PR） | W-03（离开/返回语义） | 旋转不中断文件传输、不丢草稿；多次 `uiMode` 变更无僵尸后台循环累积；瞬断恢复后控制权按共享契约恢复或有一键恢复入口；真机测试通过 | 宿主测试 + arm64 构建 + 真机旋转/断网 | 未开始 | 纯 `std` `src/lifecycle_core.rs`（恢复 epoch 门禁、交还顺序、四态胶囊与 RefusalLatch，`YD-015`）已提交 `a6f635e67be38247ad97cdb9eb53d314f2354d50`；`lib.rs`/`pages.rs`/`control.rs`/`viewer.rs` 集成待 W-03/W-10 释放热文件后推进 |

### 阶段 4：外围细节、视觉与无障碍收尾

| 编号 | 任务与改动要点 | 主要模块（热文件） | 前置依赖 | 验收标准（可判） | 最低验证层 | 状态 | 备注 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| W-12 | 权限回调与统一通知/列表状态：麦克风先查被控能力再要权限，记录挂起开启意图并在权限回调后自动开启，永久拒绝给“去系统设置”按钮；权限和切屏/小窗/摄像头异步失败写入当前页可见的通知变量；统一分级通知队列（TTL/动作按钮/可展开详情）与控制权受阻常驻原因胶囊；修存储权限反馈写错变量、清无 TTL 的陈旧 notice；设备列表空态区分加载/离线/错误、刷新同步计数与时间、刷新按钮不闪跳、`save_preferences` 写失败 UI 可见 | `audio.rs`、`session_actions.rs`、`pages.rs`（热）、`ui/devices.rs`、`ui/viewer.rs` | 无（建议 `W-03`/`W-04` 后减少 `pages.rs` 冲突） | 权限三分支（允许/拒绝/不再询问）行为符合规范；小窗/切屏失败在当前页可见反馈；断网/空列表文案与计数正确；对比度原因文字可读 | 宿主测试 + 真机权限与通知 | 进行中 | 纯 `std` `src/notices.rs`（NoticeQueue，16 测）与 `src/permission.rs`（PermissionMachine，21 测）状态机已提交 `5fe2965986afb5d65cb27caef3a9d8dd4c9ed832`（`Patch-ID: YD-016`，独立 `rustc 1.96 -D warnings --test` 验证）；UI/JNI/剪贴板卡片/列表集成待 W-03 释放热文件后推进 |
| W-13 | 48dp 触控目标、对比度与后台电源隐私：全面板/顶栏/画笔/胶囊/把手/弹窗热区 ≥48dp 且间距 ≥8dp（快捷键改 3–4 列、文字按矩形裁剪）；调 `ACCENT`/禁用原因/选中对勾色使对比达标；`KEEP_SCREEN_ON` 仅活动视频开启；退后台远端声音策略明确（默认暂停可配）；Viewer 加麦克风上行与静音常驻徽标且 Audio 状态区分静音；按需加 `dataSync`/`mediaPlayback` 前台服务与传输进度通知；Haptics 按 API 级别与 App/系统开关合规 | `theme.rs`、`layout.rs`、`viewer.rs`、`settings.rs`、`annotation_ui.rs`、`session_actions.rs`、前台服务 Java/Manifest | W-10（安全区布局） | 热区尺寸与对比度自动测试通过（原因文字 ≥4.5:1、主按钮文字 ≥4.5:1）；非 Viewer 页面能自动熄屏；麦克风开启在 Viewer 有明显可关徽标 | 宿主尺寸/对比度测试 + 真机功耗/后台 | 未开始 | 纯 `std` 视觉与尺寸预构建已提交 `ea4b1871`（`contrast.rs` WCAG/浅深色板，`YD-017` 已建）与 `580864dcbe7326c9abba1c675a523011adf6de06`（`metrics.rs` 48dp 网格/fontScale 弹性行高，`YD-017`）；`ui/theme.rs`/面板/热区、退后台音频、前台服务与 Haptics 集成待 W-10 Insets 后推进 |
| W-14 | 文件 IA/SAF、字体缩放、i18n 与无障碍：文件页宽屏真双栏/窄屏 Tab 并虚拟化长列表，点名称进目录，上传默认走 SAF/照片选择器而非全文件权限；接入 `Configuration.fontScale` 字体缩放与弹性行高，提供浅色/跟随系统选项；打包简中 SC Regular+Bold 子集字体（修复 TTC index 0 日文字形与西文被覆盖）；全量文案抽 zh-CN/en-US 资源（含 Java 按钮）；无障碍本地语义桥（或评估原生节点壳）+ 手势替代自定义动作 + TalkBack 触摸探索隔离 | `files_page.rs`、`settings.rs`、`prefs.rs`、`lib.rs` 字体加载、`theme.rs`、资源文件、无障碍桥 Java | W-13（视觉基线稳定） | 数千文件目录滚动流畅；上传无需全文件权限；系统最大字体下文字不截断；新增与存量核心文案中英齐全；TalkBack 能聚焦本地主要控件且滑屏浏览时远端鼠标不乱动 | 宿主测试 + 真机 TalkBack/大字体/SAF | 进行中 | SC Regular/Bold 子集字体资产与生成脚本已提交 `1169da6a`；Java `UiStrings` 与 `RemoteEditor` 文案抽离已提交 `cc8922c58444ac6181263f482b67a5bacb0db009`；纯 `std` 6 区域双语词条表 `src/i18n/` 已提交 `cd46b597324a12e9084df9037904e10e98d2bf4d`（`YD-018`，独立 `rustc -D warnings --test` 33 项全过，英文纯 ASCII）；运行时字体/fontScale/浅色主题/SAF/双栏/UI i18n 接入与无障碍待后续阶段集成 |

## 5. 推荐推进波次（方便排并行）

- **第 1 波（纯止血）**：`W-01` 与 `W-06` 同批最先完成并提交（分别管触控板止血和文件跨设备安全）；`W-05`/`W-07` 不绕过 `W-01` 的释放基础。
- **第 2 波（根因层修复）**：`W-02` 紧接 `W-01`；`W-03`（返回）与 `W-04`（登录）错开改 `lib.rs`；随后 `W-05`（自签证书）；`W-08`（远端键盘队列）和 `W-12`（权限与通知）可穿插并行（注意 `pages.rs` 函数边界）。
- **第 3 波（体验重构）**：`W-07`（新触控板状态机）与 `W-08`（远端键盘）→ `W-09`（原生本地输入覆盖层与 Insets）。
- **第 4 波（外壳与收尾）**：`W-10`（窗口/Manifest/深链）与 `W-11`（旋转/生命周期/控制恢复，`lib.rs` 错开）→ `W-13`（48dp/对比度/后台）→ `W-14`（文件 IA/SAF、字体/i18n/无障碍）→ 全量验证与登记表后 fast-forward 合入本地 `main`。

## 6. 需要真机或外部条件的验收（未满足前不得标“已验证”）

- 当前环境无连接设备；上述“最低验证层”列写了“真机”的项，在拿到 ARM 真机（Android 12 一台 + Android 14/15 一台最佳）执行对应场景并记录机型/系统/输入法前，代码与宿主/arm64 构建部分可以正常进入分类提交并最终合入本地 `main`，但 WBS 状态按第 3 节如实保持 `阻塞`（外部真机条件），备注写清已通过层级、实现提交 SHA 和未执行的真机场景；绝不在提交说明、登记表或最终汇报中把真机项写成通过。`W-06` 的最低验证层仅为宿主测试，不受此外部条件影响，可直接标 `已完成`。
