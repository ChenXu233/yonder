# Yonder Server {version}（Linux）

Yonder · 彼方服务端构建自提交 `{commit}`。程序静态链接，不依赖发行版的系统库。

服务名为 `yonder-server`。为兼容已有数据，系统用户仍为 `farwing`，数据目录仍为 `/var/lib/farwing-server`。如已安装 `farwing-server`，请先运行 `sudo systemctl disable --now farwing-server`，避免两个进程同时打开同一数据库。

```sh
sudo sh install.sh            # 安装或升级，监听 TCP 443
# 如需改用其他端口，可改为运行 sudo sh install.sh --port 8443
```

首次安装后按终端提示，用浏览器打开 `https://<服务器的域名或 IP>/setup` 完成初始化。若指定了其他端口，请在地址中带上端口号。详见完整包中的 `GUIDE.md`。

| 文件 | |
| --- | --- |
| `install.sh` | 安装 / 升级脚本（systemd） |
| `yonder-server.service` | systemd 服务 |
| `x86_64/yonder-server`、`aarch64/yonder-server` | 服务端程序 |
| `SHA256SUMS.txt` | 校验值 |

不用脚本时，也可以直接运行 `./x86_64/yonder-server`：监听 TCP 8443，数据保存在程序旁边的 `data` 目录，初始化码打印在终端里。
