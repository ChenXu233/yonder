# AGENTS.md

> **状态**：现行
> **日期**：2026-12-23
> **读者**：在本仓库工作的 AI agent 与贡献者
> **上游材料**：FORK.md、docs/distro/ownership.md、README.md、AGENT.md

本仓库是 Farwing 的修改版发行分支，上游为 https://github.com/djkcyl/farwing 。
本文件只写“不加就会出错”的规则；细则一律给指针，不复制。

## 1. 先读

- 改动归属与代码归属：docs/distro/ownership.md（唯一归属）
- 身份、许可与品牌：FORK.md
- 构建、运行与测试命令：README.md 与 server/README.md（命令只在这两处维护）
- 改 Android 交互/触控/键盘/登录前先看任务拆解与进度：docs/dev/android-wbs.md（WBS 唯一状态表）

## 2. 改动去向

改动归谁维护、放在哪里，以 [改动归属](docs/distro/ownership.md) 为准。先尝试提交上游 Farwing；不要把核心代码当成默认去处。

## 3. 硬规则

- 私有扩展、私有 ABI、与上游互通、改动可追溯的硬规则见 [改动归属](docs/distro/ownership.md) §2。
- 同步用 merge-forward：同步 PR 不合 squash；能合并上游 PR 原 SHA 时优先原 SHA。

## 4. 同步纪律

- 同步脚本：scripts/ci/sync_upstream.py；冲突解法记录在 .cnb/upstream/resolutions.json。
- 同步后至少跑：协议测试、服务端测试（server/ 下 cargo test）、客户端
  cargo fast-test --lib、网页端检查（见 server/README.md）。
- 上游实现落地后，删除本地对应补丁，并把该条记录标记为 sunset。

## 5. 代码与文档冲突

先判定方向，再动手：

- 代码偏离了意图 → 修代码；必要时提 issue 或补决策记录。
- 文档过期 → 直接覆盖成当前状态，不留“勘误”。

不要默认任何一方为准。

## 6. 文档规则

- 一个事实只有一个家；第二个副本必须改成链接。
- 只描述 HEAD；历史交给 git。唯一例外是 ADR 决策记录：它记的是某一天决定了什么，
  正文不改，只改状态（决策状态与实施状态两轴）。
- 新增文档前先问“能不能折进已有文档的一节”，默认答案是折进去。
- 不建空目录；不写 changelog、TODO、“以前是/已改成”。
- 规则要么可判，要么不写；能结构强制的优先用结构强制。

## 7. 插件

- 清单可声明 roles（controller / host / server / web）；未声明按 controller 处理。
- 双端插件是 feature bundle：一个 feature id + 版本 + 按 role 的产物，靠 HELLO 能力协商配对。
- 信任分级：内置、精选、本地。前两类随版本发布并签名；本地插件默认关闭并提示。
- 被控端与服务端插件不得由远端用户安装；服务端插件仅管理员安装。
- 插件不得绕过 caps、lease 与其他权限检查。

## 8. 提交与发布

- 提交前缀沿用现有风格（ci:、feat:、fix:、docs:、chore:）；自动打 tag 只认
  chore(release): vX.Y.Z。
- LICENSE、THIRD_PARTY_NOTICES、上游版权头不得删除或改写。
- 上游 docs 不要复制成第二份；引用用相对链接。
