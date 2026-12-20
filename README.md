# Xiya Browser（希雅浏览器）

<p>
  <img src="https://img.shields.io/badge/version-v0.4.3-4f8cff?style=flat-square" alt="Version v0.4.3" />
  <img src="https://img.shields.io/badge/license-AGPL--3.0-22c55e?style=flat-square" alt="License AGPL-3.0" />
  <img src="https://img.shields.io/badge/platform-Windows%20x64%20%2B%20Linux%20x64%20%2B%20macOS%20ARM64-0078d4?style=flat-square" alt="Windows x64, Linux x64, macOS ARM64" />
  <img src="https://img.shields.io/badge/stack-Tauri%202%20%2B%20Rust%20%2B%20React-f59e0b?style=flat-square" alt="Tauri 2 + Rust + React" />
  <img src="https://img.shields.io/badge/kernel-FingerprintChromium%20148-38bdf8?style=flat-square" alt="FingerprintChromium 148" />
  <img src="https://img.shields.io/badge/MCP-41%20Tools-a855f7?style=flat-square" alt="MCP 41 Tools" />
</p>

**Xiya Browser** 是一套开源、免费、可商用的 **PC 多账号指纹浏览器 + 云手机（VMOS Edge K30）统一控制台**，基于 **Tauri 2 + Rust + React** 构建，底层浏览器内核锁定通过 M0 全项实测的 **FingerprintChromium `148.0.7778.215`**。

单机形态提供隔离指纹环境、**41 工具闭环 Local REST API / MCP**、物理级 AI 拟人化护栏、**云手机实时 H.264/WebCodecs 投屏与一键群控控制台**以及 **多订阅 VPN / 机场订阅导入与 TCP 测速**；团队形态提供 **自托管 E2EE 团队协作**与**零公网端口**的 PC / 云手机远程监工台反向中继（**Team Server v0.7.1，`v0.4.3` 无需升级服务端**）。

## 核心能力总览

| 模块 | 核心能力摘要 |
|---|---|
| **PC 指纹浏览器（M1）** | 双主题 UI（暗夜 / 日照）、自定义分组、独立用户目录与 `--fingerprint` 种子、6 源 GeoIP 多数投票对齐、硬代理熔断转发桥（Kill-Switch 阻断回退直连）、MV3 扩展挂载、本机加密存储（Windows DPAPI / Linux Secret Service / macOS `--use-mock-keychain`） |
| **云手机（VMOS Edge K30）** | 多宿主机管理与实时 KPI（含 Swap 水位告警）、实例生命周期（创建 / 启停 / 重启 / 重置 / 克隆 / 一键新机）、**`@vmosedge/web-sdk` 实时 H.264/WebCodecs 投屏工作台（1~4 路并排 + 原生多指触控 + 一键群控，经 Rust 本地 Loopback WS 桥安全透传）** 与 ADB 命令；一机一 IP `shared-mihomo TPROXY`（fail-close + 容器禁 IPv6 + 真实出网拨测 + 可选链式 `transit` 中转 + `409` 旧版冲突一键切换） |
| **网络代理 & VPN 订阅** | 「网络代理」行内一键批量绑定到多台云手机并默认附带局域网直连白名单；支持粘贴 VPN / 机场订阅链接（仅 `http://` / `https://`，拒绝 `file://` 与回环地址）、明文 URI、Base64、Clash 单行/多行块级 YAML；节点加密保存在本机（**当前 VPN 节点用于云手机内置 mihomo，PC Chromium 仍走 HTTP / SOCKS5 代理桥**） |
| **41 工具 MCP / Local API（M2+）** | 25 个浏览器 / 团队 / AI 拟人化工具 + 16 个 `edge_*` 云手机控制工具（自动附带官方 VMOS 原生 Control MCP SSE 地址，详见 [vmos-edge-mcp-and-skills.md](docs/vmos-edge-mcp-and-skills.md)）；`xiya-agent-sdk.mjs` 提供浏览器与物理拟人化自动化 |
| **E2EE 团队协作（M3+）** | 自托管 Team Server（Argon2id + 4 角色 RBAC、环境独占锁、29 类责任审计 + CSV 导出、微信一键接入码）；团队会话快照**只同步 Cookies 与站点存储白名单，不同步 `Login Data`（已保存密码）和 `Web Data`** |
| **远程监工台 3.0 & 反向中继（M4 · M5）** | `/remote` 提供 PC 浏览器缩略图巡检墙 + `XYF1` 二进制接管，并新增「**云手机（边缘实机）**」远程面板（`/remote/api/edge/*`：`check_auth` + CSRF + `viewer` 只读 `403` + TTL 90s 独占锁、自动剔除 `adi_pass` 与脱敏凭据）；经 Team Server `ws_bin_v1` 主动外连中继，**无需暴露 K30 的 `18182`/`18185` 到公网** |

## 系统架构

```mermaid
flowchart LR
  Desktop["Xiya 桌面端 (Tauri 2 + Rust + React)"]
  Desktop --> Kernel["FingerprintChromium 148 (独立环境 + MV3)"]
  Desktop --> Proxy["Rust 本地代理桥 (HTTP / SOCKS5)"]
  Desktop --> Edge["局域网 VMOS Edge K30 (:18182 云手机 + mihomo)"]
  Desktop --> LocalAPI["Local REST API / MCP (127.0.0.1 · 41 工具)"]
  Desktop <-->|"E2EE 同步 / 独占锁 / ws_bin_v1"| TeamServer["自托管 Team Server (Axum + SQLite)"]
  Mobile["手机 / 出差笔记本 (浏览器直连)"] <-->|"HTTPS / WSS · /relay/{hostId}/remote"| TeamServer
  Mobile -.->|"局域网 / Tailscale 直连 · :18950/remote"| Desktop
```

## 快速下载与安装

前往 [GitHub Releases 最新版本](https://github.com/LUTAO581314/xiya-browser/releases/latest) 下载桌面端安装包（当前桌面端版本 **v0.4.3**，配套 **Team Server v0.7.1** 独立发版）。

### 桌面端 v0.4.3 安装包

| 文件 | 平台 | 说明 |
|---|---|---|
| [`Xiya-Browser-0.4.3-windows-x64.msi`](https://github.com/LUTAO581314/xiya-browser/releases/download/v0.4.3/Xiya-Browser-0.4.3-windows-x64.msi) | Windows x64 | 一体化桌面安装包，内置 `FingerprintChromium 148.0.7778.215` 与许可证声明，安装后从开始菜单启动 |
| [`Xiya-Browser-0.4.3-macos-arm64.dmg`](https://github.com/LUTAO581314/xiya-browser/releases/download/v0.4.3/Xiya-Browser-0.4.3-macos-arm64.dmg) | macOS 12+ Apple Silicon | 临时签名，尚未通过 Apple 公证；**不支持 Intel** |
| [`Xiya-Browser-0.4.3-linux-x64.deb`](https://github.com/LUTAO581314/xiya-browser/releases/download/v0.4.3/Xiya-Browser-0.4.3-linux-x64.deb) | Ubuntu 24.04 x64 | 安装、依赖、备份与安全边界见 [docs/unix-desktop.md](docs/unix-desktop.md) |
| [`SHA256SUMS.txt`](https://github.com/LUTAO581314/xiya-browser/releases/download/v0.4.3/SHA256SUMS.txt) | 全平台 | 统一 SHA-256 校验文件，可用 `Get-FileHash -Algorithm SHA256` 或 `sha256sum -c` 核对 |

> K30 云手机代理实测说明：CBS `1.1.9.3.1` 的 bridge 实例实际由 `engineType=1` 的 FFI 单实例 mihomo 承载；`cbs_proxy_get` 恒报 `engineType=1 / applied_rev=0` 仅作诊断。真实生效字段是请求中的 `nodes`（单跳 `[exit]`，双跳 `[transit, exit]`，K30 自动为 exit 注入 `dialer-proxy`）；本版已修复 `ws-opts` / `skip-cert-verify` / SOCKS5 `username` 等字段透传，并支持「VPN 订阅节点中转 → 静态 SOCKS5 落地」双跳链路。

内置的 `canvas-text-fix` 扩展会校准 Chromium 148 上被指纹噪声缩小的 `measureText` 文本宽度，保留 Canvas 指纹伪装的同时保证文字排版正常。

## 云手机快速上手（5 步）

1. **添加宿主机**：打开左侧栏「**云手机**」，添加局域网内的 VMOS Edge K30 地址（如 `http://192.168.1.106:18182`），查看心跳、CPU/内存/存储/温度、镜像与机型（ADI）。
2. **创建或管理实例**：点击「+ 创建云机」拉取镜像与 ADI 机型列表，或对已有实例执行启停、重启、重置、克隆、一键新机、实时截图预览与复制 ADB 命令。
3. **准备代理或 VPN 订阅**：在「**网络代理**」中管理 HTTP / SOCKS5 代理，或点击「VPN 订阅导入」粘贴购买的订阅链接 / 明文节点 URI / Base64 / Clash inline YAML（本机加密存储）。
4. **绑定一机一 IP 透明代理**：在「网络代理」行内点击「**云手机**」批量绑定，或在云手机详情中配置，默认使用 `shared-mihomo TPROXY`（fail-close、容器禁 IPv6、支持勾选 `transit` 链式代理中转；遇到旧版 `409` 冲突可一键切换）。
5. **团队远程接管（可选）**：启用「远程监工台」与「Team Server 反向中继」后，成员可在 `/relay/<hostId>/remote` 的「云手机（边缘实机）」面板中查看状态、截图、启停与绑定代理。

> **安全提示**
> - **切勿将 K30 的 `18182` / `18185` 端口映射到公网**；远程操作请走 Tailscale 私有网络或 Team Server 反向中继。
> - `cbs_proxy_stop` 为 **fail-open**（停止代理后实例将恢复宿主机直连）。**切换节点时请直接覆盖绑定，不要先点击停止**。

## 核心特性

### M1 单机指纹浏览器

- **双主题设计系统**：Obsidian Precision（暗夜）↔ Frosted Aura Daylight（日照）一键切换、4 种品牌主色、紧凑表格 / 卡片双密度。
- **环境与分组**：无限本地隔离环境、动态自定义分组、固定 `--fingerprint` 种子、7 标签详情抽屉（概览 / 指纹 / 网络 / 启动 / 数据 / 安全 / 活动）。
- **Rust 本地代理桥**：每环境分配动态无密码本地端口，透明转发至带账密的上游 HTTP / SOCKS5 代理；启动前并发比对 6 家地理库（`ipwho.is` / `ip-api.com` / `ipinfo.io` / `geojs.io` / `ipquery.io` / `country.is`）按多数投票对齐时区/语言；代理连通性失败即阻断启动，启用硬代理熔断后转发桥返回 `502 X-Xiya-Kill-Switch: engaged`，绝不回退直连。
- **Chrome 扩展库 & 内核清单**：导入已解压 MV3 扩展并按平台自动挂载；`kernel/manifest.json` 记录推荐版本与下载 SHA-256。
- **本机加密存储与自检清洗**：Windows 走 DPAPI，Linux 走 Secret Service，macOS 走 `--use-mock-keychain`；内置六项环境自检与保留 Cookie / 登录态的无损一键清洗。

### M2+ 41 工具 Local REST API / MCP & 物理级 AI 拟人化

详见 [docs/local-api.md](docs/local-api.md)。

- **25 个浏览器 / 团队 / AI 拟人化 MCP 工具**：`list_profiles`、`list_proxies`、`test_proxy`、`create_profile`、`bind_proxy`、`update_profile_tags`、`check_profile_consistency`、`launch_profile`、`close_profile`、`list_sessions`、`inject_cookies`、`export_cookies`、`export_storage_state`、`import_storage_state`（含 IndexedDB）、`page_navigate`、`page_snapshot`（AXTree）、`page_screenshot`、`human_click`、`human_type`、`human_scroll`、`manage_guardrails`、`list_team_posts`、`download_team_media`、`update_team_post_status`、`page_upload_files`。
- **16 个云手机 MCP 工具（`edge_*`，对应 Local REST `/api/v1/edge/*`）**：`edge_list_hosts`、`edge_host_status`、`edge_list_instances`、`edge_create_instance`、`edge_instance_action`、`edge_proxy_get`、`edge_proxy_set`、`edge_proxy_stop`、`edge_proxy_probe_egress`、`edge_screenshot`、`edge_adb_info`、`edge_exec_shell`、`edge_gps_inject`、`edge_install_apk_batch`、`edge_upload_file_batch`、`edge_update_user_prop`。
- **官方零依赖浏览器 Agent SDK（`tools/local-api/xiya-agent-sdk.mjs`）**：提供 `createXiyaAgentClient` 与独立物理拟人化工具（`generateWindMousePath`、`gaussianPointInBox`、`logNormalTypingPlan`、`inertialWheelFrames`、`attachHumanizerToCdpSession`），支持端口漂移恢复、`NEEDS_HUMAN_TAKEOVER` / `RATE_LIMIT_COOLDOWN` 透传与团队派单闭环。（*注：SDK 辅助方法目前覆盖浏览器与团队派单；云手机请通过 `/api/v1/edge/*` 或 MCP `edge_*` 调用。*）
- **AI 频控护栏与风控接管**：按环境配置每小时/每日动作上限、每日启动上限、静默时段与自动冷却；遇到掉线、2FA/SMS、CAPTCHA/Turnstile 或限流弹窗时立即触发 `NEEDS_HUMAN_TAKEOVER` 并推送 Webhook。

### M3 自托管 E2EE 团队协作（Team Server v0.7.1）

- **Team Server**（`apps/team-server`，纯 Rust 单二进制 + 内嵌 SQLite，AGPL-3.0）：4 角色 RBAC（服务端强制）、Argon2id 密码、Session Token 仅存 SHA-256、环境独占锁（TTL 90s + 心跳续租 + 管理员强制解锁）、乐观锁（`expectedRevision`）、全链路 29 类责任审计 + CSV 导出。
- **端到端加密与明确同步边界**：服务端绝不接收 Vault Key 或明文 Cookie；桌面端使用 AES-256-GCM 加密白名单会话文件（Cookies / Local Storage / Session Storage / IndexedDB / Preferences）。**浏览器「保存的密码」（`Login Data`）与 `Web Data` 不属于团队会话快照，始终保留在各设备本机**。
- **跨平台 Cookie 便携传输**：Cookies 上传前在内存 SQLite 副本中转换为便携格式，解包时先在内存中按目标系统重新加密再原子暂存；Linux 使用桌面 Secret Service（服务不可用时拒绝启动，不降级 basic store），旧 `v10` Cookie 仅用于兼容迁移读取并保留原数据。
- **单机零回归与一键开服**：默认 `team.enabled = false`；「团队管理 → 连接与同步」内置免命令行一键启停内嵌 Team 服务。

### M4 远程监工台 3.0 & M5 反向中继（PC + 云手机）

- **主机内置远程监工服务**（默认关闭）：仅监听本机 / 局域网 / Tailscale，常量时间口令比对 + IP 限流 + `HttpOnly; SameSite=Strict` 会话 Cookie；单文件内嵌 HTML（`remote_ui.html`），零外部 CDN。
- **PC 浏览器接管**：实时缩略图巡检墙、`XYF1` 二进制帧推送、触屏/键鼠/中文输入透传、标签页切换、清晰度调节与 5 渠道手机 Webhook 告警（飞书 / 企业微信 / Telegram / Bark / 自定义）。
- **云手机远程接管（v0.3.8 新增）**：挂载 `/remote/api/edge/*`，复用 `check_auth` 与写操作 CSRF 校验；`viewer` 角色写操作返回 `403`；内存级设备独占锁（TTL 90s）；`/instances` 自动剔除 `adi_pass` 并脱敏代理凭据，`/proxies` 仅返回不含账密的节点摘要。
- **Team Server 反向中继（`ws_bin_v1`）**：主机仅监听 `127.0.0.1:18950`，通过团队 Token 主动外连 `/api/v1/relay/host`，公网零端口暴露；直连 `/remote` 与中继 `/relay/<hostId>/remote` 复用同一份前端页面。

### 应用更新与多语言字体兼容

- **检查更新**（「设置 › 关于与更新」）：对照 GitHub Releases 最新版本；Windows x64 支持下载并校验 SHA-256 后一键打开安装器。
- **多语言字体兼容**（默认开启）：使用系统字体回退，避免字体过滤导致中日韩及南亚/东南亚文字方框。

## 本地开发与构建

```powershell
cd apps/desktop
pnpm install
pnpm run dev      # 仅启动前端预览
pnpm tauri dev    # 启动完整 Tauri 2 桌面应用
pnpm tauri build  # 构建 Windows x64 MSI，输出至 src-tauri/target/release/bundle/msi
```

Windows x64 构建使用仓库 `kernel/148.0.7778.215` 下已解压的内核；开发时可用 `XIYA_KERNEL_DIR` 指定内核根目录。

## 自托管 Team Server 部署（v0.7.1）

### 方式一：1 核 1G Linux 一键安装（推荐）

适用于 Ubuntu / Debian / CentOS / Rocky / AlmaLinux / AlibabaCloud / OpenCloudOS，服务端采用 `x86_64-unknown-linux-musl` 静态编译与 64 KiB 零 OOM 流式快照，默认 `MemoryMax=512M` 并按需补齐 1 GiB Swap：

```bash
curl -fsSL https://raw.githubusercontent.com/LUTAO581314/xiya-browser/main/deploy/team-server/install-linux-1c1g.sh -o install-linux-1c1g.sh
chmod +x install-linux-1c1g.sh
sudo ./install-linux-1c1g.sh
```

HTTPS 与 `wss://` 反向中继配置见 [deploy/team-server/README.md](deploy/team-server/README.md) 与 [Caddyfile.example](deploy/team-server/Caddyfile.example)。

### 方式二：Docker Compose

```powershell
cd deploy
cp .env.example .env
docker compose up -d --build
curl http://127.0.0.1:18900/health
```

- 数据卷：Docker 命名卷 `xiya-team-data`（`team.db` + `blobs/` 密文快照），建议定期备份；改用宿主机目录 `./data:/data` 时需先在 Linux 上执行 `mkdir -p ./data && sudo chown -R 10001:10001 ./data`。
- 环境变量：`XIYA_TEAM_BIND`（默认 `0.0.0.0:18900`）、`XIYA_TEAM_DATA_DIR`（默认 `/data`）、`XIYA_LOCK_TTL_SECS`（默认 `90`）、`XIYA_MAX_SNAPSHOT_MB`（默认 `50`）。
- 源码直跑：`cargo run --release --manifest-path apps/team-server/Cargo.toml`。

## 远程监工与反向中继启用步骤

1. **开启本地远程监工**：「本地 API 与 MCP → 远程监工」开启服务并设置访问口令；仅走反向中继时监听 `127.0.0.1:18950` 即可，局域网/Tailscale 直连则选择对应内网 IP。
2. **启用反向中继（推荐）**：先在「团队管理」登录 Team Server，再开启「经 Team Server 反向中继」并填写唯一 `hostId`（如 `my-pc`）。状态变为「已连接」后，复制 `https://<team-server>/relay/<hostId>/remote` 给手机或团队成员访问。
3. **排障**：主机离线返回 `404 host_offline`，隧道超时返回 `504 relay_timeout`；可在桌面端查看「最近错误」与「累计重连次数」。

## 测试与质量门禁

```powershell
python tools/quality/check_quality.py                # 代码质量与基线门禁（含审计报告）
cd apps/team-server; cargo test --locked             # 服务端 RBAC / 锁 / 流式快照 / 审计 / 中继
cd apps/desktop/src-tauri; cargo test --locked       # 桌面端单测（含 K30 / VPN / 远程云手机 / Kill-Switch）
cd apps/desktop; pnpm run build                      # tsc + vite build
node --test tools/local-api/xiya-client.test.mjs tools/local-api/xiya-agent-sdk.test.mjs
```

更多说明见 [CHANGELOG.md](CHANGELOG.md)、[docs/code-quality-audit.md](docs/code-quality-audit.md)、[docs/local-api.md](docs/local-api.md) 与 [docs/unix-desktop.md](docs/unix-desktop.md)。

## 开源协议

本项目基于 **AGPL-3.0** 协议开源，详见 [LICENSE](LICENSE) 与 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。
