# Farwing Fork：上游同步、Android、CNB CI 与许可分析

> 状态：**分析稿，未实施、未提交**。本文只记录判断、方案对比和待确认事项，不代表已经修改仓库或流水线。
>
> 日期：2026-12-01
>
> 对象：`ChenXu233/farwing`，上游为 `djkcyl/farwing`
>
> 说明：本文是工程与合规分析，不构成法律意见；许可问题最终以律师意见为准。

---

## 0. 现状与关键事实

### 0.1 仓库与上游

- 上游仓库：[djkcyl/farwing](https://github.com/djkcyl/farwing)。
- 上游有两条主要分支：
  - `main`：当前为 `v1.0.2-beta.11`，偏发布/稳定线；
  - `next`：当前为 `3e8bcc7`，偏开发线。
- 本地 `HEAD` 正好等于上游 `next` 的 `3e8bcc7`，目前没有自己的提交，也没有 tag。
- 根 `Cargo.toml` 版本是 `0.1.0`，而上游 `main` 已经是 `1.0.2-beta.11`。fork 的版本号必须和上游 tag 分开设计，否则会冲突。
- 当前 `origin` 指向 `ChenXu233/farwing`，不是上游；同步时需要单独添加上游 remote。

### 0.2 构建与发布现状

- 客户端：Windows 10/11 x64，Rust + MSVC；`src/lib.rs` 中有 `compile_error!`，目前只支持 Windows。
- 服务端：`server/` 是独立 Cargo workspace，有自己的 `Cargo.lock` 和 `target/`。
- 网页端：`server/web/` 是 React + Vite，构建产物由 `server/build.rs` 嵌入服务端二进制。
- Linux 服务端：目前在 Windows 上用 `cargo zigbuild` 交叉编译成 musl 静态程序；文档中也给了 Linux 上的构建方式。
- 客户端 release：为了固定代码生成，主 crate 单 codegen unit，改一处也要重新优化整个 crate（约 9 分钟）；本地迭代用 `cargo fast`。
- 驱动：虚拟显示、输入、虚拟声卡驱动在 `drivers/`，需要 WDK 构建并用自己的证书签名；仓库不附带预编译驱动。
- 当前仓库没有任何 CI 配置，也没有 tag。

### 0.3 协议与平台现状

- `crates/protocol` 已经定义 `Platform` 枚举，包含 `Windows`、`Macos`、`Linux`、`Android`、`Ios`、`Web`、`Unknown`。
- 服务端更新公告表 `update_announcements` 有 `platform` 字段；`GET /updates/{platform}` 按平台返回公告。这意味着 Android 更新渠道在协议层已经预留。
- 对端协议已有 `TOUCH`（0x0104）和 `PEN`（0x0105）帧类型，Windows 侧有指针实现；`docs/protocol/touch-pen-brief.md` 记录了多点触控和笔的设计与待验证项。
- 网页端已有 `site.webmanifest`、192/512/maskable 图标和移动端布局，具备 PWA 基础。

### 0.4 一句话结论

| 问题 | 结论 |
| --- | --- |
| CNB 主战场 | 可行；用“上游只读 ref + 集成分支 + 受保护 main”，不要直接镜像上游 |
| 默认同步 | **merge-forward**；patch/cherry-pick 只做部分更新；rebase 不用于 main |
| 冲突记忆 | rerere 持久化 + 人工审核的 resolution ledger + 生成文件 merge driver |
| Android | 先做主控端；PWA 先验证；被控端单独立项 |
| CNB CI | Linux 官方 runner 做检查/服务端/Android；Windows 自托管 runner 做客户端和发布 |
| 自动 tag/release | release-prep PR → merge → auto-tag → tag 构建/签名/发布 |
| 许可 | AGPL-3.0-only；可改名，但不能闭源、不能删版权/许可/来源 |
| 协议改名 | 产品名可改；线上协议标识符建议保留以保持兼容 |

### 0.5 已确认的决策（2026-12-01）

| 项目 | 决策 |
| --- | --- |
| CNB 分支 | 当前 next 改名为 main 并设为默认分支；上游只跟 next，上游 main 不作为同步源 |
| 上游同步 | 同步 upstream/next；默认 merge-forward，patch/cherry-pick 只做部分更新 |
| tag 前缀 | **已确认小写 `v`**：`v0.1.0`、`v0.2.0`；不要用大写 `V`，也不要混用 |
| 产品名 | 尚未确定；品牌相关常量、tag 前缀、Android applicationId 暂时不锁死 |
| Android 范围 | 只做“手机控制 Windows”；Android 被控端暂不做 |
| 仓库角色 | CNB 是唯一主仓；GitHub 只做只读镜像，不作为开发入口 |
| Windows 构建 | 没有自建 runner；优先用 GitHub Actions Windows 作为构建后端，CNB 触发、下载并发布 |
| 版本起点 | 当前 0.1.0，首个 tag 可以是 `v0.1.0`；之后按 feat/fix/BREAKING 递增 |

---

## 1. 上游同步

### 1.1 上游通道：只跟 next

已确认：上游 Farwing Protocol v2 的实际开发线是 next，上游 main 目前没有同步价值。因此：

- CNB 当前的 next 改名为 main，并设为默认分支；
- 只同步 upstream/next；
- 上游 main 不建同步分支、不自动合并；
- 如果未来上游把开发线切回 main，再单独评估，不提前做双通道。

这样分支语义更规范：**CNB 的 main 是自己的主分支，上游的 next 是唯一上游输入**。不要把两者混在一个分支名里，否则会长期 confusion。

### 1.2 四种同步方案对比

| 方案 | 做法 | 优点 | 代价/风险 | 建议 |
| --- | --- | --- | --- | --- |
| **Merge-forward** | 每周把上游分支 merge 进 fork main | 保留上游祖先关系；冲突只解决一次；后续 merge 只看到新改动；PR/回滚/二分正常 | 历史有 merge commit；大版本合并一次冲突较多 | **默认** |
| **Patch / cherry-pick** | 选上游单个/一段 commit，`git cherry-pick -x` 到 fork | 可精确“只要这个修复”；适合紧急补丁、部分更新 | 同一改动变成新 SHA；依赖关系容易漏；重复冲突；需记录已摘取 commit | **部分更新/热修** |
| **Rebase** | 把 fork 提交 rebase 到上游新 HEAD | 线性历史，看起来干净 | 重写所有 SHA；PR、tag、fork 全部失效；每周重复解冲突；force-push 与保护分支冲突 | **只用于临时 patch queue，不用于 main** |
| **Vendor / subtree** | 把上游源码整包放进子目录 | 上游边界清楚 | 本项目改的是同一批文件，无法真正隔离；同步变成手工复制 | 不适合 |
| **Overlay / upstream-first** | 通用能力尽量上游化，fork 只保留品牌/平台薄层 | 长期冲突最少；上游作者欢迎平台 PR | 需要先做平台抽象和拆分 | **长期最优先** |

上游作者在 [issue #5](https://github.com/djkcyl/farwing/issues/5) 明确表示欢迎 Linux/其他平台以 fork 或 PR 形式推进，并强调“清晰、可维护的后端抽象”和实际体验。这意味着 Android/平台抽象类工作**优先提上游**，比全部塞进 fork 更可持续。

### 1.3 推荐的分支与 PR 结构

~~~text
djkcyl/farwing:next               （只读上游）
        │  fetch（每周/手动）
        ▼
upstream/next                     （CNB 内的镜像 ref，不允许提交）
        │  merge（默认） / cherry-pick（部分）
        ▼
automation/upstream-sync          （集成分支，可 force-push）
        │  PR（必须 merge commit，禁止 squash）
        ▼
main（保护分支）
        │  tag
        ▼
release/vX.Y.Z
~~~

关键点：

- **同步 PR 绝对不要 squash。** squash 会丢掉上游父提交，下一次 merge 会重新面对已经解决过的冲突，等于把“记忆”删掉。
- `automation/upstream-sync` 是自动化分支，允许 force-push；`main` 永远不允许 force-push。
- 上游 tag 不要原样导进 CNB 的 `v*` 命名空间。建议上游 tag 存成 `upstream/v1.0.2-beta.11`，fork 自己的发布用 `v0.1.0`、`v0.2.0`。这样自动 tag 不会把上游 tag 当成自己的上一个版本。
- PR 标题建议固定前缀，例如 `chore(sync): upstream next 2026-12-01`；冲突时不要硬造 PR，先开 Issue 并保留报告。
- 单次同步失败不要影响 main；集成分支可以反复重建。

### 1.4 冲突记忆机制

只靠 `git rerere` 不够：它按冲突块精确匹配、CI 容器是临时的、没有解释和评审。建议三层：

#### 第一层：持久化 rerere

- 开启 `rerere.enabled` / `rerere.autoupdate`。
- 每次同步结束把 `.git/rr-cache` 存到独立分支 `automation/rerere`（用 `git commit-tree`，不污染工作区）。
- 下次任务开始从该分支恢复。同一冲突再次出现时可以自动重放。

#### 第二层：人工审核的 resolution ledger

- 文件：`.cnb/upstream/resolutions.json`。
- 按 `(path, base blob, ours blob, theirs blob)` 记录解决结果；解决后的文件内容放在 `.cnb/upstream/resolutions/`。
- 只有三个 blob 完全匹配才自动套用；上游稍微改一点就退回 rerere/人工。
- 账本走 PR 审核，能解释“为什么这样解”，比纯 rerere 可维护。
- 建议只记录“确实会反复出现”的冲突，不要把一次性冲突也塞进去。

#### 第三层：生成文件专用 merge driver

- `Cargo.lock`、`server/Cargo.lock`、`server/web/package-lock.json`：冲突时先取上游，再 `cargo generate-lockfile` / `npm install --package-lock-only` 重新生成。
- 只对生成文件做自动处理；**协议、加密、权限、会话语义冲突绝不自动选 ours/theirs**。
- 其他冲突：abort merge，输出冲突文件、上游 SHA、建议命令，开 Issue 或保留分支给人处理。

#### 冲突处理顺序

~~~text
fetch upstream
  → git merge --no-ff（或 cherry-pick）
  → rerere 重放
  → ledger 精确匹配
  → lockfile 重新生成
  → 仍冲突？abort + 报告 + Issue
  → 无冲突？跑构建/测试 → push sync 分支 → 开/更新 PR
~~~

PR 描述建议固定写：

- 上游仓库/分支/SHA；
- 涉及 commit 数；
- 冲突文件；
- 用了 rerere 还是 ledger；
- 跳过了哪些 commit；
- 测试结果；
- 是否含协议/数据库/驱动变更。

### 1.5 部分更新

建议做手动触发，参数包括：

| 参数 | 说明 |
| --- | --- |
| `mode` | `merge` / `cherry-pick` |
| `ref` | 上游分支或 tag |
| `picks` | 指定 SHA 列表（逗号/空格分隔） |
| `range` | 例如 `A..B` |
| `paths` | 只挑某些路径相关的 commit（cherry-pick 模式） |
| `dry_run` | 只做 `git merge-tree` 冲突预检，不 push |

行为：

- 干净 → 创建/更新 `automation/upstream-sync`，开 PR。
- 有冲突但能靠 rerere/ledger/lockfile 解决 → 同样开 PR，标 `sync/auto`，但仍要跑完整检查。
- 不能解决 → 不 push 半成品；开 Issue 并附报告，或把冲突分支保留给人处理。
- 只允许对“低风险”同步 PR 自动合并（例如只改 docs/lockfile），涉及协议/媒体/权限的必须人工看。

### 1.6 同步流水线与触发

| 触发 | 作用 |
| --- | --- |
| 每周 cron | 全量 `merge` 上游选定的分支 |
| 手动按钮 | `merge` / `cherry-pick` / `dry-run`，可指定 ref、SHA、路径 |
| 上游 tag 发布后 | 可选择只同步该 tag，或等下一个周更 |
| PR 合并后 | 记录上游 SHA、更新 rerere/ledger |

建议 cron 放在周一凌晨，避开发布；同步 PR 与 release-prep PR 不要同时跑，避免 main 上互相冲突。

### 1.7 风险与最佳实践

- **上游优先**：把平台抽象、Android 支持、通用 CI 修复整理成上游 PR；fork 只保留品牌、发布节奏、你特有的功能。冲突面会随时间变小。
- **维护 fork 差异清单**：按[改动归属](../distro/ownership.md)维护[补丁登记表](../distro/patches.toml)，解决冲突时核对仍需保留的本地行为。
- **双通道**：`main` 稳定、`next` 预览；不要让一个分支同时承担“跟上游”和“自己发版”。
- **合并前 dry-run**：每周先跑 `git merge-tree` 预检，冲突早发现。
- **禁止 squash 同步 PR**；用 branch protection 或 CI 检查 merge commit 有两个父提交。
- **安全**：上游代码是不可信输入。PR 流水线的 `CNB_TOKEN` 只读；不要在 PR 里注入签名密钥/发布密钥；同步 PR 合并前至少跑协议测试、服务端测试、客户端编译。
- **可追溯**：release notes 里写上游 SHA；同步 PR 的 commit 带 `Upstream-Commit` / `Upstream-Range`  trailers。
- **可选工具**：`git range-diff` 用于审查 patch/rebase 队列；`mergiraf` 可以尝试做 Rust 结构化合并，但只能作为辅助，不能替代测试和人工。

### 1.8 其他可选方案

- **镜像分支 + 合并**：用 CNB 的 git-sync 插件或自建 cron 把上游拉到 `upstream/next`，同步 PR 只 merge 本地镜像。好处是 PR 流水线不依赖 GitHub 网络；坏处是多一个分支和一次同步。
- **Patch queue + range-diff**：维护 `patches/` 目录，`git format-patch` 导出 fork 提交，rebase 后 `git range-diff` 对比。适合把 fork 补丁定期提给上游，不适合作为 main 的日常同步。
- **AST/结构化合并**：`mergiraf` 对 Rust 代码做语法级合并，可能减少括号/格式冲突；仍要跑测试，且不能处理语义冲突。
- **Two-repo 拆分**：把平台无关核心拆成独立 crate/仓库，fork 只叠加平台层；这是长期最干净的方式，但前期改造成本高。

---

## 2. Android 支持

### 2.1 先分清两个产品

| 方向 | 价值 | 难度 | 建议 |
| --- | --- | --- | --- |
| **Android 主控**：手机/平板控制 Windows | 高，最常见 | 中 | **先做** |
| **Android 被控**：Windows 控制 Android | 有需求，但受限 | 高 | **本轮不做** |

Android 被控的硬限制：

- 屏幕采集必须走 `MediaProjection`，每次要用户授权，前台服务类型受限，Android 14/15 越来越严。
- 输入注入：普通 App 没有 `INJECT_EVENTS`；`AccessibilityService` 只能做手势/点击，做不了完整的键鼠/游戏控制；要完整控制通常得 Shizuku、root 或 Device Owner。
- Google Play 对“远程控制/无障碍”类应用审核很严，sideload APK 更现实。

已确认：**本轮只做“手机控制 Windows”的主控端；Android 被控端不做。** 上面这些限制保留在这里，作为以后评估时的背景，不要把它们带进第一版范围。

### 2.2 三条路线对比

| 路线 | 工作量 | 体验 | 适合 |
| --- | --- | --- | --- |
| PWA / Add to Home Screen | 1～3 天 | 中；受浏览器限制 | 立即验证需求 |
| 原生主控 App | 3～6 个月 | 好；可用硬件解码、触控、后台 | 长期主产品 |
| 原生被控 App | 3 个月+ | 受权限/政策限制 | **本轮不做** |

### 2.3 最快验证：PWA

现有网页端已经支持浏览器远程桌面，`server/web/public/site.webmanifest` 已经是 `display: standalone`，也有 192/512/maskable 图标。也就是说：

- 今天就能在 Android Chrome 打开你的服务器网页端；
- “添加到主屏幕”后接近原生 App；
- 触摸已经能模拟鼠标，适合先验证“手机看/控 Windows”的需求和网络体验。

代价：没有后台保活、没有原生解码器控制、触控/笔/键盘体验有限、文件传输/剪贴板受浏览器限制。但作为 MVP 非常值。

### 2.4 原生主控架构

不建议把现有 Windows 客户端直接“移植”；应该拆核心：

~~~text
Kotlin + Jetpack Compose（Android UI）
        │  UniFFI / JNI
Rust client-core
  ├─ account / API / 请求签名
  ├─ realtime WSS
  ├─ session / WebRTC / peer frames
  ├─ media traits
  └─ diagnostics
        │
Android 平台实现
  ├─ MediaCodec 解码 → SurfaceView
  ├─ AudioTrack / AudioRecord + Opus
  ├─ Android Keystore（替代 keyring）
  ├─ SAF 文件选择 / 剪贴板
  ├─ ForegroundService（连接保活）
  └─ CameraX + ML Kit（二维码，可选）
~~~

关键设计：

- 把 `src/session`、`src/transport`、`src/account`、`src/protocol` 中与平台无关的部分抽到 `crates/client-core`；Windows 现有实现变成 core 的一个平台后端。这样 Android 和 Windows 共用协议/会话逻辑，不会出现两套行为。
- 视频先只支持 **H.264**（兼容性最好），用 `MediaCodec` 异步模式直接解码到 `Surface`；HEVC/AV1 后续按设备能力加。不要一上来把桌面端的 DXVA/AV1 全套搬过去。
- 音频用 `AudioTrack` 低延迟输出；麦克风用 `AudioRecord` + Opus；回声消除用系统 `AcousticEchoCanceler`。
- 触控：协议里已经有 `TOUCH` / `PEN` 帧，Android 端应实现多点触控、压力、笔倾斜/旋转；手势映射建议提供“直接触控”和“触控板”两种模式。
- 键盘：软键盘输入 + 常用组合键（Ctrl/Alt/Win/Esc/Tab/F1-F12）；横屏全屏、保持常亮、画中画。
- 安全：凭证放 Android Keystore；继续使用现有的设备密钥/请求签名/证书固定；不要降级 TLS 校验。
- WebRTC：优先复用 `vendor/webrtc`（webrtc-rs），保持自定义 FEC/FCT 和协议一致；如果 Android 上 DTLS/ICE 有兼容问题，再评估 `org.webrtc`，但那会带来两套媒体栈，尽量不作为首选。
- UI 语言：Compose；与 Windows egui UI 不共享代码，但共享文案/i18n 资源格式可以后续统一。

### 2.5 分阶段与粗略工作量

| 阶段 | 内容 | 估算 |
| --- | --- | --- |
| 0. 技术验证 | `farwing-protocol`/`rtc-wire` 编译到 `aarch64-linux-android`；登录、设备列表、一条 WebRTC 会话、MediaCodec 出画面 | 1～2 周 |
| 1. 核心抽取 | `client-core` + 平台 trait；Windows viewer 先切换到 core，验证不回归 | 3～4 周 |
| 2. 主控 MVP | Compose 登录/设备列表/会话页；H.264 解码；触控鼠标；音频；断线重连 | 4～6 周 |
| 3. 主控完善 | 多显示器、画质/码率、剪贴板、文件、软键盘、笔、PWA 兜底 | 4～6 周 |
| 4. 被控（可选） | MediaProjection 采集 + MediaCodec 编码；观看先做，控制依赖 Shizuku/Accessibility | 2～3 个月+ |

> 估算按 1～2 名熟悉 Rust/Android 的开发者计算，实际取决于 WebRTC 在 Android 上的验证结果。

### 2.6 技术风险

| 风险 | 影响 | 缓解 |
| --- | --- | --- |
| webrtc-rs 在 Android 的 DTLS/ICE 兼容性 | 阻塞核心链路 | 阶段 0 先做最小会话；必要时评估 org.webrtc |
| MediaCodec 延迟/兼容性 | 体验差 | H.264 起步；异步模式；按设备能力降级 |
| 触控映射复杂 | 操作不自然 | 直接触控/触控板双模式；可配置 |
| 后台保活/电量 | 连接易断 | ForegroundService；连接状态提示 |
| 被控输入注入 | 功能不完整 | 先看屏幕；控制依赖 Shizuku/企业方案 |
| Play 政策 | 无法上架 | 先 sideload；上架前做合规评估 |

### 2.7 Android CI

- 用 `cargo-ndk` 构建 `aarch64-linux-android` / `armv7-linux-androideabi` / `x86_64-linux-android`。
- Gradle 构建 APK/AAB；JDK 17；Android SDK/NDK 固定在 CI 镜像或 runner 上。
- 签名 keystore 放 CNB 密钥仓库；`versionCode` 由 semver 生成。
- CNB 官方 Linux runner 足够；不需要 Windows runner。
- 产物命名建议 `Farwing-vX.Y.Z-android.apk`，并在 release notes 标注最低 Android 版本、ABI、是否签名。

---

## 3. CNB CI

### 3.1 CNB 平台约束

- 官方 runner：`cnb:arch:amd64` / `arm64`，Linux 容器；**没有官方 Windows runner**。
- Windows/macOS 需要组织自托管 runner：`runner.namespace: group` + `runner.tags`；Windows 上脚本默认 PowerShell。
- 自托管 runner **默认不启用 Docker**，所以 `cnbcool/attachments` 这类插件镜像不能跑；发布附件应走 OpenAPI。
- 自托管 Linux 只支持 arm64；x86_64 Linux 用官方 runner。
- Job 默认最长 2 小时、最大 12 小时；连续 10 分钟无输出会超时；cron 最小 5 分钟。
- `CNB_TOKEN` 在可信事件（push/tag/cron）有仓库读写；PR 事件是只读，适合做检查，不适合发布。
- Fork 仓库默认不自动触发流水线，需要在仓库设置里打开“允许自动触发”。

### 3.2 推荐流水线矩阵

| 触发 | Runner | 内容 |
| --- | --- | --- |
| PR / push main | Linux 官方 | `cargo fmt --check`、协议 crate 测试、服务端 `cargo test`、网页 `npm run check/build`、Android Rust 编译（有工程后） |
| PR / push main | GitHub Actions Windows（可选） | `cargo fast-test --lib`、客户端 `cargo check`、格式检查 |
| 每日/夜间 | Linux 官方 | 全量测试、`cargo audit` / `cargo deny`、网页测试、上游 dry-run |
| 每周一 | Linux 官方 | 上游同步 PR |
| 每周一 | Linux 官方 | 发布准备 PR（版本号 + changelog） |
| tag `v*` | GitHub Actions Windows | 构建客户端/服务端/Android、签名、打包、发布 |
| 手动按钮 | 各自 | 立即同步、准备发布、发布当前版本、Windows 构建检查、Android 构建 |

### 3.3 版本与 tag

不要“每次 main push 就自动 tag”。二进制里嵌的是 `Cargo.toml` 版本；不 bump 就打 tag，产物版本会和 tag 对不上。建议 release train：

~~~text
功能 PR → main
  ↓
每周 release-prep PR（bump 版本 + 生成发布说明）
  ↓  merge（merge commit）
auto-tag：识别 chore(release): vX.Y.Z → 创建 tag
  ↓
tag pipeline：构建、签名、打包、发布
~~~

版本要一起改：

- 根 `Cargo.toml`
- `server/Cargo.toml`
- `server/web/package.json` + `package-lock.json`
- 根 `Cargo.lock` / `server/Cargo.lock` 中对应 package 的 version
- `packaging/release/build.py` 是**上游自带**的文件（`git blame` 显示作者 sisi0318，本地内容与 `upstream/next` 完全一致），不是我们加的。它按“手动发布”设计，`VERSION = '0.1.0'` 是硬编码的；自动发布前必须改成从 `Cargo.toml` 读取，否则 tag/产物/包内文件名会不一致
  - 优先做法：先以 fork 小补丁改掉；如果上游接受，再提 PR 做成通用改进
  - 这个文件很小，是“已解决冲突账本”的典型候选，不值得为它绕开整个发布流程

Tag 命名（已确认小写 **v**）：

- fork 发布用 `v0.1.0`、`v0.2.0`……；上游 tag 存成 `upstream/v1.0.2-beta.11`，不要占用 `v*`。
- 首个版本可以直接给当前 `0.1.0` 打 `v0.1.0`，之后按 `feat`/`fix`/`BREAKING` 或 `[release major|minor|patch]` 计算。
- 当前历史不是 conventional commits，自动规则要对“Voice: ... / Docs: ...”这类提交默认 patch；纯 docs/CI 可以跳过发布。
- **不要混用大小写**：Git 里 `v0.1.0` 和 `v0.1.0` 是两个 tag；本项目统一小写。

### 3.4 Tag 流水线：有 Windows runner 与没有 runner 两种

理想情况当然是 CNB 组织内有一台 Windows 自托管 runner，一个流水线构建全部产物。但你现在没有 runner，所以需要一套“无 runner”方案。下面按推荐顺序给出三种。

#### 3.4.1 方案 A（推荐）：GitHub Actions Windows 作为构建后端

**核心思路：CNB 仍然是唯一主仓和发布入口；GitHub 只是“借一台 Windows 机器”。**

~~~text
CNB tag v0.1.0
  │
  ├─ Linux runner：网页端 + Linux 服务端 + Android + 打包
  │
  ├─ 推送只读镜像到 GitHub（main + tag）
  │     └─ GitHub Actions windows-build 工作流
  │           └─ windows-latest：cargo dist + Windows 服务端 + 签名 + 上传 artifact
  │
  ├─ CNB 轮询 GitHub Actions run
  ├─ 下载 artifact（Windows exe / server exe）
  └─ CNB 组装 full zip、source zip、SHA256SUMS，创建 Release 并上传全部附件
~~~

为什么推荐：

- 你不需要自建 runner；
- GitHub 公开仓库的 Windows runner 免费额度足够“每次发布跑一次”；
- 是真正的 MSVC + Windows SDK 环境，能运行 `cargo dist` 的启动校验；
- GitHub 只读镜像的定位不变：人不往 GitHub 推代码，只有 CNB 镜像推送和 Actions 构建。

需要准备：

| 项目 | 说明 |
| --- | --- |
| GitHub 仓库 | CNB 的只读镜像，包含 `.github/workflows/windows-build.yml` |
| GitHub PAT | 细粒度 token，至少 actions:write、actions:read、contents:read；放 CNB 密钥仓库 |
| 镜像同步 | CNB 在 push main / tag 时推送到 GitHub；注意推 `.github/workflows` 需要 token 有 workflow 权限 |
| 触发方式 | 推荐 workflow_dispatch 显式带 tag；也可以让镜像 tag push 自动触发 |
| 产物下载 | GitHub Actions artifacts API，下载 zip 后在 CNB 解压 |
| 签名 | 在 GitHub Windows runner 上用 signtool 签；证书放 GitHub Actions secrets，或下载后在 CNB 用 osslsigncode 签 |

流程细节：

1. CNB tag v0.1.0 触发 Linux 发布流水线。
2. Linux 流水线构建网页端、Linux 服务端（x86_64/aarch64）、Android APK。
3. CNB 把 main 和 tag 镜像到 GitHub（或至少推送 tag 对应的 commit）。
4. CNB 调 GitHub API 触发 windows-build.yml，ref 用 tag 名，输入 tag/版本。
5. GitHub Actions 在 windows-latest 上：
   - checkout tag；
   - 安装 Rust stable/MSVC、Node、Python、NASM、CMake；
   - 构建网页端（如果服务端需要嵌入）；
   - cargo dist 构建单文件客户端；
   - 构建 Windows 服务端；
   - 可选 Authenticode 签名；
   - 上传 artifact，例如 farwing-windows-x86_64。
6. CNB 轮询 workflow run，成功后下载 artifact。
7. CNB 把 exe 放到 packaging/release/build.py 期望的路径，组装 full zip、Linux tar.gz、source zip、release notes、SHA256SUMS。
8. CNB 用 OpenAPI 创建/更新 Release，上传全部附件；可选再同步一份到 GitHub Release。

GitHub Actions 工作流建议只做“构建 + 上传 artifact”，不要在 GitHub 上创建正式 Release，避免出现两个发布入口。CNB 是唯一发布者。

风险和限制：

- GitHub Actions 单 job 最长 6 小时，构建这个项目足够；
- artifact 默认保留 90 天，CNB 必须发布时立即下载；
- 公开仓库免费，但 Windows runner 按 2 倍分钟计费；发布频率低时成本可忽略；
- GitHub 故障/网络不可达时发布会被阻塞，需要方案 B/C 兜底；
- GitHub Actions 的 token/证书是另一套秘密，需单独管理；
- GitHub 托管的 `windows-latest` 默认不带 WDK；如果发布包要构建驱动，需要额外安装 WDK，或改用云 Windows runner；
- 只读镜像要防止人类在 GitHub 开 PR 后合并；建议在 GitHub 仓库说明“read-only mirror”，关闭 Issues，PR 仅保留但明确不处理。

#### 3.4.2 方案 B：云 Windows VM 作为 CNB 自托管 runner

如果发布频率高、或 GitHub Actions 不可接受，可以租一台 Windows VM（腾讯云/Azure/AWS），按 CNB 的“根组织 → 构建节点 → 新增 Runner”接入，标签如 windows、farwing-build。

优点：

- 完全在 CNB 内，发布链路最短；
- 可以装 WDK、签名证书、Android SDK，驱动也能构建；
- 不受 GitHub Actions 配额/策略影响。

缺点：

- 有固定月费；
- 需要维护系统、Rust/VS/Node 更新、磁盘清理；
- 机器离线时发布排队。

适合：每月发布多次、需要构建驱动、或 GitHub 网络不稳定。

#### 3.4.3 方案 C：本地 Windows 手工构建 + CNB 发布

最省成本：

- CNB tag 流水线构建 Linux 服务端 + Android + 网页端；
- 你在自己的 Windows 电脑上运行 cargo dist 和 Windows 服务端构建；
- 把 exe 上传到 CNB Release（或先上传到临时 artifact），CNB 再组装完整包；
- Release notes 标注“Windows 产物由本地构建”。

缺点：不可复现、依赖你的机器在线、容易忘记；只适合过渡。

#### 3.4.4 Linux 交叉编译：能做到什么，卡在哪里

**能做到：**

- 用 `cargo-xwin` + LLVM（`clang-cl` / `lld-link`）在 Linux 上编译 `x86_64-pc-windows-msvc` 目标；
- xwin 可以下载 MSVC CRT 和 Windows SDK 的导入库/头文件；
- 纯 Rust 部分、`windows` crate、大部分依赖可以编译；
- 资源文件可以用 `llvm-rc` 或 `windres`（`embed-resource` 在新版本会探测 `llvm-rc`，但需要环境配合）；
- 原生 C/C++/NASM 依赖可以准备 Linux 侧的交叉工具链。

**但这个仓库的发布路径目前明确不支持：**

1. `xtask/src/main.rs` 有 `ensure!(cfg!(windows), ...)`，`cargo dist` 在非 Windows 直接拒绝；
2. `xtask` 的 `check_manifest` 在非 Windows 是 `bail!`；
3. `check_startup` 会执行编译出来的 PE，用 `--version` 校验；Linux 上不能直接执行 Windows exe；
4. `packaging/build.rs` 在构建 launcher 时会执行 payload 的 `--bootstrap-version` 和 `--version`；交叉编译时同样跑不了；
5. 根 `build.rs` 用 `embed-resource` 嵌入图标/manifest，需要 RC 工具链；当前默认按 Windows 环境准备；
6. 驱动是 WDK 工程，Linux 不能构建，签名也需要 Windows 工具或 `osslsigncode`；
7. 即使链接成功，也无法在 Linux 上跑 DirectX/Media Foundation/COM/UI 的运行时验证。

结论：

- **Linux 交叉编译适合做“编译/链接检查”**，不适合直接产出正式 Windows 发布包；
- 要把它变成发布路径，需要改 `xtask`、`packaging` 的构建脚本，避免执行目标 PE，并用 Wine/PE 解析做有限校验；工作量和风险都不小；
- 现阶段最稳的是“GitHub Actions Windows 构建 + CNB 发布”，其次是云 Windows runner。

#### 3.4.5 推荐顺序

1. **现在**：GitHub Actions Windows 构建 + CNB 发布（方案 A）；
2. **发布变频繁/需要驱动**：云 Windows VM 作为 CNB runner（方案 B）；
3. **临时过渡**：本地手工构建（方案 C）；
4. **Linux 交叉编译**：只作为 CI 的 cargo check 补充，不作为发布。

### 3.5 发布产物

| 产物 | 说明 |
| --- | --- |
| `Farwing-vX.Y.Z-windows-x86_64.exe` | Windows 客户端，主控/被控同体 |
| `farwing-server-vX.Y.Z-linux-x86_64.tar.gz` | Linux 服务端（含安装脚本） |
| `farwing-server-vX.Y.Z-linux-aarch64.tar.gz` | Linux ARM64 服务端 |
| `farwing-server-vX.Y.Z-windows-x86_64.exe` | Windows 服务端 |
| `Farwing-vX.Y.Z-android.apk` | Android 主控端（有工程后） |
| `Farwing-vX.Y.Z-full.zip` | 完整发布包 |
| `Farwing-vX.Y.Z-source.zip` | 对应源码，满足 AGPL/LGPL |
| `SHA256SUMS.txt` | 校验值 |
| `release-notes.md` | 发布说明 |

> 说明：上面的 `Farwing-v...` 是现有打包脚本的文件名格式（小写 v），与 tag 前缀一致；tag 统一用 `v0.1.0` 这样的形式。

### 3.6 签名、密钥与合规

- Windows Authenticode：如果由 GitHub Actions 构建，PFX + 密码放 GitHub Actions secrets；如果由 CNB runner 构建，放 CNB 密钥仓库。没有证书时构建 unsigned，但要显式警告，不能假装是正式发布。
- GitHub PAT（方案 A）：放 CNB 密钥仓库，最小权限 `actions:write` / `actions:read` / `contents:read`；不要写进仓库或日志。
- Android keystore：base64 + 密码 + alias 放 CNB 密钥仓库；`versionCode` 由 semver 生成，避免覆盖安装失败。
- 发布必须附带 **对应源码**（`git archive` 的 source zip）和 `THIRD_PARTY_NOTICES`；AGPL/LGPL 的源码义务不能只靠“仓库里有”来满足，Release 里要能找到对应 tag 的源码。
- 分支保护（可选）：`main` 禁止直接 push、禁止 force push、要求 PR + 状态检查；同步 PR 必须 merge commit。是否现在启用由你决定。
- PR 流水线不碰发布密钥；发布密钥只在 tag/手动发布流水线使用。

### 3.7 做得更好

- 快速检查和重构建分开：PR 只跑 Linux 检查 + 客户端编译，不跑 9 分钟 release；tag 才全量。
- 缓存：GitHub Actions 用 `actions/cache` 缓存 `target/`、`~/.cargo`；CNB 自托管 runner 保留本地缓存；Linux 官方 runner 用 docker volumes。
- 产物不可变：Release 附件不覆盖，失败重跑生成新 build 或明确覆盖。
- 发布前跑一次“双端同版本”协议冒烟：服务端 + 客户端 + Android 同 tag。
- 自动生成 SBOM（cargo cyclonedx）和校验签名；至少 SHA256SUMS。
- 发布后自动写服务端“客户端更新”公告（platform = windows/android），或生成 JSON 供手动导入。
- 观测：给同步/发布流水线加失败通知（企业微信/飞书/邮件），不要靠人盯。

### 3.8 GitHub Actions 与 CNB 的接口细节

如果采用方案 A，CNB 需要做三件事：镜像、触发、取回产物。

#### 镜像

- CNB 在 `main` push 和 tag push 时推送到 GitHub：
  - `git push github main`
  - `git push github refs/tags/v0.1.0`
- GitHub token 需要 `contents:write`，以及修改 `.github/workflows` 时需要的 workflow 权限。
- GitHub 仓库说明写“read-only mirror”，关闭 Issues；PR 可以保留但明确不处理，或通过仓库设置限制交互。
- 镜像不要反过来把 GitHub 的提交拉回 CNB；CNB 是唯一写入方。

#### 触发

调用 GitHub Actions workflow dispatch：

~~~http
POST https://api.github.com/repos/{owner}/{repo}/actions/workflows/windows-build.yml/dispatches
Authorization: Bearer <GITHUB_TOKEN>
Accept: application/vnd.github+json

{
  "ref": "v0.1.0",
  "inputs": { "tag": "v0.1.0" }
}
~~~

也可以让镜像的 tag push 自动触发 `on: push: tags: ['v*']`；但显式 dispatch 更容易关联“这一次 CNB 发布”。

#### 取回产物

1. 轮询 `GET /repos/{owner}/{repo}/actions/runs?event=workflow_dispatch`，按 tag/`head_sha` 找到本次 run；
2. `GET /repos/{owner}/{repo}/actions/runs/{run_id}/artifacts` 列出 artifact；
3. `GET /repos/{owner}/{repo}/actions/artifacts/{artifact_id}/zip` 下载 zip；
4. 在 CNB Linux runner 解压，放到 `packaging/release/build.py` 期望的路径：
   - `target/dist/Farwing-VX.Y.Z-windows-x86_64.exe`
   - `server/target-sig/release/farwing-server.exe`
5. 组装 full zip、source zip、SHA256SUMS，创建 Release。

#### GitHub Actions 工作流建议

~~~yaml
name: windows-release
on:
  workflow_dispatch:
    inputs:
      tag:
        required: true
  push:
    tags: ["v*"]
permissions:
  contents: read
jobs:
  build:
    runs-on: windows-latest
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
          ref: ${{ inputs.tag || github.ref }}
      - uses: dtolnay/rust-toolchain@stable
      - run: cargo dist
      - run: cargo build --release --locked --manifest-path server/Cargo.toml
      # 可选：signtool 签名
      - uses: actions/upload-artifact@v4
        with:
          name: farwing-windows
          path: |
            target/dist/Farwing-*-windows-x86_64.exe
            server/target/release/farwing-server.exe
~~~

实际工作流还要补：Node/网页端构建、CMake/NASM、缓存、版本校验、签名、失败清理。这里只表达接口形状。

#### 安全

- GitHub Actions 不需要 CNB token；它只产出 artifact，CNB 负责发布。
- GitHub token 只放 CNB 密钥仓库，最小权限 `actions:write` / `actions:read` / `contents:read`。
- 只对 tag `v*` 和 `main` 触发；不要对 PR 触发签名/发布工作流。
- 下载后校验 SHA256 和签名，再上传到 CNB Release。

### 3.9 CNB 密钥仓库与 GitHub token

CNB 的“密钥仓库”不是普通仓库：**禁止本地 clone / 本地 push**，只能在 Web 界面编辑，适合放 PAT、证书、keystore。

#### 创建与文件格式

1. CNB 右上角“＋ → 创建仓库”，仓库类型选 **密钥仓库**；
2. 在 Web 界面新建文件，例如：

```yaml
# remote-software-gh-wrokflow-token.yml
allow_slugs: "ChenXu233/farwing"
allow_events:
  - tag_push
allow_branches:
  - main
  - "v*"
GITHUB_TOKEN: "github_pat_xxx"
```

注意：

- 必须是 YAML 的 **键值对**（`GITHUB_TOKEN: "..."`），不是 `GITHUB_TOKEN=...` 这种 dotenv 写法；
- `allow_slugs` / `allow_events` / `allow_branches` 是访问控制字段，不是环境变量；
- 只给需要的仓库、事件、分支放行；不要对 PR 等不可信事件开放；
- token 内容不要发到聊天、issue 或日志里。

#### 在流水线中引用

在 tag 发布流水线（pipeline 级，不是 stage 级）加：

```yaml
imports:
  - https://cnb.cool/ChenXu233/secrets/-/blob/main/remote-software-gh-wrokflow-token.yml
```

流水线启动后 `GITHUB_TOKEN` 会作为环境变量注入；脚本直接读 `$GITHUB_TOKEN` / `$env:GITHUB_TOKEN`。

#### GitHub PAT 权限

fine-grained PAT，仓库选 `ChenXu233/farwing`：

- Actions: Read and write（触发 workflow、查询 run、下载 artifact）
- Contents: Read（流水线不再创建 GitHub tag，直接按 CNB 提交 SHA 构建）
- Metadata: Read

经典 PAT 则需要 `repo` + `workflow`。

### 3.10 Windows Authenticode 是什么

Authenticode 是 Windows 的代码签名机制，给 `.exe` / `.dll` / `.sys` 附加数字签名和时间戳：

- 用户能看到“发布者”是已验证的公司/个人；
- Windows 可以校验文件是否被篡改；
- 减少 SmartScreen / 杀毒软件的“未知发布者”警告；
- 企业环境可能只允许签名程序运行。

没有签名也能运行，但用户首次运行可能看到“Windows 已保护你的电脑”，需要点“仍要运行”；这对远程桌面软件很影响信任。

常见做法：

| 方式 | 说明 |
| --- | --- |
| OV 代码签名证书 | 便宜一些，SmartScreen 信誉需要积累 |
| EV 代码签名证书 | 审核更严，通常需要硬件 token/云 HSM，SmartScreen 初始信誉更好 |
| 自签名证书 | 只适合内部测试，公开分发要用户手动安装证书 |
| 不签名 | 可以发布，但保留 SHA256SUMS 并在文档里说明 |

CI 里用 `signtool`：

```text
signtool sign /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 /f cert.pfx /p <password> Farwing.exe
```

证书和密码放 CNB 密钥仓库；不要把 PFX 提交到源码仓库。当前构建还没有签名，属于“可运行但 unsigned”的状态。

---

## 4. 许可与改名

### 4.1 AGPL-3.0-only 的义务

上游是 **AGPL-3.0-only**。你可以：

- fork、修改、内部使用、对外分发；
- 改名、换 logo、换品牌；
- 收费或提供商业服务。

但必须：

- 保留 `LICENSE`、版权声明、`THIRD_PARTY_NOTICES` 和第三方许可；
- 在修改过的版本里**显著说明“这是修改版”及修改日期**；
- 分发二进制时提供对应源码（Corresponding Source）；通过网络提供服务时，按 AGPL §13 向用户提供源码获取方式；
- 不能把上游代码整体改成 MIT/Apache 再闭源分发；衍生作品仍受 AGPL 约束；
- 注意 LGPL 部分（FFmpeg 派生、rav1d/dav1d 等）的源码和可重链接材料义务；单文件 EXE 静态链接不消除这些义务。

**AGPL 不授予商标权。** 改名本身没问题，但不要使用上游 logo、不要让用户误以为这是官方版本；建议加 `NOTICE` / `FORK.md`：

~~~text
This is a modified fork of Farwing (https://github.com/djkcyl/farwing),
maintained by <you>. It is not affiliated with or endorsed by the
original authors. Changes since <date>: ...
~~~

### 4.2 改名允许吗？

允许。AGPL 不限制你给修改版取新名字；它限制的是源码/许可/网络服务义务，以及不授予商标。实操建议：

- 选一个与 Farwing 明显不同的名字和 logo；
- 不要叫“Farwing Pro/Plus/官方版”这类容易混淆的名字；
- README 里写“based on Farwing”，保留上游链接和版权；
- 发布包、关于页、网页端标题、安装器、服务名统一换；
- 如果继续使用“Farwing Protocol”作为协议名，要说明是兼容实现，不是官方产品。

### 4.3 协议兼容

Farwing Protocol v2 的代码和文档同样在 AGPL 下。你可以：

- 实现兼容的客户端/服务端；
- 改名产品名，但**保留线上标识符**（`farwing.v2`、`x-farwing-*`、`FWREQ2`、`FWINIT2`、`FWDTLS2`、`FWAK2`、媒体类型等），否则无法与上游客户端/服务端互通；
- 如果要做“硬分叉协议”，必须改版本号并设计迁移，不能悄悄改常量。

Android 相关：协议已经有 `Platform::Android`，服务端更新公告表有 `platform` 字段，`TOUCH`/`PEN` 帧也已预留。Android 客户端应该复用这些，而不是新造一套。

### 4.4 改名清单（容易漏的地方）

- `src/product.rs`：产品名、路径、服务名、URI scheme、AUMID、管道名、环境变量；
- `docs/dev/identity.md` 里的驱动名、硬件 ID、接口 GUID、签名主题、EDID；
- `assets/brand/*`、`assets/icon.ico`、安装器/关于页/i18n；
- 注册表 Run/Uninstall、防火墙规则、计划任务、服务显示名；
- `%LOCALAPPDATA%`、`%ProgramData%`、凭据服务名、数据目录；
- 驱动身份：改名要重新签名，已安装旧驱动的机器需要迁移/卸载重装；
- 插件 ABI、协议常量：为了兼容，建议**先不改**；产品名和协议名分开；
- 服务端网页端标题、更新公告、默认证书名、Docker 镜像名；
- 发布包文件名、CI 的 tag 前缀、Android `applicationId`。

---

## 5. 建议的推进顺序

1. **分支整理**：CNB 当前 `next` 改名为 `main` 并设为默认；上游只保留 `upstream/next`；关闭上游 `main` 的同步配置。
2. **GitHub 只读镜像 + Actions**：建立 GitHub 镜像仓库，加 `windows-build.yml`；创建最小权限 PAT；先手动跑通一次 Windows 构建并下载 artifact。
3. **CNB 最小 CI**：Linux 格式/协议/服务端/网页检查；tag 流水线先只做 Linux/Android/网页端，Windows artifact 由 GitHub Actions 补。
4. **同步机器人**：先 dry-run 两周，只出报告不自动 PR；稳定后再每周自动开 PR。
5. **发布火车**：release-prep PR → merge → auto-tag → tag 构建/签名/Release；先发一个 `v0.1.0` 走通全链路。
6. **Android**：先 PWA 验证，再 1～2 周做原生 spike；core 抽取和 Windows 回归同步做。
7. **合规**：`NOTICE`/`FORK.md`、源码归档、AGPL 链接、第三方 notices。

---

## 6. 待确认与已确认

### 已确认

- CNB 当前 `next` 改名为 `main` 并设为默认分支；
- 上游只跟 `next`，上游 `main` 不作为同步源；
- tag 前缀用 **v**（已确认，统一小写，不用大写 `V`）；
- Android 本轮只做“手机控制 Windows”，被控端不做；
- CNB 唯一主仓，GitHub 只做只读镜像；
- 没有自建 Windows runner，优先用 GitHub Actions Windows 作为构建后端。

### 仍需确认

1. fork 的产品名是什么？名字确定后再改 `src/product.rs`、品牌资产、Android `applicationId`、安装器/服务名。
2. GitHub 仓库准备用哪个账号/组织？是否接受 GitHub Actions 作为构建后端？需要创建一个最小权限 PAT。
3. 有没有 Windows 代码签名证书？没有的话首版只能 unsigned，发布说明要写清楚。
4. GitHub 只读镜像是否关闭 Issues/PR？如果保留，需要明确“不处理 GitHub PR”。
5. 是否有 CNB 组织管理员权限（创建密钥仓库、配置分支保护、配置 cron/web trigger）？

---

## 7. 切换主战场到 CNB 的操作清单

这一节是“先做切换”的具体顺序。原则：**CNB 先接住代码和分支，再谈 CI；GitHub 只做镜像和构建后端，不参与日常开发。**

### 7.1 先确认三个 remote 的角色

| remote | 地址 | 权限 | 用途 |
| --- | --- | --- | --- |
| `origin` | `https://cnb.cool/<org>/<repo>` | 读写 | 唯一主仓，日常 push/PR/tag |
| `github` | `https://github.com/ChenXu233/farwing` | 只写镜像 | GitHub Actions Windows 构建、只读镜像 |
| `upstream` | `https://github.com/djkcyl/farwing` | 只读 | 每周 fetch `next`，不 push |

关于“GitHub 就用现在这个上游”：

- 如果意思是“继续用 `djkcyl/farwing` 作为上游源”：可以，它就是上面的 `upstream`；
- 如果意思是“把 GitHub Actions 跑在 `djkcyl/farwing` 上”：**不行**，除非你有该仓库写权限并能添加 workflow；更现实的是用你已有的 fork `ChenXu233/farwing` 作为只读镜像，Actions 跑在 fork 上。

### 7.2 本地备份与分支改名

先做一次可回滚的备份：

~~~sh
git status --short          # 必须干净
git bundle create ../farwing-before-cnb.bundle --all
~~~

把 `next` 改名为 `main`：

~~~sh
git branch -m next main
~~~

如果本地还有未推送的提交，先确认它们都在 `main` 上；备份 bundle 可用于回滚。

### 7.3 重配 remote

~~~sh
# 原来的 origin（GitHub fork）改名为 github
git remote rename origin github

# CNB 作为新的 origin
git remote add origin https://cnb.cool/<org>/<repo>

# 上游只读
git remote add upstream https://github.com/djkcyl/farwing

# 只取上游 next，不取它的 main
git fetch upstream next
~~~

CNB 的 Git 认证：用户名固定 `cnb`，密码是访问令牌。不要把令牌写进命令历史或本文档；用系统的 Git credential manager 或临时 `GIT_ASKPASS`。

### 7.4 第一次推送 CNB

CNB 仓库建议先建成空仓库（不要初始化 README），避免首次 push 冲突。

~~~sh
git push -u origin main
~~~

注意：

- **不要**把上游 tag 一起推进 CNB 的 `v*` / `v*` 命名空间；当前本地没有 tag，正好干净。
- 如果以后要保留上游 tag，用 `refs/tags/upstream/...` 单独命名，不要占用 fork 的发布 tag。
- 不要用 `git push --mirror` 第一次推 CNB：它会把 remote-tracking refs 等也带过去，容易产生意外分支。

### 7.5 CNB 仓库设置

在 CNB 网页端完成：

1. **默认分支设为 `main`**；
2. **保护 `main`**：
   - 禁止直接 push；
   - 禁止 force push；
   - 要求 PR；
   - 要求状态检查通过；
   - 建议要求 1 个 approval（即使只有你自己，也保留流程）；
3. **允许自动触发**（仓库设置 → 云原生构建）；
4. 创建**密钥仓库**，后续放 GitHub PAT、签名证书、Android keystore；
5. 配置 **web trigger** 权限（owner/master）；
6. 确认 cron 的负责人不会被移出仓库（cron 以最后修改配置的人身份执行）。

### 7.6 GitHub 只读镜像

用现有的 `ChenXu233/farwing` fork 作为镜像：

~~~sh
# 把 CNB 的 main 推到 GitHub 的 main
git push github main

# 只推 fork 自己的 tag；没有就先不推
git push github --tags
~~~

GitHub 侧：

- 默认分支设为 `main`；
- 仓库描述写 “read-only mirror of CNB; issues/PRs are not monitored”；
- 关闭 Issues/Wiki；
- PR 可以保留但明确不处理，或通过设置限制交互；
- 不要开启 GitHub → CNB 的反向同步。

### 7.7 最小 CI 的顺序

不要一上来就开自动 tag/release。按这个顺序：

1. **CNB Linux 检查**：fmt、协议测试、服务端测试、网页端 check/build；
2. **GitHub Actions Windows 手动构建**：先手动触发一次，确认能产出 exe；
3. **CNB 同步 dry-run**：每周只出报告，不自动开 PR；
4. **CNB 发布 dry-run**：用 `v0.1.0`/tag 走一次“构建 → 下载 → 组装 → Release”；
5. 全部稳定后，再开每周自动同步 PR 和 release train。

### 7.8 验收标准

切换完成的标志：

- [ ] CNB `main` 是默认分支，且受保护；
- [ ] `origin` = CNB，`github` = 只读镜像，`upstream` = djkcyl/farwing；
- [ ] 本地只有 `main` 作为工作分支，`next` 不再作为本地默认；
- [ ] GitHub `main` 与 CNB `main` 一致；
- [ ] 没有把上游 tag 混进 fork 的发布 tag；
- [ ] Linux CI 能在 PR 上跑；
- [ ] GitHub Actions 能手动产出一个 Windows artifact；
- [ ] CNB 能用该 artifact 组装出一次完整 Release（可以先不公开）。

### 7.9 回滚

- 本地回滚：从 `../farwing-before-cnb.bundle` 恢复，或把 remote 改回 GitHub；
- CNB 侧：仓库是新增的，不影响 GitHub 原仓库；
- GitHub 镜像：可以强制重置回 CNB 的某个 commit；
- 不要改写 `djkcyl/farwing` 上游。

### 7.10 当前执行状态（2026-12-02）

已完成：

- CNB 仓库 `ChenXu233/farwing` 已存在（Public），`main` 已推送；
- CNB 默认分支为 `main`（`git get-head` 确认）；
- 本地分支已由 `next` 改名为 `main`，跟踪 `origin/main`；
- 本地 remote 已调整为：
  - `origin` = `https://cnb.cool/ChenXu233/farwing`
  - `github` = `https://github.com/ChenXu233/farwing`
  - `upstream` = `https://github.com/djkcyl/farwing`
- GitHub 镜像已推送 `main`，保留原有 `next`；
- CNB 构建设置：`auto_trigger=true`、`cron_auto_trigger=true`；
- CNB PR 设置允许 merge commit / squash / rebase（同步 PR 应选 merge commit）；
- 已落地 `.cnb.yml`：Linux 协议测试、服务端测试、网页检查；
- 首次 CNB 构建成功（`cnb-4l9-1k8qt5nkk`，协议/服务端/网页全部通过）；
- 已落地 `.github/workflows/windows-build.yml`：Windows 客户端 + 服务端构建并上传 artifact；
- 已落地 `scripts/ci/sync_upstream.py`：每周一 03:00 自动 merge `upstream/next`，持久化 rerere、应用 resolution ledger、冲突时 abort + 开 Issue，成功时 push `automation/upstream-sync` 并创建/更新 PR；
- 已落地“同步上游”CNB 手动按钮（dry-run / merge）；
- 已用临时仓库验证 clean merge、冲突 abort、ledger 自动解决、rerere 重放；
- 第二次 CNB 构建 `cnb-b8s-1k8qts8mf` 也全部通过（服务端测试约 6.8 分钟）；
- 本地 dry-run 验证结果：上游 `next` 与 CNB `main` 当前没有新提交，报告为 clean；
- 当前 `main` HEAD 为 CI 提交（以 `git log` 为准）。

可选/后续：

- **CNB `main` 分支保护未配置**。这是可选项，不是本次“切换主战场”的必要步骤；CLI 的创建请求返回 403，未产生任何变更。若以后想启用，再到 CNB 仓库设置 → 分支保护手动创建：
  - 匹配 `main`；
  - 禁止直接 push、禁止 force push；
  - 要求通过 PR；
  - 状态检查等 CI 就绪后再勾选；
  - **不要**勾选“仅允许线性提交”，因为同步 PR 必须保留 merge commit。
- GitHub 镜像默认分支已改为 `main`；
- GitHub Actions Windows 构建已跑通：首次冷构建 35m44s，产物约 40MB；
- 已加 `Swatinem/rust-cache@v2`：第一次带缓存运行保存约 921MB；第三次运行命中 878MB 缓存，耗时 19m43s（冷构建 35m44s）；
- `packaging/release/build.py` 已改为从根 `Cargo.toml` 读版本；README/GUIDE/linux-README 改成 `{version}` 占位符；已用真实 Windows 产物 + 占位 Linux 服务端做过一次完整打包测试，版本替换正确；
- 已落地 `scripts/ci/prepare_release.py`：版本 bump、提交、推送 release 分支、创建 PR；
- 已落地 `.cnb/web_trigger.yml` 的“准备发布”按钮（patch/minor/major）；
- 已落地 `scripts/ci/auto_tag.py` 和 `auto-tag-release` 流水线：仅在 `chore(release): vX.Y.Z` 提交上创建 tag；
- 已落地 tag 发布流水线：版本校验 → 网页构建 → Linux x86_64/aarch64 服务端 → 按 CNB 提交 SHA 触发 GitHub workflow → 下载 Windows artifact → 打包 → CNB Release；
- 发布流水线通过 `imports` 引用 `https://cnb.cool/ChenXu233/secrets/-/blob/main/remote-software-gh-wrokflow-token.yml`；
- 已用 `v0.1.0` 实测通过：CNB 构建 Linux 服务端、按提交 SHA 触发 GitHub Windows 构建、下载 artifact、打包并发布 CNB Release；
- 发布页：`https://cnb.cool/ChenXu233/farwing/-/releases/tag/v0.1.0`；产物 unsigned；
- 分析文档仍是未跟踪文件，未提交。

---

## 附录 A：术语

| 术语 | 说明 |
| --- | --- |
| Merge-forward | 用 merge 把上游持续合进 fork，保留上游父提交 |
| Cherry-pick / patch | 只摘取部分上游提交，生成新 SHA |
| Rebase | 把 fork 提交重放到上游新基线上，重写 SHA |
| rerere | Git 的 reuse recorded resolution，记录冲突块及解决结果 |
| Resolution ledger | 本仓库维护的冲突解决账本，按 blob 三元组匹配 |
| Release train | 固定节奏准备版本、合并发布 PR、自动 tag、构建发布 |
| PWA | 渐进式 Web App，可添加到主屏幕 |
| MediaCodec | Android 硬件编解码 API |
| MediaProjection | Android 屏幕采集 API |

## 附录 B：参考

- 上游仓库：https://github.com/djkcyl/farwing
- 上游平台适配讨论：https://github.com/djkcyl/farwing/issues/5
- 本仓库协议规范：`docs/protocol/farwing-protocol.md`
- 本仓库触控/笔设计：`docs/protocol/touch-pen-brief.md`
- 本仓库服务端构建：`server/README.md`
- 本仓库系统身份：`docs/dev/identity.md`

---

> 本文档是未提交的分析稿；后续确认方向后，再拆成可执行的 `.cnb.yml`、同步脚本和 Android 工程计划。
