# Yonder 品牌素材

Yonder 的中文名为“彼方”，标语为“心向彼方，振翅翱翔”。品牌关系与来源说明以 [FORK.md](../FORK.md) 为准。

## 图形与配色

主图为单翼侧飞的毕方，身体向上转 24 度，燕尾分叉，头喙与躯干使用同一青色剪影。眼睛、异色喙和另一片独立翅膀均不绘制。派生图标仅调整画布与分辨率，保持选定轮廓。

青色为 `#009993`，火翼使用 `#F44430`、`#FF761F` 与 `#FFBC36`。浅底字标为 `#102C40`，深底字标为 `#F4F7FB`。

| 素材 | 用途 |
| --- | --- |
| [`assets/brand/yonder-mark.svg`](../assets/brand/yonder-mark.svg) | 彩色图形源文件 |
| [`assets/brand/yonder-mark-1024.png`](../assets/brand/yonder-mark-1024.png) | 透明底图形，供网页和移动端派生资源 |
| `assets/icon.ico`、`assets/icon-256.png` | 程序、窗口、任务栏与快捷方式 |
| `assets/tray/{light,dark}-{idle,controlled,disabled}.ico` | 浅色与深色任务栏的待机、有人连接和禁用状态；连接状态保留红点，禁用状态使用灰色 |
| `assets/brand/mark.png` | 白色图形遮罩，供单色窗口标题等位置着色 |
| `assets/brand/wordmark.svg`、`wordmark.png` | Yonder 英文字标的路径源文件与白色遮罩 |
| `assets/brand/horizontal-light.svg`、`horizontal-dark.svg` | 带英文字标的浅底与深底横标 |

网页标志和图标在 `server/web/public/`，Android 的启动图标在 `android/native/`。这些资源均由相同源图派生。

## 重建素材

[`scripts/brand/generate.py`](../scripts/brand/generate.py) 使用 Pillow 和 Chromium 或 Edge，将源 SVG 生成透明 PNG、多尺寸 ICO 与横标。普通应用构建直接使用已提交资源，无需运行图形生成器。

构建、校验与字形重建命令集中在 [README 的品牌资源维护](../README.md#品牌资源维护)。

字标由 Inter Bold 的字形轮廓生成，实际渲染不依赖系统字体。需要重新生成字形轮廓时，按上述维护入口提供字体文件。字体来源为 [Google Fonts 的 Inter](https://github.com/google/fonts/tree/main/ofl/inter)，许可见 [`assets/fonts/Inter-OFL.txt`](../assets/fonts/Inter-OFL.txt)。现有上游字体许可另行保留。
