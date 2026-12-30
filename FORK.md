# Yonder（彼方）发行版

> **状态**：现行
> **日期**：2026-12-17
> **读者**：用户、合规审阅者、贡献者
> **上游材料**：README.md、LICENSE、THIRD_PARTY_NOTICES、docs/distro/ownership.md

Yonder is an independently maintained distribution and modified fork of Farwing (https://github.com/djkcyl/farwing), maintained by
ChenXu233. It is not affiliated with or endorsed by the original authors.
Changes since 2026-12-01: platform ports, distribution packaging and CI, and curated
plugins. Corresponding source: https://cnb.cool/ChenXu233/yonder

## 1. 这是什么

- 上游：Farwing，https://github.com/djkcyl/farwing ，AGPL-3.0-only。
- 本仓库为 Yonder（彼方）发行版。主仓在 CNB（https://cnb.cool/ChenXu233/yonder），
  GitHub 是只读镜像（https://github.com/ChenXu233/yonder）。
- 改动归属：见[《改动归属》](docs/distro/ownership.md)。协议保持与上游
  兼容；带私有扩展时按能力协商降级，不与上游分叉协议。
- 发行品牌为 Yonder（彼方），标语为“心向彼方，振翅翱翔”。图形与派生资源的唯一入口见 [品牌素材](docs/brand-assets.md)。
- “Yonder 官方维护”与“Yonder 精选”指本发行版维护者负责的插件，均不表示 Farwing 上游官方维护或认可。
- 发布标签由本仓库独立维护，只标记 Yonder 的发布提交；不导入、不跟随上游标签，也不随上游版本号变化。上游同步只读取上游分支。

## 2. 修改说明（AGPL §5）

自 2026-12-01 起的修改如下；完整历史见仓库 `git log`。

| 日期 | 修改 |
| --- | --- |
| 2026-12-01 | 建立修改版仓库；CNB 为主仓，GitHub 为只读镜像 |
| 2026-12-02 | 增加 CNB 与 GitHub 的构建、同步与发布流水线 |
| 2026-12-03 | 合并上游 PR #33（Linux 主控预览）；加入发行版文档 |
| 2026-12-16 | 采用 Yonder（彼方）品牌与单翼毕方标志，统一多端展示、应用身份和发行产物 |
| 2026-12-17 | 主仓与 GitHub 镜像更名为 yonder；发布标签独立维护，不镜像上游标签 |
| 2026-12-30 | 同步上游 `next`（Farwing 0.2.5–0.2.7）：采用 `apps/desktop` / `apps/linux` 共享结构；旧 Linux 预览补丁 YD-003 与画质补丁 FW-010 已由上游实现并标记 sunset |

上游版权声明、LICENSE 与 THIRD_PARTY_NOTICES 保持原样。

## 3. 对应源码（AGPL §13）

通过网络使用本发行版提供的服务时，可从以下位置获取对应源码：

- 仓库：https://cnb.cool/ChenXu233/yonder
- 版本源码：每个 Release 附带对应 tag 的源码归档；标签使用小写 `v`（如 `v0.1.0`），由本仓库独立维护，不导入上游标签。

## 4. 许可

- 本项目沿用 AGPL-3.0-only，见 LICENSE。
- 第三方组件与派生代码保留各自许可，见 THIRD_PARTY_NOTICES 与各目录下的许可文件。
- 分发二进制时须同时提供对应源码。

## 5. 商标与品牌

- “Farwing”名称与上游图标归上游作者所有，本项目不主张商标权。
- 发行版使用独立的 Yonder 名称与单翼毕方图标，保留“基于 Farwing”的说明。
- 协议、插件 ABI、驱动及数据兼容标识不因品牌更名而改变，具体保留项见 [系统组件身份](docs/dev/identity.md)。
- 不暗示本项目是上游官方版本，或获得上游背书。
