# 一键安装（员工电脑：Mac / Windows）

员工不需要装任何开发工具，也不需要自己构建镜像：下载一个安装包，双击，装完浏览器里就打开控制台。

| 系统 | 安装包 | 要求 |
| --- | --- | --- |
| Windows 10/11 64 位 | `FuryWeb-Setup-<版本>-x64.exe` | 不需要管理员；没有 WSL 2 时安装它要一次管理员授权并重启 |
| macOS 11 及以上（Apple 芯片和 Intel 通用） | `FuryWeb-<版本>-macos.pkg` | 安装时输入一次本机密码 |

安装包从 GitHub Release 下载（`.github/workflows/web-release.yml` 在发布 Release 时自动生成，并附带 `.sha256`）。

## 安装程序做了什么

1. **控制台程序**：`fury-agent` 和无窗口启动器 `fury-web`。
   - Windows：装到 `%LOCALAPPDATA%\Programs\FuryWeb`（按用户安装）。
   - macOS：`/Applications/Fury Web.app`。
2. **桌面图标**和开始菜单 / 启动台入口：点它运行 `fury-agent web open`，控制台没在运行就先启动，再用默认浏览器打开控制台页面（地址里带密钥，不用手动复制）。
3. **登录时自动启动**：后台启动控制台，不打开页面。
   - Windows：`HKCU\Software\Microsoft\Windows\CurrentVersion\Run\FuryWeb`
   - macOS：`~/Library/LaunchAgents/dev.fury.web.plist`
4. **Docker Desktop**（可以取消勾选；已安装时跳过）：从 Docker 官网下载并静默安装。
   - Windows：`Docker Desktop Installer.exe install --quiet --accept-license --user`（按用户安装，不需要管理员）。没有 WSL 2 时先弹管理员授权运行 `wsl --install --no-distribution`，装完需要重启电脑。
   - macOS：按处理器下载 `Docker.dmg`，运行其中的 `install --accept-license --user=<当前用户>`。
5. **镜像不在安装包里**（浏览器镜像约 3 GB）。第一次打开控制台时，页面顶部的“首次使用”面板会自动启动 Docker Desktop、下载镜像并显示进度，完成后提示“环境准备完成”。下载在后台进行，可以关掉页面。

> **Docker Desktop 的许可**：安装即同意 Docker 订阅服务协议。个人、教育、非商业用途，以及员工少于 250 人且年收入低于 1000 万美元的公司可以免费使用；超过的公司需要为使用它的员工购买 Docker 付费订阅。安装程序在安装 Docker 前会显示这段说明。

## 镜像从哪里来

控制台从 `ghcr.io/<仓库所有者>/fury-web-relay:<版本>`、`ghcr.io/<仓库所有者>/fury-web-camoufox:<版本>`（amd64 和 arm64 都有）和 `ghcr.io/<仓库所有者>/fury-web-chromium:<版本>`（Chrome 内核，只有 amd64）拉取，拉下来后打上本地名 `fury-web-relay:latest`、`fury-web-camoufox:latest`、`fury-web-chromium:latest`，其余代码和自己构建镜像时完全一样。

第一次打开控制台时三个镜像都会下载，Chrome 内核镜像解压后约 2.5 GB。Apple 芯片的 Mac 也下载 amd64 版本，由 Docker Desktop 转译运行；设置里的“Use Rosetta for x86_64/amd64 emulation on Apple Silicon”要保持开启，关掉后会退回到更慢的 QEMU。

- 版本就是控制台自己的版本。升级安装包后，面板会把旧版本的镜像标成“新版本”并自动下载。已有环境的数据不受影响，正在运行的环境继续用旧镜像，重启后换成新的。如果某个版本更换了 Camoufox 版本，已有的 Firefox 内核环境会拒绝在新浏览器上启动（指纹按浏览器版本生成），发布说明里会写明。
- 自己在本机构建的镜像（没有版本标签）视为可用，不会被覆盖。
- **GHCR 新包默认是私有的**：第一次发布后，在 GitHub 的 Packages 设置里把 `fury-web-relay`、`fury-web-camoufox`、`fury-web-chromium` 改成 Public，否则员工的 Docker 需要先 `docker login ghcr.io`。
- 用自己的镜像仓库：设置环境变量 `FURY_WEB_REGISTRY=registry.example.com/team`，版本标签可用 `FURY_WEB_IMAGE_TAG` 覆盖。

## 命令行

```sh
fury-agent web setup --check   # 看 Docker 和镜像的状态
fury-agent web setup           # 启动 Docker Desktop，下载缺少或过期的镜像
fury-agent web setup --all     # 全部重新下载
fury-agent web open            # 确保控制台在运行，然后打开页面
fury-agent web open --background   # 只启动控制台（登录项用的就是这个）
```

## 批量部署（IT）

- Windows 静默安装：`FuryWeb-Setup-<版本>-x64.exe /S`；已经统一部署 Docker Desktop 的加 `/NODOCKER`。
- macOS：`sudo installer -pkg FuryWeb-<版本>-macos.pkg -target /`（需要有人登录在屏幕前，登录项和桌面图标是给当前登录用户建的）。
- 日志：Windows 在 `%APPDATA%\Fury\logs`（`web-console.log`、`web-open.log`）；macOS 安装日志 `/var/log/fury-web-install.log`，运行日志 `~/Library/Application Support/Fury/logs`。

## 卸载

- Windows：设置 → 应用 → Fury Web → 卸载（或开始菜单里的“卸载 Fury Web”）。
- macOS：`sudo "/Applications/Fury Web.app/Contents/Resources/uninstall.sh"`

卸载只删除程序、图标和登录项。环境数据（Windows `%APPDATA%\Fury\web`，macOS `~/Library/Application Support/Fury/web`）、Docker Desktop、镜像和还在运行的环境容器都保留。

## 签名（发布前要知道）

- **Windows 安装包没有代码签名**：第一次运行 SmartScreen 会提示“Windows 已保护你的电脑”，点“更多信息 → 仍要运行”。要去掉提示需要购买代码签名证书。
- **macOS**：工作流在配置了 Developer ID 证书和公证密钥（见 `web-release.yml` 开头的 secrets 列表）时签名并公证。没有配置时安装包未签名，双击会被拦截：在“系统设置 → 隐私与安全性”里点“仍要打开”，或右键安装包选“打开”。

## 自己打包

```sh
# Windows（在 Windows 上，或 Linux 上用 mingw 交叉编译 + nsis）
cargo build --release -p fury-agent --bins --target x86_64-pc-windows-gnu
makensis -DVERSION=0.8.4 \
  -DAGENT=target/x86_64-pc-windows-gnu/release/fury-agent.exe \
  -DLAUNCHER=target/x86_64-pc-windows-gnu/release/fury-web.exe \
  -DICON=desktop/src-tauri/icons/icon.ico \
  -DOUTFILE=FuryWeb-Setup-0.8.4-x64.exe web/installer/windows/fury-web.nsi

# macOS（在 Mac 上）
web/installer/macos/build.sh --version 0.8.4 \
  --agent target/release/fury-agent --launcher target/release/fury-web --out dist
```

## 验证情况

- 在 Linux 上验证过：`web setup` / `web open` 命令、控制台“首次使用”面板（Docker 不可用、镜像下载失败、自动下载成功三种状态）、从本地镜像仓库拉取并打标签。
- Windows 安装包在 Linux 上交叉编译、用 NSIS 打包，并在 Wine 里验证了静默安装、图标、登录项、卸载、无窗口启动器启动控制台和端口被占用时的报错。**没有在真实 Windows 上验证** Docker Desktop / WSL 2 的下载安装。
- macOS 安装包脚本只做了 shellcheck，**没有在真实 Mac 上打包和安装过**，第一次发布前请在一台 Mac 上完整走一遍。
