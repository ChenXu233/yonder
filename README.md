<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/horizontal-dark.svg">
    <img alt="Yonder · 彼方" src="assets/brand/horizontal-light.svg" width="380">
  </picture>
</p>

# Yonder · 彼方

**心向彼方，振翅翱翔**

Yonder（彼方）是基于 [Farwing](https://github.com/djkcyl/farwing) 的独立多平台发行版，提供可自建的远程控制与桌面串流体验。Farwing 提供核心与协议，Yonder 负责平台适配、打包与安装更新。

本发行版由 ChenXu233 维护，与 Farwing 上游无隶属关系，也不表示获得上游背书。来源、许可与品牌边界见 [FORK.md](FORK.md)，改动归属见[《改动归属》](docs/distro/ownership.md)。

当前提供 Windows 客户端、Linux 主控预览、[Android 主控](android/README.md) 和自建的 **Yonder Server**。桌面、Android 与网页端共享 **Farwing Protocol**，协议版本和能力按协商结果保持互通。

| 组件 | 位置 | 说明 |
| --- | --- | --- |
| Yonder Client | 仓库根目录 | Windows 主控、被控及远程协助 |
| Yonder Linux | [`apps/linux/`](apps/linux/) | Linux 主控预览 |
| Yonder Android | [`android/`](android/README.md) | Android 主控，支持触摸、键鼠与输入法 |
| Yonder Server | [`server/`](server/README.md) | Rust 服务端：HTTPS 管理面、WSS 在线与会话协调、SQLite、TURN 凭据与可选内置 STUN/TURN；自带网页端（用户中心、管理后台、浏览器里的远程桌面） |
| Farwing Protocol | [`docs/protocol/`](docs/protocol/farwing-protocol.md)、[`crates/protocol`](crates/protocol) | 客户端与服务端共享的协议规范与线上类型 |

媒体通过 WebRTC 端到端传输（DTLS-SRTP），中继使用标准 TURN，服务端不接触、不重编码音视频。

项目的目标与方向见 [docs/vision.md](docs/vision.md)。[客户端使用说明](docs/client-usage.md) 与 [系统组件身份](docs/dev/identity.md) 记录命令、数据目录及兼容标识。

当前分支使用 **Farwing Protocol 3**，客户端与服务端须使用同一版本。旧版数据库没有迁移路径。早期迁移记录见 [docs/migration-status.md](docs/migration-status.md)，会话设计见 [docs/protocol/v2-design.md](docs/protocol/v2-design.md)；具体协议版本以 [`crates/protocol`](crates/protocol) 的定义为准。

## 快速开始

1. 部署服务端（详见 [server/README.md](server/README.md)）：运行 `yonder-server`，用浏览器打开 `https://<服务器>:8443/setup`，输入控制台打印的初始化码，创建管理员并完成设置，然后在网页端创建账号或生成邀请码。

   浏览器打开 `https://yonder.example.com:8443/` 即为网页端：管理员可以在“管理”中创建账号、生成邀请码、查看设备与会话、发布客户端更新；所有账号可以管理设备与好友，并在浏览器中连接自己或好友共享的设备（按授权观看与控制）。

2. 在 Windows 上运行 `Yonder.exe`，填写服务器地址（自签名证书需核对并信任指纹），用管理员创建的账号登录。命令行方式：

   ```powershell
   Yonder.exe server set yonder.example.com:8443 --pin <证书 SHA-256 指纹>
   Yonder.exe login --username alice
   Yonder.exe devices
   Yonder.exe connect --device-id <设备ID>
   ```

完整用法（被控、远程协助、多实例 profile）见 [docs/client-usage.md](docs/client-usage.md)。

## 能力

以下是 Windows 客户端与网页端的功能。Linux 主控预览的范围见下方构建说明。

- 账号与设备管理、在线状态、设备改名/移除、壁纸、同账号设备互访、好友与按设备授权、多人同时连接
- 远程协助：9 位设备号 + 验证码 / 本机确认 / 验证码加确认，游客协助，最近与收藏
- 局域网发现、地址直连与配对（不经服务器）
- 音视频串流：H.264 / H.265 / AV1、硬件与软件编解码、HDR、多显示器、显示设置、虚拟屏、本地比例拉伸（不修改远端分辨率）；全屏时悬停顶部展开操作栏；桌面声音与仅音频连接
- 远程输入（键鼠）、麦克风与虚拟声卡、剪贴板、文件传输、拖放、批注
- 端口转发（TCP/UDP）、远程电源操作与网络唤醒、无人值守、后台服务、安装与更新
- 服务端网页端：用户中心、管理后台（账号、邀请码、设备、会话、更新公告、在线设置、审计日志、管理员二次验证），以及浏览器远程桌面（账号设备、好友共享设备、短号 + 访问码的访客；观看，按授权的键鼠、剪贴板、文件与麦克风），见 [docs/web-console.md](docs/web-console.md)

虚拟显示、输入和音频驱动为可选组件，沿用 Farwing 的设备名称和硬件标识。Windows 客户端内嵌签名驱动包，安装时需要单独授权，详见下文“驱动”。

## 构建客户端

### Windows

需要 Windows 10/11 x64、Rust stable（MSVC，开发使用 1.95）、Visual Studio C++ 构建工具、Windows SDK、CMake 和 NASM，命令行工具需加入 PATH。

```powershell
cargo build --release          # 产物 target\release\Yonder.exe
cargo dist                     # 打包单文件 EXE，产物在 target\dist\
cargo dist --native            # 仅构建原生 EXE
cargo fast                     # 本地迭代，产物 target\fast\Yonder.exe
cargo fast-test --lib          # 本地迭代的单元测试
```

`release` 为了保持验证过的代码生成，主 crate 只用一个代码生成单元，改动一处也要重新优化整个 crate（约 9 分钟）。`cargo fast` 使用继承 `release` 的 `fast` 配置：并行代码生成、增量编译，并用 Rust 自带的 `rust-lld` 链接，改动一处后重编约 20 秒；测试与自查用它，发布包仍用 `cargo dist`。（mold 只支持 Linux；时间主要花在编译主 crate，链接只占 2 秒左右。）服务端同样提供 `cargo fast`（不做 LTO，改动一处约 5 秒）。

### Linux 主控预览

在 [Package Yonder](https://github.com/ChenXu233/yonder/actions/workflows/package.yml) 中选 `linux-client` 可直接下载 Linux x86_64 主控压缩包（`Yonder-v<版本>-linux-x86_64.tar.gz`）。解压后进入目录，运行 `sha256sum -c SHA256SUMS.txt` 校验文件，再运行 `./Yonder`。发布包在 Ubuntu 24.04 构建。

在 x86-64 Linux 上使用 Rust stable、C/C++ 工具链、CMake、NASM、`pkg-config` 和 ALSA 开发库构建：

```sh
cd apps/linux
cargo build --locked --release --bin Yonder
./target/release/Yonder
```

桌面界面需要 X11 或 Wayland、OpenGL；账号和设备身份使用系统的 Secret Service（如 GNOME Keyring 或启用 Secret Service 的 KWallet）。中文设备名需要系统安装 CJK 字体。账号连接使用同版本的 Yonder Server，自签证书需核对 SHA-256 指纹。也可以从未登录的设备中心使用短号协助、地址直连或局域网配对。

命令行用 `./target/release/Yonder --help` 查看。`server probe <地址>` 查看服务器证书，`server set <地址> --pin <指纹>` 保存自签服务器，`login --username <用户名>` 登录，`devices` 列出设备，`connect --device-id <设备ID>` 打开观看窗口。

Linux 主控支持桌面和声音、键鼠、串流设置及多屏观看。登录后可在设备详情打开「文件传输」，浏览本机和被控端目录，上传、下载并管理传输队列。支持通过 VA-API 硬解 H.264 8-bit 4:2:0；需要可访问的 DRM render node 和对应显卡驱动。x86-64 仍提供 H.264 / AV1 的 8-bit 4:2:0 或 4:4:4 软件解码，软解协商上限为 1080p。Linux 被控、H.265 和 HDR 待移植。

设备中心会同步在线状态、设备分组和详情。全屏工具栏悬浮在画面上方，移到顶部手柄可展开。切换设备时，原窗口保留到新窗口开始显示画面；切换失败或取消时可以继续使用原设备。

开启键鼠控制后，将鼠标放在远端画面内，`Ctrl+C`、`Ctrl+X` 和 `Ctrl+V` 使用远端设备的剪贴板。本地输入框仍使用 Linux 剪贴板。

Linux 主控的剪贴板支持纯文本、HTML、RTF、图片和文件。自动同步默认开启，按远端设备保存；「高级设置 → 获取被控剪贴板」可在仅观看时取回当前内容。支持 X11 和提供剪贴板数据控制协议的 Wayland。接收文件需要可用的 FUSE，实际粘贴时读取文件内容。跨桌面文件拖放待适配。

服务端是独立的 Cargo 工作区，构建方法见 [server/README.md](server/README.md)。

### 跨平台验证

CNB 的推送与 PR 检查分别运行 [Linux 主控构建与测试、Android 宿主机测试、公共库测试](scripts/ci/check_client.sh)。镜像主线的[平台工作流](.github/workflows/platform-checks.yml)单独验证 Windows 客户端及 Android ARM64 原生库。Android 的设备验收见[主控接入与验收](docs/dev/android-controller-plan.md)，跨端依赖见[客户端接入边界](docs/dev/client-core-plan.md)。

### 品牌资源维护

应用构建使用仓库中的已生成图形。维护图标时需要 Python 3、Pillow，以及 Chromium 或 Edge。选定图形、派生资源和字体许可见 [品牌素材](docs/brand-assets.md)。

```sh
python scripts/brand/generate.py --browser <Chromium或Edge可执行文件>
python -m unittest discover -s scripts/brand -p "test_*.py" -v
```

重新生成英文轮廓字标时，额外安装 fontTools，并为生成器附加 `--font <Inter变量字体.ttf>`。普通构建和图标重采样无需字体文件。

### 上游同步与补丁复核

在完整克隆中使用 Python 3.11+ 和 Git。先更新要比较的引用；[补丁脚本](scripts/ci/patches.py)只读当前工作树的[登记表](docs/distro/patches.toml)和指定的 Git 提交，不会自行拉取、合并或改写状态。

```sh
python scripts/ci/patches.py --check
git fetch upstream next
git fetch origin
python scripts/ci/patches.py
python scripts/ci/patches.py --head origin/automation/upstream-sync --since origin/main --cnb
python -m unittest scripts.ci.test_patches -v
```

CNB 在主线推送和 PR 上用 `--check` 离线核对登记、提交与来源路径。上游同步预演列出上游改动和冲突涉及的补丁；实际合并后还报告迁移、回退与清理提示。

`--head` 默认 `HEAD`，`--upstream` 默认 `upstream/next`。`--since` 应是目标的祖先，用于缩小待审提交范围和追踪迁移路径。同步分支落后于主线时，先在独立工作树试合，再把 `--head` 指向试合提交。`--cnb` 需要已登录的 CNB CLI 和 Git 仓库读取权限；省略后可离线运行。`--json` 输出完整报告，`--limit` 只限制文本中的提交条数。登记错误或查询失败会返回非零；[评审提示及合并判断](docs/distro/ownership.md#同步评审)由维护者复核。

## 用 GitHub Actions 打包

正式发行由 CNB 在 `v*` 标签上构建并发布到 [Yonder 发布页](https://cnb.cool/ChenXu233/yonder/-/releases)；下面的 GitHub Actions 工作流用于在镜像仓库按需构建和下载产物，不创建标签或发布 Release。

打开 [Package Yonder](https://github.com/ChenXu233/yonder/actions/workflows/package.yml)，点击 **Run workflow**，选择 `main` 分支，再从 **打包内容 / Package** 下拉框选择目标。

| 选项 | 下载内容 |
| --- | --- |
| `all`（默认） | 以下全部五项产物 |
| `bundle` | 沿用原目录结构的完整 ZIP，内含 Windows 客户端、Windows 服务端、双架构 Linux 服务端包、文档和校验清单 |
| `windows-client` | Windows x64 单文件客户端 |
| `linux-client` | Linux x86_64 主控预览包，含程序、使用说明、许可证和 SHA-256 清单 |
| `windows-server` | 内嵌 Web 控制台的 Windows x64 服务端 |
| `linux-server` | Linux x86_64 与 ARM64 静态服务端、内嵌 Web 控制台和安装脚本 |

选择单项只构建该项所需的组件。Linux 主控独立下载，完整 ZIP 保持原布局。需要服务端时，所有服务端共用同一次 Web 构建。下载任务摘要中的文件，产物保留 14 天。`build-` 开头的中间文件保留 1 天。工作流不创建标签或发布 Release。

本地已有编译产物时可运行 `python packaging/release/build.py` 生成完整 ZIP 和 Linux 服务端包。加 `--target linux-client` 或 `--target linux-server` 可单独生成对应的压缩包。五种产物都可以用 `python packaging/release/verify.py <文件路径>` 单独校验。完整 ZIP 会校验内含的 Linux 服务端包。同目录下还有同版本的 Linux 服务端包时，脚本也会检查两份文件是否完全一致。

## 驱动

虚拟显示、输入与虚拟声卡驱动的源码在 [`drivers/`](drivers/README.md)，其硬件 ID、设备名与接口 GUID 见 [docs/dev/identity.md](docs/dev/identity.md)。仓库的 [assets/drivers/](assets/drivers/) 提供项目自签名驱动包和公钥证书。Windows 客户端构建会嵌入这些文件。自行修改驱动时，按驱动说明用 WDK 构建并重新签名。未嵌入驱动包的构建中，相关安装入口会提示该构建未包含驱动，其余功能不受影响。

## 文档

- [客户端使用说明](docs/client-usage.md)
- [服务端部署与管理](server/README.md)；[网页端](docs/web-console.md)
- [Farwing Protocol 规范](docs/protocol/farwing-protocol.md) 与 [对端消息定义](docs/protocol/peer-messages.md)；[v2 设计与决策记录](docs/protocol/v2-design.md)
- [迁移状态与验证结果](docs/migration-status.md)
- [系统组件身份](docs/dev/identity.md)
- [改动归属与上游回馈](docs/distro/ownership.md) · [补丁登记表](docs/distro/patches.toml)
- [新平台接入说明](docs/dev/new-platform.md) · [解耦收尾审计](docs/dev/decoupling-closeout.md) · [仓库开发约束](AGENT.md)

## 许可与来源

Yonder 沿用上游的 [AGPL-3.0-only](LICENSE) 许可。上游版权、许可文件和第三方声明均予保留。对应源码与分发说明见 [FORK.md](FORK.md)。

第三方代码及其派生部分保留各自的许可（FFmpeg 派生部分为 LGPL-2.1-or-later，rav1d/dav1d 为 BSD-2-Clause 等），详见 [THIRD_PARTY_NOTICES](THIRD_PARTY_NOTICES) 与各目录下的许可文件。


## 鸣谢

- [SudoVDA](https://github.com/SudoMaker/SudoVDA) 与 [Microsoft Windows Driver Samples](https://github.com/microsoft/Windows-driver-samples)：虚拟显示驱动的源码基础，以及虚拟音频驱动的示例参考。
- [FFmpeg](https://ffmpeg.org/)：视频编解码基础算法及硬件解码适配。
- [rav1d](https://github.com/memorysafety/rav1d) / dav1d：AV1 软件解码核心及 SIMD 实现。
- [Cisco OpenH264](licenses/openh264-algorithms.txt)：软件编码器的码率控制、屏幕变化检测与运动搜索等算法参考。
- [WebRTC](https://webrtc.googlesource.com/src/+/refs/branch-heads/5481/)、[WebRTC-rs](https://github.com/webrtc-rs/webrtc) 与 [goog_cc](https://github.com/kixelated/goog_cc)：实时传输、音频接收处理与拥塞控制基础。
- Opus / [SpeexDSP](crates/audio/src/COPYING.SpeexDSP)：音频编解码与重采样算法。
- egui / [egui-directx11](https://github.com/NekomaruQwQ/egui-directx11)：图形界面与渲染基础。
- [coturn](https://github.com/coturn/coturn) 与 [webrtc-rs turn](https://github.com/webrtc-rs/webrtc)：TURN 中继（外部部署或服务端内置）。

完整的第三方来源与许可说明见 [THIRD_PARTY_NOTICES](THIRD_PARTY_NOTICES)。
