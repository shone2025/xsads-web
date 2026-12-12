# 网页模式环境（Docker + Camoufox / fingerprint-chromium）

每个环境是一个跑在 Docker 里的 Linux 浏览器，以网页形式打开（KasmVNC），所以任何设备上的浏览器都能操作它。环境有自己的代理出口、自己的固定指纹和自己的数据目录。

两种内核，创建环境时选择，之后可以切换（见下文“切换内核”）：

| 内核 | 浏览器 | 适合 |
| --- | --- | --- |
| Firefox 内核（`camoufox`，默认） | Camoufox（Firefox 158，MPL） | 默认选择，amd64 和 arm64 镜像都有 |
| Chrome 内核（`chromium`） | [fingerprint-chromium](https://github.com/adryfish/fingerprint-chromium) 150（BSD-3） | 需要网站看到 Chrome，或需要每个环境固定的 Canvas/WebGL/音频噪声。只有 amd64 镜像，见下文“Chrome 内核” |

## 结构

每个环境两个容器，共用一个网络命名空间：

```
            宿主机 127.0.0.1:3000  (网页端，用户 fury + 密码)
                      │
┌─ fury-web-<名字>-relay ───────────────────────────────┐
│  nftables：只有 relay 的 uid(64000) 能向外建连接        │
│  fury-agent relay  127.0.0.1:8080  ──► 你的 SOCKS5/HTTP 代理 ──► 网站
│                                                        │
│  ┌─ fury-web-<名字>-browser（--network container:relay）┐
│  │  KasmVNC 桌面 :3000   浏览器（代理指向 127.0.0.1:8080）│
│  │  no-new-privileges，桌面用户无法 sudo                 │
│  └──────────────────────────────────────────────────────┘
└────────────────────────────────────────────────────────┘
```

- **系统级断网保护**：防火墙规则在 relay 容器里，浏览器容器共用同一套规则。浏览器只能访问回环地址（relay）和应答别人发给它的连接（网页端），自己不能向外连任何地址，也不能用 Docker 的 DNS。relay 或代理挂了，浏览器就是没有网络，不会退回到本机 IP。
- 规则使用原生 nftables（`meta skuid`），不依赖 iptables 的 `owner` 模块，因为有些内核（例如 Google 的 Container-Optimized OS）没有编译这个模块。IPv6 在命名空间内被关闭。

## 安装

员工电脑（Mac / Windows）用安装包：一个文件装好控制台、Docker Desktop、桌面图标和开机自启，镜像在第一次打开控制台时自动下载。见 [installer/README.md](installer/README.md)。

## 构建镜像

开发或不用安装包时，在仓库根目录执行（只需一次，升级时重建）：

```sh
docker build -f web/relay/Dockerfile    -t fury-web-relay .
docker build -f web/camoufox/Dockerfile -t fury-web-camoufox .
docker build --platform linux/amd64 -f web/chromium/Dockerfile -t fury-web-chromium .   # 只在要用 Chrome 内核时需要
cargo build --release -p fury-agent
```

浏览器镜像的 Dockerfile 用了 BuildKit 的 `RUN --mount`：Docker Desktop 和装了 buildx 插件的 Docker Engine 都可以；只有旧的构建器（`docker build` 提示 “legacy builder is deprecated”）不行，装上 `docker-buildx-plugin` 即可。`camoufox fetch` 匿名访问 GitHub API 遇到 403 限流时，可以加 `--secret id=github_token,env=GITHUB_TOKEN` 传一个 GitHub token（不会写进镜像）。

Mac / Windows 员工机器用 Docker Desktop 即可。第一个镜像要在容器里编译 Rust，4 核机器大约 5 分钟；第二个镜像要下载 1.3 GB 的 Camoufox；第三个镜像下载约 140 MB 的 fingerprint-chromium，再装 Camoufox 的字体包（只取字体，不含 Camoufox 浏览器），解压后约 2.5 GB。

## 使用

```sh
# 创建并启动（第一次会生成这个环境的固定指纹）
fury-agent web start --name shop-01 --proxy 'socks5://user:pass@1.2.3.4:1080' --os windows --port 3001

# 再次启动：代理可以省略，沿用上次的
fury-agent web start --name shop-01 --port 3001

fury-agent web list
fury-agent web stop --name shop-01      # 先让浏览器正常退出（保存标签页、Cookie、表单），再删除容器，数据保留
```

| 参数 | 说明 |
| --- | --- |
| `--name` | 1-40 个字符，只能是 a-z、0-9、`-` |
| `--proxy` | `socks5://`、`http://` 等，带账号密码写在 URL 里。首次必填，之后沿用 |
| `--engine camoufox\|chromium` | 内核，默认 `camoufox`。指纹按内核生成，之后用 `web engine` 切换（见“切换内核”） |
| `--os windows\|macos\|linux` | 环境声称的系统，**创建后不可改**（字体、显卡、语音都属于这个系统） |
| `--canvas firefox\|random\|seed` | Canvas 读取方式，见下文。Firefox 内核默认 `firefox`，可随时改；Chrome 内核只有 `seed` |
| `--listen` / `--port` | 网页端监听地址和端口，默认 `127.0.0.1:3000` |
| `--relay-image` / `--browser-image` | 换镜像；也可用环境变量 `FURY_WEB_RELAY_IMAGE`、`FURY_WEB_BROWSER_IMAGE` |

`--port` 省略时自动分配 3000–3999 中第一个空闲端口，并记在 `meta.json` 里，之后每次启动用同一个端口。

### 启动前检查

每次启动前 agent 都会经代理分步检测：连上代理、建立隧道、出口信息（IP、国家、城市、时区、经纬度、运营商）。任何一步失败，什么都不启动，也不创建环境目录，错误里会写明是哪一步。另外会给出这些提醒（不阻止启动）：

| 提醒 | 含义 |
| --- | --- |
| `datacenter_exit` | 出口运营商名字像机房/云厂商（按名称判断，不是专业 IP 库） |
| `country_changed` | 出口国家与创建时不同；语言不会跟着变 |
| `no_timezone` | 检测没拿到时区，环境会以 UTC 运行 |
| `ip_moved` | IP 锁关闭时，出口 IP 与上次不同 |

只检测、不启动：

```sh
fury-agent web check --proxy 'socks5://user:pass@1.2.3.4:1080'   # 新代理
fury-agent web check --name shop-01                              # 已有环境，含 IP 锁判断
```

### IP 锁

默认开启。环境第一次检测成功时记下出口 IP，之后出口 IP 变了就**拒绝启动**（错误码 `ip_changed`），避免账号突然换到别的 IP 上。确认新 IP 没问题后：

```sh
fury-agent web start --name shop-01 --accept-new-ip   # 启动并锁定新 IP
```

控制台里也可以“接受新 IP 并启动”，或在环境设置里关闭 IP 锁（适合轮换 IP 的代理，此时只提醒 `ip_moved`）。

## 控制台

```sh
fury-agent web console            # 默认 127.0.0.1:35100
```

命令会打印一个带令牌的地址（`http://127.0.0.1:35100/#token=...`），在本机浏览器打开即可。令牌存在 `<数据目录>/web/console-token`（0600），放在 `#` 后面，不会出现在请求日志里。

功能：

- **环境列表**：状态、端口、出口 IP/国家、上次检测结果、分组、标签；按名称、IP、国家、标签、备注搜索，按状态、分组筛选；勾选“按分组显示”后每个分组单独成表，可以整组选中、启动、停止、检查、放到监控墙。
- **批量操作**：勾选环境后出现操作条：启动、停止、重启、检查、打开网址（在每个环境的浏览器里各开一个新标签页）、放到监控墙、设置分组、加/删标签、改启动网址/备注/IP 锁、从代理池换代理、导出 CSV（不含任何密码）、删除。启动和重启 2 个并发，检查和停止 4 个并发。
- **新建环境**：“+ 新建环境”一次建一个：粘贴代理或从代理池选，可套用模板，可附带一个账号记录；默认检查代理后创建、立即启动并打开画面。
- **模板**：保存一组新环境共用的设置（名称前缀、内核、系统、Canvas、分组、标签、启动网址、备注、IP 锁）。“按模板批量生成”从代理池里取未分配的代理，每个代理一个环境，先检查，不通的自动换下一个。
- **代理池**：导入代理列表（格式同批量导入），批量检测（显示出口 IP、国家、机房提示），备注和标签，显示哪个环境在用它。“已分配”按环境自己保存的代理判断，所以一个代理只会分给一个环境。从池里删除不影响已经在用它的环境。
- **监控墙**：把一组环境的画面排成网格（范围：全部运行中、当前筛选、已勾选、某个分组）。“截图”模式每隔几秒抓一张画面，省资源；“实时”模式每格都是可以直接操作的远程桌面，最多同时 12 个。点任何一格打开全屏画面，可用 ← → 切换到上一个/下一个环境。
- **画面**：在控制台里直接显示环境桌面，不用再输入桌面密码（见下面的“画面票据”）。“↗”在新标签页打开。画面顶部有“刷新网页”（相当于在浏览器里按 F5）、“重连画面”（画面卡住或一直“连接中”时重新连接桌面，不影响浏览器）和“重启浏览器”（网页卡死、刷新也没用时，关闭并重新打开浏览器，标签页自动恢复，约 3 秒）；详情里也有“刷新网页”和“重启浏览器”，监控墙每格有“刷新”。
- 详情：换代理（换之前先检测）、IP 锁开关与解锁、立即检测与最近一次检测结果、指纹自检（对比时区、语言、出口 IP 是否与期望一致）、分组、启动网址、备注、标签、监听地址。
- 账号记录：每个环境可以存若干账号（站点、用户名、密码、2FA 密钥）。密码可一键复制，2FA 显示当前 6 位验证码和剩余秒数。只做记录和复制，不会替你自动登录任何网站。

不做的事：不做多窗口键鼠同步（群控），也不自动登录、自动填写验证码。“打开网址”只是在各环境里打开同样的页面，之后的操作在每个环境里分别进行。

画面票据：每个环境有一个随机票据（`<名字>/view-ticket`，0600），在启动时交给桌面容器。控制台显示画面时打开 `http://127.0.0.1:<端口>/fury-view?t=<票据>`，桌面的 nginx 核对票据后设置一个只对这个环境有效的 HttpOnly Cookie，之后用 Cookie 代替桌面密码。票据和密码一样能打开这个环境的桌面，不要外传。用旧镜像启动的环境没有这个功能（控制台会提示），重新构建镜像后重启一次即可。

截图用 `docker exec` 在桌面容器里运行 ffmpeg 抓一帧，同时最多 4 个。
安全：只监听 127.0.0.1；每个请求都要令牌；校验 `Origin` 和 `Host`（防止其他网页或 DNS 重绑定调用接口）；页面有 CSP，只允许自带脚本运行。同一个环境同时只能执行一个操作。不要把控制台端口转发给别人，令牌等同于所有环境的完全控制权。

### 批量导入

在控制台点“批量导入”，每行一个环境：

```
代理
代理----账号----密码----2FA密钥
```

代理支持这些写法：`socks5://user:pass@host:port`、`http://host:port`、`host:port`、`host:port:user:pass`、`user:pass@host:port`、`user:pass:host:port`、`host:port@user:pass`。没有写协议时按 HTTP 处理；检测时发现其实是 SOCKS5（或反过来）会自动改正并提示。账号、密码、2FA 可以留空（`代理----账号` 也行），2FA 是 Base32 密钥或 `otpauth://` 链接。`#` 开头的行是注释。

流程：先**预览**（显示每行解析成的代理形式、是否重复、2FA 是否有效），确认后**逐个检测并创建**，名称为 `前缀-001`、`前缀-002`……，可选择创建后立即启动。检测失败的行不会创建环境，结果里列出原因。

命令行批量创建仍然可以用：

```sh
i=1
while read -r proxy; do
  fury-agent web start --name "env-$i" --proxy "$proxy" || echo "env-$i 失败"
  i=$((i+1))
done < proxies.txt
```

### 打开网页端

浏览器访问 `http://127.0.0.1:<端口>/`，用户名 `fury`，密码在 `<数据目录>/web/<名字>/password`。

默认只监听本机。给其他设备用时，不要直接 `--listen 0.0.0.0` 暴露 HTTP（密码是明文传输）：用 SSH 隧道，或在前面放一个带 HTTPS 的反向代理，并限制为内网访问。

远程桌面的分辨率固定为指纹里的屏幕尺寸，查看端改变窗口大小时只做本地缩放，所以不同设备看到的是同一个屏幕。

## 指纹

**首次启动时生成，之后固定。** 生成结果存在 `data/fury/identity.json`（以及字体列表 `fonts.conf`）：UA、平台、核心数、屏幕和窗口尺寸、显卡型号与 WebGL 参数、字体、语音、媒体设备等。之后每次启动都复用这份文件，不会重新生成；如果镜像里的 Camoufox 版本变了，环境会拒绝启动而不是悄悄换一台“新机器”。

**每次启动跟随出口：** 时区、地理位置、WebRTC 公网地址，取自 agent 当次的出口检测结果（写在 `env.json`）。

**创建时按出口国家确定、之后固定：** 语言（因为生成的语音属于这种语言）。之后换到别的国家的代理时，启动会提示但不改语言。

屏幕尺寸限制在 1280x720 到 1920x1200 的常见桌面范围内（桌面越大，容器里每一帧的内存和 CPU 越多）。之前生成的环境保留原来的屏幕尺寸。

### 浏览器行为

Camoufox 默认按自动化工具配置：每次启动不恢复标签页、不记表单、不存密码，后台标签页也像前台一样一直运行。环境是给人日常用的，所以镜像和 `launch.py` 改成与普通 Firefox 一致：

- **标签页**：每次启动恢复上次的标签页；没打开过的标签页点到时才加载。启动网址只在环境第一次启动时打开（之后新加的网址在下次启动时各打开一次），不会每次启动都再开一份。已打开过的网址记在 `data/fury/start-urls-opened.json`。
- **表单和密码**：记住填过的表单内容；登录时询问是否保存密码，保存后下次自动填充。镜像去掉了 Camoufox 锁定这两项的策略（`DisableFormHistory`、`PasswordManagerEnabled`、`OfferToSaveLogins`）。数据都在 `profile/` 里，随备份迁移。
- **停止**：先在浏览器里按 Ctrl+Q 正常退出，等它把标签页、Cookie、表单写完再删除容器；20 秒没退出才强制结束（此时按崩溃恢复的方式恢复标签页）。
- **后台标签页**：Camoufox 的页面代理会强制每个标签页处于“前台”，后台页面的动画照常运行。容器里没有显卡，WebGL 用 CPU 软件渲染，实测一个放在后台的 GitHub 首页就占 1.6 个核。镜像用 `patch-omni.py` 去掉这一行，后台标签页像普通 Firefox 一样隐藏并降频（`document.visibilityState` 变为 `hidden`），同样的后台页面降到 1% 以下。前台页面不受影响。
- **内存**：每个浏览器最多 3 个网页进程，图片解码缓存上限 128 MB，内存不足时自动卸载后台标签页；软件 WebGL 最多 2 个线程。看守浏览器的启动脚本不再常驻 Camoufox 的 Python 库（62 MB → 14 MB）。实测：一个前台页面约 0.4 GB，加载了多个复杂页面约 0.7–0.85 GB。8 GB 内存的电脑开 6 个环境，Docker Desktop 至少要分到 5 GB。

### Canvas

Camoufox 上游已经移除了按种子固定的 Canvas/音频噪声（`canvas:seed` 在 156.0.1-beta.32 移除，`audio:seed` 在 158.0-beta.41 移除）。两种可选方式，实测结果如下：

| 模式 | 行为 | 风险 |
| --- | --- | --- |
| `firefox`（默认） | 与 Firefox 151+ 普通窗口默认一致（EfficientCanvasRandomization）：真实绘制结果加少量噪声，噪声按“本次会话 + 站点”生成。同一页面读两次结果相同，换站点、重启后不同，不同环境也不同 | 底层像素来自容器的软件渲染（llvmpipe），与声称的显卡不符，高级检测可能识别 |
| `random` | Camoufox 默认做法：读取结果是纯随机数据（与 Tor Browser 的 resistFingerprinting 相同） | 同一张图连读两次结果都不同，真实 Firefox 158 不会这样，很容易被识别为隐私浏览器 |

### 已知局限（如实说明）

- **Canvas 噪声跨重启会变**：Firefox 的会话密钥只在内存里，没有设置项能固定。真实 Firefox 用户也是这样，但做不到 AdsPower 那种“每个环境永久固定的 Canvas 哈希”。需要这一点时用 Chrome 内核（`seed` 模式）。
- **音频不加噪声**：按原版 Firefox 渲染，同一镜像上所有环境的音频指纹相同，且是 Linux 下的值。
- **WebGL `readPixels` 不加噪声**：真实 Firefox 也不加；同一镜像上所有环境的原始 WebGL 渲染结果相同。
- **TCP/IP 指纹属于代理服务器**：例如 browserleaks 会把 Linux 代理识别成 “Android”，与声称的 Windows 不符。所有基于代理的指纹浏览器（包括 AdsPower）都有这个问题，只能靠选择代理解决。
- Camoufox 内置的自动化接口（juggler）存在于浏览器里，这是 Camoufox 本身的特性。

### Chrome 内核

镜像 `fury-web-chromium` 里是 fingerprint-chromium（在 Ungoogled Chromium 上改的开源指纹浏览器），指纹由启动参数决定。`launch.py` 第一次启动时生成并写入 `identity.json`，之后每次用同样的参数：

- **种子**（`--fingerprint=<种子>`）：Canvas、WebGL 图像、音频、ClientRects 的噪声，以及 WebGL 显卡型号、UA 小版本号都由它决定。**每个环境不同、重启后不变。** 实测同一环境重启前后 Canvas/WebGL/音频哈希相同，两个环境之间不同。
- **系统**：`--fingerprint-platform` 设定 UA、`navigator.platform`、UA-CH（Windows 声称 Windows 11，macOS 声称 26.x）；品牌固定为 Chrome。
- **核心数、屏幕**：按系统从常见值里抽取；屏幕和 Firefox 内核一样限制在 1920x1200 以内，像素比 1。
- **字体**：沿用 Camoufox 的字体包和按系统抽取字体的规则，只把抽中的字体链接进环境自己的字体目录，网页看不到其他字体。浏览器自带的字体伪装被关闭（`--disable-spoofing=font`），避免与真实字体列表冲突。
- **语言、时区**：和 Firefox 内核一样，语言创建时按出口国家确定，时区每次启动跟随出口。
- **网络**：代理、断网保护和 Firefox 内核相同；另外把浏览器自己的 DNS 解析关掉（全部交给代理），WebRTC 只允许走代理（实测没有任何候选地址泄露）。

浏览器行为与 Firefox 内核一致：恢复标签页、记住表单和密码；停止时先正常退出（25 秒没退出才强制结束）；控制台的“打开网址”“刷新网页”“重启浏览器”都可用。每个浏览器最多 4 个网页进程（跨站隔离会再增加进程数）。

- **内存**：实测 8 个复杂标签页约 1.3–2 GB，比 Firefox 内核（0.7–0.85 GB）明显多。Windows 和 macOS 上的 Chrome 内存不足时会自动卸载后台标签页，Linux 版 Chrome（镜像用的就是这个）没有这个功能，内存耗尽时系统会直接杀掉网页进程，页面显示“喔唷，崩溃啦！”（错误代码 9）。镜像内置了一个小组件（`guard/`），内存不足时按最久未使用的顺序自动卸载后台标签页，效果和 Windows 版 Chrome 一致：标签页还在，点回去重新加载。

限制（如实说明）：

- **只有 amd64 镜像**：fingerprint-chromium 没有 Linux arm64 版本。Apple 芯片的 Mac 上 Docker Desktop 用 Rosetta 转译运行，比 Firefox 内核慢、更耗电，开多个环境前先实测。Intel Mac 和 Windows 不受影响。
- 容器里没有显卡，WebGL 用 CPU 软件渲染（SwiftShader），日志里会有 GPU 进程的报错，不影响使用。声称的显卡型号（例如 NVIDIA、Apple M 系列）只是参数，像素来自软件渲染。
- 没有语音（`speechSynthesis.getVoices()` 为空），WebGPU 有接口但拿不到显卡，存储配额是固定值。
- CreepJS 等检测页会给出“像无头浏览器”的分数（实测约 50%）：上述软件渲染、没有语音等特征叠加所致，不是真的无头模式。
- 不同环境的音频指纹只有很小的噪声差别（种子不同，原始渲染相同）。
- 镜像升级 fingerprint-chromium 主版本后，UA 版本会跟着变；种子不变，Canvas 等噪声是否保持不变由上游决定，发布说明里会写明。

### 切换内核

已有环境可以换到另一个内核：控制台详情里“内核”一行的“切换到 Chrome 内核 / 切换到 Firefox 内核”，或勾选多个环境后在操作条里点“切换内核”。命令行：

```sh
fury-agent web engine --name shop-01 --engine chromium
```

切换时：

- 正在运行的环境先正常停止（控制台切换完会自动再启动；命令行不会）。
- 原内核的 `data/`（浏览器资料、指纹）整个改名为 `data-<原内核>/` 保存，不做任何转换。以后切回这个内核时原样恢复，指纹和登录状态都和切换前一样。
- 新内核如果以前用过，同样恢复当时的 `data-<新内核>/`；没用过就在下次启动时生成新指纹，系统和语言不变。
- 代理、IP 锁、端口、分组、标签、备注、启动网址、账号记录都保留。Canvas 模式换成新内核的默认值（切回时恢复原来的设置）。
- **从 Firefox 切到 Chrome 时迁移 Cookie**：Firefox 的 `cookies.sqlite`（长期 Cookie）和 `sessionstore.jsonlz4`（会话 Cookie，Firefox 只把它们存在这里）复制到新的 `data/fury/import/`，Chrome 内核第一次启动前用浏览器自己的 DevTools 接口写入，所以数据库格式和加密都是 Chrome 原生的。结果写在 `data/fury/cookie-import.json`，详情里会显示迁移了多少个。不迁移的：已过期的 Cookie、Firefox 容器或分区里的 Cookie，以及保存的密码、扩展、标签页、本地存储。从 Chrome 切到 Firefox 不迁移 Cookie。

迁移 Cookie 只是尽量保留登录状态。网站看到的浏览器和设备指纹都变了，很多网站会因此要求重新登录或验证，这是正常现象。
### 自检

用同一份指纹无头启动第二个浏览器（临时配置文件，不影响正在运行的那个），经代理打开页面，输出网页能看到的值：

```sh
docker exec -u abc -e HOME=/config fury-web-shop-01-browser \
  /opt/camoufox/bin/python /opt/fury/launch.py --check https://example.com/
# Chrome 内核的环境
docker exec -u abc -e HOME=/config fury-web-shop-02-browser \
  /opt/fury-py/bin/python /opt/fury/launch.py --check https://example.com/
```

控制台详情里的“环境自检”会自动选对应内核的命令。

输出包括时区、UTC 偏移、语言、UA、平台、核心数、屏幕、WebGL 厂商与型号、Canvas/WebGL/音频哈希、文字尺寸、实际出口 IP，以及 `env.json` 中的期望值，可以直接对比。

## 数据与备份

```
<数据目录>/web/<名字>/          （Linux 默认 ~/.local/share/fury，目录权限 0700）
├── env.json        系统、语言、Canvas 模式、上次的出口与时区（内核记在 meta.json）
├── meta.json       端口、监听地址、IP 锁、检测记录、启动网址、备注、标签、账号记录（0600）
├── upstream        代理 URL（含密码，0600）
├── password        网页端密码（0600）
├── desktop.env     传给桌面容器的账号和画面票据（0600）
├── view-ticket     控制台显示画面用的票据（0600）
├── data-<内核>/    切换内核后，原内核的 data/ 存在这里，切回时恢复
└── data/           挂载为容器的 /config
    ├── fury/identity.json   固定指纹
    ├── fury/fonts.conf
    ├── fury/launch.log
    └── profile/             浏览器配置文件（Cookie、登录状态、扩展）
```

另外 `<数据目录>/web/` 下有控制台的 `proxies.json`（代理池，含代理密码，0600）和 `templates.json`（模板）。

备份或迁移：先 `web stop`，再打包整个 `<名字>` 目录，到新机器解压到同一位置，`web start` 即可，指纹和登录状态都保持不变。注意 `upstream` 和 `password` 是明文密钥，传输和存储时要加密。

`meta.json` 里的账号密码和 2FA 密钥用本机系统钥匙串（macOS 钥匙串、Windows 凭据管理器、Linux Secret Service）里的密钥加密，所以**换机器后这些字段读不出来**，需要重新填写；其他内容正常迁移。没有钥匙串的机器（例如无桌面的 Linux 服务器）只能以 0600 权限明文保存，控制台会提示。

浏览器运行时不要复制 `profile/`，浏览器的数据库文件可能不完整。

## 故障处理

- relay 容器停止（代理断开不会导致这个，进程崩溃才会）后，浏览器容器没有网络，网页端也打不开。重新执行 `web start` 即可，两个容器会一起重建，数据不受影响。
- 浏览器窗口被关掉后会在 2 秒内自动重新打开，标签页会恢复。启动失败的原因写在 `data/fury/launch.log`。
- 网页卡住：先在控制台点“刷新网页”；没反应就点“重启浏览器”。画面不动但浏览器正常时点“重连画面”。
- 用旧镜像启动的环境没有“刷新网页”“重启浏览器”，控制台会提示；停止再启动一次即可。

## 后续计划

1. 接入 Fury 团队服务端：环境数据加密上传、锁、权限与审计，替代手工打包。
