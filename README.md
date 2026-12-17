# Xiya Browser（希雅浏览器）

<p>
  <img src="https://img.shields.io/badge/version-v0.3.6-4f8cff?style=flat-square" alt="Version v0.3.6" />
  <img src="https://img.shields.io/badge/license-AGPL--3.0-22c55e?style=flat-square" alt="License AGPL-3.0" />
  <img src="https://img.shields.io/badge/platform-Windows%20x64%20%2B%20Linux%20x64%20%2B%20macOS%20ARM64-0078d4?style=flat-square" alt="Windows x64, Linux x64, macOS ARM64" />
  <img src="https://img.shields.io/badge/stack-Tauri%202%20%2B%20Rust%20%2B%20React-f59e0b?style=flat-square" alt="Tech Stack" />
  <img src="https://img.shields.io/badge/kernel-FingerprintChromium%20148-38bdf8?style=flat-square" alt="Kernel FingerprintChromium 148" />
</p>

开源、免费、可商用的多账号指纹浏览器桌面客户端（基于 **Tauri 2 + Rust + React**，底层内核默认锁定经过 M0 全项实测通过的 **FingerprintChromium `148.0.7778.215`**）。支持单机全功能指纹环境、25 工具闭环 Local REST API / MCP + 物理级 AI 拟人化控号护栏、代理 IP 自动时区语言对齐、自托管 E2EE 团队协作与团队协同视频派单中心（桌面端 v0.3.6，Team Server v0.7.1），以及原生二进制零拷贝流移动端远程监工台 3.0。

## 核心能力总览

| 阶段 | 模块 | 核心能力摘要 |
|---|---|---|
| **M1** | 单机指纹桌面端 | 双主题 UI（暗夜 / 日照）、自定义分组、独立用户目录与 `--fingerprint` 种子、高熵跨平台一致性体检、硬代理熔断转发桥（Kill-Switch）、MV3 扩展挂载、DPAPI 本地加密 |
| **M2+** | 25 工具闭环 MCP & AI 防风控 | `127.0.0.1` Local REST API / MCP 25 工具闭环、官方 `xiya-agent-sdk.mjs`（WindMouse / 高斯采样 / 对数正态打字 / 惯性滚轮 + 团队派单与 `page_upload_files`）、无 `Runtime.enable` AXTree 与完整 `StorageState`、失焦保活欺骗与 AI 配额护栏 |
| **M3+** | 自托管 E2EE 团队协作与协同中心（Server v0.7.1） | 微信一键接入码（`xiya-team://v1/...`）、角色/分组权限秒级热同步（`/auth/me`）、关闭浏览器回传 Cookie/历史/书签快照并在下次启动拉取；每 30 秒只同步环境配置、代理与扩展。动态「团队协同」频道与派单池（64 KiB 异步流式上传 + 72h 清理）、Argon2id + 4 角色 RBAC、环境独占锁、29 类审计与 CSV、1H1G Linux 静态服务端 |
| **M4** | 远程监工台 3.0（Manus / Codex 全屏零边框接管） | Codex 式 16:10 实时缩略图巡检墙、`XYF1` 二进制无损帧 + 0ms 首帧直出、100% 满屏视口自动同步、多标签页管理（`+ 新页` / `新开` / `Alt+Enter` / `✕` / `target="_blank"` 自动切换）、电脑悬停药丸/手机右边缘把手、双端原生键盘/软键盘接管 |
| **M5** | Team Server v0.7.1 二进制反向中继 | 桌面端主动外连 `/api/v1/relay/host`（`ws_bin_v1` 9B 零拷贝二进制隧道 + 优先队列 + `TCP_NODELAY`，自动兼容 v0.5.0/v0.6.0 JSON），公网零端口暴露；手机/电脑免装 VPN 直接通过 `/relay/<hostId>/remote` 远程控屏接管 |

## 系统架构

```mermaid
flowchart LR
  Desktop["Xiya 桌面端<br/>Tauri 2 + Rust + React"] --> Kernel["FingerprintChromium 148<br/>独立环境目录 + MV3 扩展"]
  Desktop --> Proxy["Rust 本地代理桥<br/>SOCKS5 / HTTP 转发"]
  Desktop --> LocalAPI["Local REST API / MCP<br/>127.0.0.1 · CDP wsEndpoint"]
  Desktop <-->|"E2EE 同步 / 独占锁<br/>主动外连 WS 反向隧道"| TeamServer["自托管 Team Server<br/>Rust Axum + SQLite"]
  Mobile["手机 / 出差笔记本<br/>浏览器直接访问"] <-->|"HTTPS / WSS<br/>/relay/&lt;hostId&gt;/remote"| TeamServer
  Mobile -.->|"局域网 / Tailscale 直连<br/>:18950/remote"| Desktop
```

## 快速下载与安装

**Linux 和 macOS 桌面端**　[下载 Ubuntu 24.04 x64 的 DEB 和 Apple Silicon 的 DMG](https://github.com/LUTAO581314/xiya-browser/releases/tag/v0.3.6) · [安装、兼容性和备份说明](docs/unix-desktop.md)。macOS 包采用临时签名，尚未通过 Apple 公证。内置的 Canvas 文本指标修复扩展会校准 Chromium 148 上被指纹噪声缩小的 `measureText` 文本宽度，保留 Canvas 指纹伪装的同时保证文字排版正常。

前往 [GitHub Releases 最新版本](https://github.com/LUTAO581314/xiya-browser/releases/latest) 下载开箱即用安装包。当前版本为桌面端 **v0.3.6**（Team Server 为 **v0.7.1**）。

- **`Xiya-Browser-0.3.6-windows-x64.msi`**：Windows x64 一体化桌面安装包，已内置 `FingerprintChromium 148.0.7778.215` 内核与许可证声明，安装后可从开始菜单直接启动。
- **`Xiya-Team-Server-0.7.1-linux-x86_64`** & **`install-linux-1c1g.sh`**：静态编译的 `x86_64-unknown-linux-musl` 服务端与 1 核 1G Linux VPS 一键部署脚本（支持 `ws_bin_v1` 原生二进制中继、全链路 `TCP_NODELAY`、自动 Swap、`systemd` 内存上限、异步流式零 OOM 快照、登录防爆破限流与 Nginx `128m` 大文件建议配置）。
- **`Xiya-Team-Server-0.7.1-windows-x64.exe`**：Windows x64 独立服务端（桌面端「团队管理」亦内置免命令行一键开服）。
- **`SHA256SUMS.txt`**：发行包 SHA-256 校验文件，安装前可用 `Get-FileHash -Algorithm SHA256` 或 `sha256sum -c` 核对完整性。

## 核心特性

### M1 单机 MVP

- **Obsidian & Frosted Aura v2 双主题设计系统与交互升级（v0.2.4 / v0.2.5 帮助手册焕新）**：引入统一设计 Tokens 与 CSS 原语、分组侧边栏与全局 `Ctrl+N` / `Ctrl+K` 快捷键、固定顶部与配额进度条的环境详情抽屉、代理与扩展 KPI 延迟徽章、团队协同实时频道与派单卡片、五维责任审计表，以及 Local API / 25-MCP 工具陈列与统一弹窗规范；支持暗夜模式 A（Obsidian Precision）↔ 日照模式 D（Frosted Aura Daylight）一键切换、4 种品牌主色与紧凑表格 / 可视化卡片双密度；顶栏内置全面焕新的 **6 步图文「帮助说明」指南**（`环境与护栏` / `代理与熔断` / `清洗与自检` / `团队与审计` / `团队协同派单` / `25-MCP与远控` + 快捷键速查与 6 张 `v0.2.5` 真实高分界面截图）。
- **环境配置与自定义分组**：无限本地隔离环境、动态自定义环境分组、固定 `--fingerprint` 种子、7 标签详情抽屉（概览 / 指纹 / 网络 / 启动 / 数据 / 安全 / 活动）。
- **Rust 本地代理桥**：为每个运行环境分配动态无密码本地端口，透明转发至带账密的上游 HTTP / SOCKS5 代理；启动前并发交叉比对 6 家地理库（`ipwho.is`、`ip-api.com`、`ipinfo.io`、`geojs.io`、`ipquery.io`、`country.is`）按多数投票自动对齐时区/语言，若存在非原生跨区广播分歧（如 `ipquery.io` 与主流库不一致）主动标注提示。
- **Chrome 扩展库**：通过 Windows 文件夹选择器或目录路径导入已解压的 MV3 扩展，并按平台范围自动挂载。
- **内核清单管理**：`kernel/manifest.json` 记录推荐版本与下载包的 SHA256。Windows 安装包随附默认的 `148.0.7778.215` 内核。
- **DPAPI 本地加密**：环境档案、代理账密与 Cookie 经 Windows DPAPI 加密后持久化（`state.json`）。
- **环境清洗与自检**（「环境配置」/「团队管理」入口）：支持内核防泄露门禁、DPAPI 加密、重复指纹种子防关联、失效引用、残留锁与缓存空间六项自检，以及保留 Cookie / 登录态的无损一键清洗。

### M2+ 25 工具闭环 MCP、物理级 AI 拟人化与防风控护栏（v0.2.3）

[本地 REST / MCP API 文档与独立客户端用法](docs/local-api.md)

- **官方零依赖 Agent SDK（`tools/local-api/xiya-agent-sdk.mjs`）**：提供 `createXiyaAgentClient` 与独立物理拟人化工具（`generateWindMousePath`、`gaussianPointInBox`、`logNormalTypingPlan`、`inertialWheelFrames`、`attachHumanizerToCdpSession`），覆盖自动发现、端口漂移恢复、`NEEDS_HUMAN_TAKEOVER` 与 `RATE_LIMIT_COOLDOWN` 异常透传，并内置 `listTeamPosts`、`downloadTeamMedia`、`updateTeamPostStatus`、`pageUploadFiles` 与 `sendTeamMessage` 自动发帖闭环。
- **25 项闭环 MCP 工具 & 无 `Runtime.enable` 控页**：支持 `list_profiles`、`list_proxies`、`test_proxy`、`create_profile`、`bind_proxy`、`update_profile_tags`、`check_profile_consistency`、`launch_profile`、`close_profile`、`list_sessions`、`inject_cookies`、`export_cookies`、`export_storage_state`、`import_storage_state`（含 IndexedDB）、`page_navigate`、`page_snapshot`（AXTree）、`page_screenshot`、`human_click`、`human_type`、`human_scroll`、`manage_guardrails`、`list_team_posts`、`download_team_media`、`update_team_post_status`、`page_upload_files`。
- **硬代理熔断（Proxy Kill-Switch）与高熵一致性体检**：代理启动前强制校验连通性与国家锁定，失败即阻断启动且转发桥返回 `502 X-Xiya-Kill-Switch: engaged`，绝不回退直连；自动对齐内核 148 UA/`sec-ch-ua`/macOS WebGL、默认开启 IP 语言+时区双同步与后台失焦保活欺骗（`spoofFocusVisibility`）。
- **AI 频控护栏与跨域名风控接管**：每个环境支持每小时/每日动作上限、每日启动上限、按环境时区计算的静默时段与超限自动冷却；导航或采集遇到掉线、2FA/SMS、CAPTCHA/Turnstile 或限流弹窗时立即触发 `NEEDS_HUMAN_TAKEOVER` 并推送手机 Webhook。
- **Cookie Bot 与物理 CDP 接管**：站点预热与登录态巡检绝不使用 `--headless`，亦支持 Patchright / Playwright 通过 `chromium.connectOverCDP(wsEndpoint)` 接管。

### M3 团队协作（自托管）

- **Team Server**（`apps/team-server`，纯 Rust 单二进制 + 内嵌 SQLite，AGPL-3.0）：4 角色 RBAC（server 端强制）、Argon2id 密码、Session Token 仅存 SHA-256、环境独占锁（TTL 90s + 心跳续租 + 管理员强制解锁）、乐观锁（`expectedRevision`）、全链路审计日志。
- **端到端加密**：Team Server 绝不接收团队 Vault Key，也不存明文 Cookie / 账号密码 / 会话数据；桌面端用 AES-256-GCM（AAD 绑 `profileId` + `revision`）加密白名单会话文件（Cookies / Local Storage / Session Storage / IndexedDB / Preferences），严格排除各类 Cache 并防御 Tar 路径穿越。
- **协作行为**：启动前申请独占锁（他人持有时提示持有者与设备）→ 必要时下载解密云端快照覆盖本地 → 心跳续租；关闭后加密上传新快照并释放锁；`viewer` 只读、`operator` 禁止导出 Cookie 与修改代理。
- **快照冲突处理**：若提示云端会话已更新，客户端会保留本地会话并停止覆盖。请先备份本机环境数据，再联系团队管理员确认云端与本地数据并人工处理；不要直接删除待上传的本地会话。
- **单机零回归与本机一键启动**：默认 `team.enabled = false`，不连接服务端时行为与 M2 完全一致；「团队管理 → 连接与同步」支持「在本机运行 Team 服务」一键启停内嵌服务端（支持 `127.0.0.1` 本机与 `0.0.0.0` 局域网/Tailscale 共享，展示共享连接地址并自动回填探测）。

### M4 远程监工台（出差/手机随时接管）

- **主机内置远程监工服务**（`remote_console.rs`）：默认关闭、由用户主动开启；仅监听本机 / 局域网 / Tailscale 地址，常量时间口令比对 + 按客户端 IP 的登录失败限流（1 分钟 8 次锁定 60 秒）+ `HttpOnly; SameSite=Strict` 会话 Cookie，未鉴权请求一律 `401`。
- **零客户端投屏**：手机或笔记本浏览器直接打开 `http://<主机IP>:18950/remote`（单文件内嵌 HTML、零外部 CDN、离线内网可用）；CDP `Page.startScreencast` 推 JPEG 帧并严格回发 `Page.screencastFrameAck`，断连自动 `Page.stopScreencast` 回收资源，桌面端可看到在线连接数。
- **键鼠/触屏透传**：canvas 点击、滑块拖拽、滚轮；手机 `Touch → mouse down/move/up` 支持单指滑验证码；中英文输入走 `Input.insertText`，`回车` / `退格` 等控制键走 `Input.dispatchKeyEvent`；支持标签页切换、后退/刷新/地址栏跳转与清晰度（省流 / 标准 / 清晰）切换。
- **远程监工能力**：环境总览墙（分组/关键词/状态筛选、待人工接管置顶告警）、以 `agent` 模式远程启动/停止（复用团队独占锁与 RBAC）、切换/解除人工接管、远程紧急停止 Cookie Bot；仅当主机开启「允许远程复制凭据」且操作者非 `viewer` 时可复制账号密码。
- **手机 Webhook 告警**（`webhook.rs`）：飞书 / 企业微信 / Telegram / Bark / 自定义 5 种渠道，异步 5 秒超时、失败只记日志不阻塞；Cookie Bot 巡检命中关键词或人工标记接管时自动推送环境名、原因、时间与远程直达链接。桌面端「本地 API 与 MCP → 远程监工」子页可配置监听地址、端口、口令、凭据开关与测试推送。

### M5 经 Team Server 反向中继（公网零端口暴露）

- **主动外连架构**：主机上的远程监工仍只监听 `127.0.0.1:18950`；勾选「经 Team Server 反向中继」并填写 `hostId`（如 `my-pc`）后，桌面端用团队登录 Token 主动连接 team-server 的 `/api/v1/relay/host` WebSocket，无需公网 IP、端口映射或内网穿透。
- **心跳与重连**（`relay.rs`）：连接保持 20 秒心跳，断开后按 1s → 60s 指数退避自动重连，前端实时展示已连接 / 重连中 / 累计重连次数与最近错误。
- **服务端隧道**（`team-server/src/relay.rs`）：team-server 在 `/relay/:host_id/remote` 暴露与直连完全一致的页面、`/remote/api/*` 与 `/remote/ws/*`；仅做请求/帧转发与 `Set-Cookie` Path 改写，不落库、不缓存。主机离线返回 `404 host_offline`，隧道超时返回 `504 relay_timeout`。
- **同一份移动端 UI**：`remote_ui.html` 自动识别路径前缀（直连 `/remote` 与中继 `/relay/<hostId>/remote`），登录、总览、投屏、键鼠接管逻辑完全复用。
- **告警链接自动切换**：Webhook 推送与「需要人工接管」直达链接在启用中继后自动使用 `https://<team-server>/relay/<hostId>/remote#/view/<环境ID>`。
- **安全边界不变**：口令比对、登录失败限流与 `HttpOnly; SameSite=Strict` Cookie 仍由主机校验；team-server 只做透明隧道。建议为 team-server 配置 HTTPS 反向代理（中继客户端支持 `wss://`）；中继不保存任何会话内容，但服务端运维者在隧道中理论上可见明文流量，请仅在可信团队内部署。

### 应用更新与多语言字体兼容

- **检查更新**（「设置 › 关于与更新」）：对照 GitHub Releases 最新正式版本。Windows x64 客户端 v0.1.4 起发现更高版本且官方 MSI 带有效摘要时，可点击「一键更新」，由客户端下载、校验 SHA-256，再打开 Windows 安装窗口。官方发布页可用于手动下载。
- **多语言字体兼容**（设置 › 高级，默认开启）：所有环境启动时使用系统字体回退，修复字体过滤造成的中日韩、南亚及东南亚文字方框。已打开的窗口需重新启动。关闭全局开关后可按环境配置；系统本身缺少的字形可通过 [Windows 可选字体功能](https://learn.microsoft.com/windows/deployment/windows-missing-fonts) 补齐。

## 本地开发与构建

```powershell
cd apps/desktop
pnpm install
pnpm run dev      # 仅启动前端预览
pnpm tauri dev    # 启动完整 Tauri 2 桌面应用
pnpm tauri build  # 构建 Windows x64 MSI，输出至 src-tauri/target/release/bundle/msi
```

Windows x64 构建使用仓库 `kernel/148.0.7778.215` 下已解压的内核。安装后从开始菜单启动，应用会在安装目录的 `kernel` 子目录查找随附内核。可将清单中列出的其他版本解压至 `%LOCALAPPDATA%\XiyaBrowser\kernel\<版本>`，再在应用设置中选择。开发时也可用 `XIYA_KERNEL_DIR` 指定内核根目录。

## M3：一键自托管 Team Server（1H1G Linux / Docker / 本机）

### 方式一：1 核 1G Linux 服务器一键安装（推荐，Team Server v0.5.0）

适用于 Ubuntu / Debian / CentOS / Rocky / AlmaLinux / AlibabaCloud / OpenCloudOS，服务端采用 `x86_64-unknown-linux-musl` 静态编译与 64 KiB 零 OOM 流式快照，默认受限于 `MemoryMax=512M` 并自动按需补齐 1 GiB Swap：

```bash
curl -fsSL https://raw.githubusercontent.com/LUTAO581314/xiya-browser/main/deploy/team-server/install-linux-1c1g.sh -o install-linux-1c1g.sh
chmod +x install-linux-1c1g.sh
sudo ./install-linux-1c1g.sh
```

如需配置 HTTPS 与反向中继 `wss://`，请参考 [deploy/team-server/README.md](deploy/team-server/README.md) 与 [Caddyfile.example](deploy/team-server/Caddyfile.example)。

### 方式二：Docker Compose 部署

```powershell
cd deploy
cp .env.example .env
docker compose up -d --build
curl http://127.0.0.1:18900/health
```

- 数据卷：Docker 命名卷 `xiya-team-data`（`team.db` + `blobs/` 密文快照），请定期备份；迁移服务器时用 `docker run --rm -v xiya-team-data:/data -v $PWD:/backup alpine tar czf /backup/team-data.tgz /data` 整体导出即可。如需改用宿主机目录，把 compose 中 `team-data:/data` 换成 `./data:/data`，并先在 Linux 上执行 `mkdir -p ./data && sudo chown -R 10001:10001 ./data`（容器内以非 root `xiya` 用户运行）。
- 环境变量：`XIYA_TEAM_BIND`（默认 `0.0.0.0:18900`）、`XIYA_TEAM_DATA_DIR`（默认 `/data`，容器内）、`XIYA_LOCK_TTL_SECS`（默认 `90`）、`XIYA_MAX_SNAPSHOT_MB`（默认 `50`）。
- 不使用 Docker 时也可直接运行：`cargo run --release --manifest-path apps/team-server/Cargo.toml`（首次启动自动创建 SQLite）。
- 单独构建镜像（构建上下文为 `apps/team-server`，`Dockerfile` 中的 `COPY` 均相对该目录）：`docker build -t xiya-team-server apps/team-server`。

### 桌面端接入步骤（v0.2.1+ 一键接入与全量同步）

1. **管理员初始化与分享**：在「团队管理 → 连接与同步」启动本机 Team 服务或连接云端服务端，创建首个 `owner`；在「成员与权限」可视化勾选成员授权分组并创建成员，自动生成包含服务器地址、账号与 Vault Key 的 **微信一键接入码（`xiya-team://v1/...`）**。
2. **成员一键加入**：成员在「团队管理 → 连接与同步」顶部「收到团队接入码？一键粘贴加入」直接粘贴整段微信消息，点击「一键连接并同步全部资源」，自动完成登录、导入密钥与全量拉取。
3. **一键共享与关闭回传**：在「环境配置」或「团队资源」勾选环境点击「同步到团队 / 共享到团队」，加密上传环境配置（含档案里填写的账号）、Cookies、浏览历史、书签及关联代理与扩展。关闭浏览器（按钮、窗口关闭、删除环境或退出应用）会把最新会话快照回传到云端，另一台设备下次启动该环境时拉取。已登录并配置密钥后，每 30 秒后台同步的是环境配置、代理与扩展，**不包含**正在打开的 Cookie/历史快照。浏览器「保存的密码」（`Login Data`）随会话快照端到端加密同步；它与 Cookie 一样绑定 os_crypt 密钥：Windows 之间由快照携带 DPAPI 保护的密钥，macOS 使用 Chromium 的 mock keychain、Linux 使用 basic password store 派生固定密钥；快照打包时会把可解密的 Cookie / Login Data 转为便携格式，解包时按目标系统的密钥重新加密，因此 Windows、macOS、Linux 之间也可以跨系统迁移登录态（Linux 旧版 keyring 加密的旧 Cookie 需重新登录一次）。
4. **全链路五维责任追踪**：「团队管理 → 责任追踪日志」按责任人、目标环境、29 类操作动作与条数检索（显示设备名与来源 IP），并支持一键导出 UTF-8 BOM CSV 报表。
5. **团队协同中心与 AI 视频/作品派单（v0.2.3）**：登录 Team Server 后左侧栏自动出现 **「团队协同」**，支持分频道实时沟通、`choose_media_files` 流式上传待发视频、1H1G 媒体池 72h 自动清理与一键释放空间，并支持 AI 通过 `list_team_posts` → `download_team_media` → `page_upload_files` → `update_team_post_status` 全自动拉单发布并回填链接。

## M4：远程监工台使用步骤

1. **准备私有网络**：主机与手机/笔记本加入同一 [Tailscale](https://tailscale.com/) / ZeroTier 网络（或同一受防火墙保护的局域网）。**切勿把远程监工端口直接映射公网**。
2. **开启服务**：桌面端「本地 API 与 MCP」→「远程监工」子页 → 打开「启用远程监工」，监听地址选择 Tailscale `100.x.y.z` 或局域网 IP（仅手机热点直连时才用 `0.0.0.0`），端口默认 `18950`，保存后复制「访问地址」。
3. **手机/笔记本打开** `http://<主机IP>:18950/remote`，输入访问口令登录；总览墙可远程启动环境（`agent` 模式）、查看在线连接数与待接管告警。
4. **远程接管单窗口**：点「远程查看/接管」进入投屏页；点击/拖拽滑验证码、切换清晰度、切换标签页、输入文字后点「发送输入」。桌面端会话与远程状态双向同步，标记「需要人工接管」时窗口保留。
5. **配置手机告警（可选）**：同一子页下方「手机告警推送（Webhook）」选择渠道、填 Webhook 地址（Telegram 可拆 `url` + Chat ID，飞书可填 Secret 签名），勾选启用后点「发送测试推送」确认手机能收到；「公开访问地址」用于在告警中拼远程直达链接。
6. **安全建议**：定期在面板重置访问口令（会清空全部远程登录会话）；仅在需要远程复制账号密码时才打开「允许远程复制凭据」。

## M5：经 Team Server 反向中继使用步骤

1. **先连接团队**：桌面端「团队管理」连接自托管 team-server 并登录（同一账号 Token 用于中继鉴权）。
2. **开启本地服务**：「本地 API 与 MCP → 远程监工」保持「启用远程监工」，监听地址用默认 `127.0.0.1` 即可（中继从本机转发，无需对外监听）。
3. **启用中继**：打开「经 Team Server 反向中继」，填写主机标识 `hostId`（字母/数字/`-`/`_`，团队内唯一，如 `my-pc`）并保存；状态显示「已连接」即隧道就绪。
4. **远程访问**：复制面板中的中继访问地址 `https://<team-server>/relay/<hostId>/remote`，手机/笔记本浏览器直接打开，登录口令与直连完全相同。
5. **排障**：主机离线时访问返回 `host_offline`；桌面端查看「最近错误」与「累计重连次数」；若团队登录失效，重新登录后中继会自动使用新 Token 重连。

## 测试

```powershell
cd apps/team-server; cargo test --locked        # 服务端 RBAC / 锁 / 流式快照 / 审计 / M5 中继
cd apps/desktop/src-tauri; cargo test --locked  # 桌面端单测（含 AI 护栏/一致性/WindMouse/Kill-Switch/弱网远程控制）
cd apps/desktop; pnpm run build                 # tsc + vite build
node tools/local-api/xiya-client.test.mjs       # Local API 客户端测试
node tools/local-api/xiya-agent-sdk.test.mjs    # Agent SDK + 物理拟人化测试
```

## 开源协议

本项目基于 **AGPL-3.0** 协议开源，详见 [LICENSE](LICENSE) 与 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。
