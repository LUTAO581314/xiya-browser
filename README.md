# Xiya Browser（希雅浏览器）

<p>
  <img src="https://img.shields.io/badge/version-v0.5.4-4f8cff?style=flat-square" alt="Version v0.5.4" />
  <img src="https://img.shields.io/badge/license-AGPL--3.0-22c55e?style=flat-square" alt="License AGPL-3.0" />
  <img src="https://img.shields.io/badge/platform-Windows%20x64%20%2B%20Linux%20x64%20%2B%20macOS%20ARM64-0078d4?style=flat-square" alt="Windows x64, Linux x64, macOS ARM64" />
  <img src="https://img.shields.io/badge/stack-Tauri%202%20%2B%20Rust%20%2B%20React-f59e0b?style=flat-square" alt="Tauri 2 + Rust + React" />
  <img src="https://img.shields.io/badge/kernel-FingerprintChromium%20148-38bdf8?style=flat-square" alt="FingerprintChromium 148" />
  <img src="https://img.shields.io/badge/MCP-41%20Tools-a855f7?style=flat-square" alt="MCP 41 Tools" />
</p>

**把 PC 多账号指纹浏览器、物理云手机（VMOS Edge K30）、双跳纯净代理与 AI 自动化，装进同一个外贸工作台。**

Xiya Browser 是**开源、免费、可商用**（AGPL-3.0）的 **「PC 多账号指纹浏览器 + 物理云手机（VMOS Edge K30）+ AI 自动化」一体化外贸工作台**。数据 100% 留在你的电脑或自有服务器里：不把账号 Cookie 存到第三方云端，不按窗口/按台收月租，也不用再分别购买「指纹浏览器 + 云手机 + 自动化脚本」三套工具。

<p align="center">
  <img src="apps/desktop/public/guide/guide-profiles.png" alt="Xiya Browser 环境配置与指纹防关联工作台" width="49%" />
  <img src="apps/desktop/public/guide/guide-cloud-phone.png" alt="Xiya Browser 云手机 K30 监控、投屏群控与双跳代理" width="49%" />
</p>
<p align="center">
  <img src="apps/desktop/public/guide/guide-proxies.png" alt="Xiya Browser 网络代理、VPN 订阅与国别测活" width="76%" />
</p>

> 截图中的 IP、节点名、账号与宿主机地址均为脱敏演示数据（RFC 5737 示例地址与虚构示例节点）。
> 面向老板、种子客户与渠道合作方的 3 分钟非技术版说明：[**产品定位与商业价值说明（docs/product-overview.md）**](docs/product-overview.md)。

**快捷导航**
[为什么做它](#why) · [核心能力](#capabilities) · [客户价值与竞品对比](#value) · [典型场景](#scenarios) · [快速下载](#download) · [云手机与双跳代理上手](#edge-quickstart) · [AI 41-MCP 接入](#mcp) · [自托管团队协作](#team) · [技术架构与开发](#architecture)

<a id="why"></a>
## 为什么做 Xiya Browser？

做外贸和跨境矩阵的人，真正卡住的通常不是「有没有浏览器」，而是下面四笔账：

1. **商业软件 + 云手机按月烧钱太贵**：商业指纹浏览器通常按窗口数 × 月付费，商业云手机按台 × 月租赁；账号越多、矩阵越大，固定月费越高，而且往往还要再叠加代理、脚本和自动化工具。
2. **账号 Cookie 存在第三方云端不安全**：很多 SaaS 方案会把登录态、Cookie 甚至账号资料托管在服务商云端；一旦服务商风控、跑路或出现数据泄露，账号资产跟着受牵连。
3. **PC、手机、代理和 AI 各自割裂**：PC 指纹浏览器、物理安卓云手机、住宅代理和自动化脚本来自不同厂商；普通 Playwright 脚本缺指纹隔离、缺防漏真 IP、没有频控与人工接管，遇到验证码/风控很容易封号。
4. **团队协作容易撞号、难交接**：多人共用账号时，谁在操作、谁锁了环境、Cookie 最新版本在哪台电脑上，往往靠群聊口头同步，既容易撞号，也很难追溯责任。

Xiya Browser 的选择是：**把执行底座做成开源、免费、可商用，把数据主权留在客户手里，把 PC + 手机 + 代理 + AI + 团队协作收进一个工作台。**

<a id="capabilities"></a>
## 核心能力与服务

### 1. PC + 物理云手机统一防关联阵地

- **PC 指纹浏览器**：内置 **FingerprintChromium 148**（`148.0.7778.215`），构建期预置 `chrome.dll` TextMetrics 补丁（`tools/patch-kernel-148-textmetrics.ps1`）并在只读安装目录下提供可写短路径兜底（`S1-BUG-001`）；为每个环境生成独立用户目录、独立 `--fingerprint` 种子、6 源 GeoIP 多数投票时区/语言对齐、Happy Eyeballs 并发测活竞速（`10s` 负缓存），支持统一 `Relay + Exit`（`VLESS + Reality` 经受管 `sing-box 1.14.8`，零本机 VPN/TUN），以及本地代理硬熔断（Proxy Kill-Switch）——代理失效时直接阻断，绝不回退真实本地 IP。
- **VMOS Edge K30 物理云手机**：把局域网内的 K30 边缘实机接入同一个控制台，统一管理实例生命周期（创建/启停/重启/克隆/重置/一键新机/ADB）、**H.264 实时投屏（1~4 路并排）、原生多指触控与一键群控**。
- **一机一双跳纯净 IP**：云手机实例使用 K30 内置 mihomo TPROXY 透明代理（每实例独立 FFI mihomo；fail-close、容器禁 IPv6）；支持「VPN 订阅节点作为高速中转 `transit` + 静态住宅 SOCKS5 作为落地出口」双跳链路，并可通过真实出网拨测显示**出口 IP、归属国家/地区/城市、延迟与失败原因**。
- **宿主机运维可视化**：K30 的 CPU / 内存 / **主存储 `/userdata`** / 温度 / Swap 水位 / 实例数一屏可见；Swap 按压力分级提示（zram 场景优先停闲置云机，不建议盲目扩容）；内置「批量测出网」。
- **团队共享云手机中继（v0.5.0 新增，强烈建议 Team Server v0.8.2）**：宿主机在「云手机」页勾选「通过 Team Server 反向中继共享给团队成员」后，异地成员在自己桌面端的「云手机」页直接选择「团队中继共享」宿主机即可使用，**无需暴露 K30 内网地址或任何公网端口**；`ws_bin_v2` 有序无损二进制通道（`256` 帧 / `8 MiB` 有界 FIFO，慢消费者触发 WebSocket `1013 ordered_stream_slow` 关闭）承载 H.264 视频与触控，同一云机只允许 1 名成员持有触控独占锁，`viewer` 只读观看；网关层强制 Bearer 鉴权、剥离伪造 `x-xiya-team-*` / `x-xiya-relay-*` 头并执行 RBAC。**最低需 Team Server v0.8.0，强烈建议同步升级至 v0.8.2**（启用 `TS-SEC-001`、`TS-PERF-001` 与 `K30-SEC-001`）；1 路 H.264 投屏建议带宽 ≥2 Mbps，小带宽或慢消费者断开时可一键降级到截图操控模式。中继模式下成员端不提供 ADB 连接（`403 EDGE_RELAY_UNSUPPORTED`，不下发宿主内网地址）；远程 Shell 仅团队 owner/admin 可执行（operator 返回 `403 REMOTE_ADMIN_REQUIRED`，viewer 返回 `403 REMOTE_ROLE_FORBIDDEN`），截图操控兜底走受控输入接口；实时投屏顶栏的「中继延迟」仅表示本机桥接 ↔ Team Server 的 WebSocket RTT，不代表 K30 端到端或解码延迟。

### 2. 原生 AI 自动化“机械手”（41 工具 MCP）

- **41 工具闭环 MCP**：`25 个浏览器 / 团队 / 拟人化工具 + 16 个云手机 edge_* 工具`，覆盖环境管理、代理测活、Cookie 注入/导出、页面导航/快照/上传、拟人点击/输入/滚动、团队派单、以及云手机截图/启停/Shell/GPS/批量安装 APK/真实出网拨测等。
- **无 `Runtime.enable` 隐身感知**：通过 AXTree 读取页面，不暴露明显自动化特征；WindMouse/Gaussian/LogNormal/Inertial 物理拟人轨迹，支持官方零依赖 SDK（`tools/local-api/xiya-agent-sdk.mjs`）。
- **频控护栏与人工接管**：按环境配置每小时/每日动作上限、每日启动上限、静默休息时段与自动冷却；遇到验证码/风控/掉线立即标记 `NEEDS_HUMAN_TAKEOVER`，经飞书 / 企业微信 / Telegram / Bark Webhook 推送并转人工接管，不在 AI 里硬绕过。
- **官方 VMOS 原生云机 MCP SSE**：自动附带官方 Control MCP SSE 地址，详见 [docs/vmos-edge-mcp-and-skills.md](docs/vmos-edge-mcp-and-skills.md)。

### 3. 数据私有的低成本团队协作

- **1 核 1G 自托管**：Team Server 纯 Rust 单二进制 + SQLite，1 核 1G Linux VPS 一键安装；桌面端也可本机一键开服。
- **端到端加密（E2EE）**：服务端不接收 Vault Key 或明文 Cookie；桌面端以 `zstd` level 3 压缩（向下兼容读取旧版 `gzip` 快照，团队共享建议全员升级至 **v0.5.4+**）并以 AES-256-GCM 加密白名单会话文件，支持上传并发合并与 `800ms` 自动共享防抖；**团队快照只同步会话白名单数据（Cookies、历史记录 History、书签 Bookmarks、Visited Links、Local Storage / Session Storage / IndexedDB、扩展设置与 Preferences），不同步浏览器保存的密码数据库 `Login Data` 与 `Web Data`**。
- **防撞号与可追溯**：环境独占锁（TTL 90s + 心跳续租）、4 角色 RBAC（`v0.5.3` / `v0.8.1` 起允许 `operator` 在授权分组内上传自有环境与代理，扩展共享/删除/密钥生成仍限 Owner/Admin）、29 类责任追踪审计（`v0.8.2` 起 `GET /api/v1/audit-logs` 仅 `owner/admin` 可查）+ CSV 导出、微信一键邀请码接入。
- **零公网端口远程监工台 3.0**：PC 与云手机远程面板（`/remote/api/edge/*`），优先经 Team Server `ws_bin_v1` / `ws_bin_v2` 反向中继让主机主动外连；**无需把 K30 的 `18182` / `18185` 暴露到公网**。团队中继云手机完整使用说明见下方「团队共享云手机」。

<a id="value"></a>
## 客户价值与竞品对比

### 三笔账：省钱、安全、人效

- **经济账（省钱）**：商业方案常见计费方式是「指纹浏览器按窗口数 × 月费」+「云手机按台 × 月租」+ 代理/自动化工具订阅；Xiya Browser 桌面端开源免费、可商用，硬件与带宽由自己掌握（自备 K30，团队服务只需一台 1 核 1G 小服务器）。**具体能省多少取决于账号数量、租期与硬件采购价，可按下方公式按自己的报价测算**：
  `年度成本 ≈ 自备硬件/带宽 + 服务器（可选 1H1G）− 商业窗口月费×12×窗口数 − 云手机月租×12×台数 − 自动化工具订阅`
- **安全账（数据私有）**：账号 Cookie 与配置在本机加密（Windows DPAPI / Linux Secret Service / macOS 本地密钥）；代理异常时硬熔断/ fail-close，防止真实 IP 泄露；团队协作走 E2EE，服务端不掌握明文 Cookie 与 Vault Key；密码数据库不进入团队快照。
- **人效账（效率与可控）**：PC 浏览器与 K30 物理云手机统一在一个工作台；AI 通过 41 工具 MCP 自动执行重复操作，遇风控转人工接管；团队用独占锁、审计、协同派单减少撞号与扯皮。

### 为什么要选 Xiya？竞品对比

| 对比维度 | 商业指纹浏览器（按窗口月付） | 商业租赁云手机 | 普通开源脚本（Playwright 等） | **Xiya Browser** |
|---|---|---|---|---|
| **费用模式** | 按窗口数 × 月订阅，矩阵越大越贵 | 按台 × 月租赁，长期持续计费 | 软件免费，但需自行维护脚本与基础设施 | **桌面端开源免费、可商用；自备硬件/1H1G 服务器，无按窗口/按台软件月租** |
| **账号 Cookie 归属** | 多数在服务商云端或需额外方案 | 在服务商 Android 环境/云端 | 自管，但缺少加密与快照治理 | **本机加密存储；团队自托管 E2EE，服务端不持明文 Vault Key/Cookie** |
| **PC + 手机一体化** | 通常只覆盖 PC 浏览器 | 通常只覆盖手机 | 需自己分别拼接两套方案 | **同一控制台统一 PC 指纹环境 + K30 物理云手机 + H.264 投屏群控** |
| **AI 原生防封接入** | 少有原生 MCP/拟人化操作 | 接口分散或需另购 | 有页面自动化，但缺指纹隔离、频控与人工接管 | **41 工具 MCP + 无 Runtime.enable AXTree + 物理拟人轨迹 + 频控护栏 + 人工接管闭环** |
| **断网防漏真 IP** | 部分产品有代理检测，能力不一 | 多数靠云端网络策略 | 需自己实现代理校验与失败阻断 | **PC 端 Rust 代理桥硬熔断（Kill-Switch）+ 云手机 TPROXY fail-close + 真实出网拨测** |
| **团队私有化协作** | 多数为 SaaS 协作，数据在第三方 | 多数绑定服务商平台 | 基本没有团队锁/审计/派单 | **自托管 Team Server（1H1G）+ E2EE 同步 + 90s 独占锁 + 29 类责任追踪审计 + 零公网端口反向中继** |

> 注：以上为产品能力/架构层面的客观对比，不构成对任何具体商业产品的报价或法律评价；实际选型请以各厂商最新报价与条款为准。

<a id="scenarios"></a>
## 典型适用场景

- **外贸社媒矩阵养号发帖**：LinkedIn / Facebook / WhatsApp / TikTok / Instagram 多账号一环境一代理隔离，配合静默时段与频控降低关联风险。
- **跨境多店铺隔离运营**：每个店铺/账号独立指纹、独立代理、独立 Cookie 与本地加密存储，高价值账号可用住宅双跳落地 IP。
- **AI Agent 自动化获客与人工接管**：AI 通过 41 工具 MCP 自动巡检、发帖、回填结果；遇到验证码/风控自动转人工接管并推送 Webhook。
- **剪辑与运营协同派单**：剪辑上传成片到 1H1G 媒体池，运营或 AI 按派单指令下载、发布、回填链接，团队频道实时同步。

<a id="download"></a>
## 快速下载与安装（v0.5.4）

前往 [GitHub Releases 最新版本](https://github.com/LUTAO581314/xiya-browser/releases/tag/v0.5.4) 下载安装包（桌面端 **v0.5.4**，配套 **Team Server v0.8.2**）。v0.5.4 与 **Team Server v0.8.2** 完成 P0 中继网关强鉴权/RBAC 加固（`TS-SEC-001`）、`ws_bin_v2` 有序流零丢帧与慢消费者 `1013` 背压保护（`TS-PERF-001`）、Chromium 148 TextMetrics 构建期补丁与只读兜底（`S1-BUG-001`）、K30 出口脱敏与审计权限收紧（`K30-SEC-001`）、桌面 GUI 菜单/表格/按钮排版修复（`VIS-01`~`VIS-07`）、`proxy_bridge` SOCKS5 明文 HTTP 半关闭修复（`S1-NOTE-002`）、MCP 参数校验前置（`MCP-ORD-001`），以及 `zstd` 快照压缩、Happy Eyeballs 测活竞速与 K30 并发-5 拨测等 Phase 1 性能优化；**强烈建议同步升级 Team Server 至 v0.8.2**（团队共享 `zstd` 快照需桌面端 **v0.5.4+**，兼容读取旧 `gzip` 快照）。

| 文件 | 平台 | 说明 |
|---|---|---|
| [`Xiya-Browser-0.5.4-windows-x64.msi`](https://github.com/LUTAO581314/xiya-browser/releases/download/v0.5.4/Xiya-Browser-0.5.4-windows-x64.msi) | Windows x64 | 一体化桌面安装包，内置已补丁 `FingerprintChromium 148.0.7778.215` 与许可证声明，安装后从开始菜单启动 |
| [`Xiya-Browser-0.5.4-macos-arm64.dmg`](https://github.com/LUTAO581314/xiya-browser/releases/download/v0.5.4/Xiya-Browser-0.5.4-macos-arm64.dmg) | macOS 12+ Apple Silicon | 临时签名，**尚未通过 Apple 公证；不支持 Intel** |
| [`Xiya-Browser-0.5.4-linux-x64.deb`](https://github.com/LUTAO581314/xiya-browser/releases/download/v0.5.4/Xiya-Browser-0.5.4-linux-x64.deb) | Ubuntu 24.04 x64 | 安装、依赖、备份与安全边界见 [docs/unix-desktop.md](docs/unix-desktop.md) |
| [`Xiya-Team-Server-0.8.2-linux-x86_64`](https://github.com/LUTAO581314/xiya-browser/releases/download/v0.5.4/Xiya-Team-Server-0.8.2-linux-x86_64) | Linux x86_64（静态 musl） | Team Server v0.8.2 单二进制（中继强鉴权/RBAC、`ws_bin_v2` 背压与审计权限收紧），配套桌面端 v0.5.4；一键部署见 [deploy/team-server/README.md](deploy/team-server/README.md) |
| [`SHA256SUMS.txt`](https://github.com/LUTAO581314/xiya-browser/releases/download/v0.5.4/SHA256SUMS.txt) | 全平台 + Team Server | 统一 SHA-256 校验文件（含桌面端 3 个安装包与 Team Server 二进制），可用 `Get-FileHash -Algorithm SHA256` 或 `sha256sum -c` 核对 |

<a id="edge-quickstart"></a>
## 云手机与双跳中转 5 步上手

把 K30 和「高速中转 + 静态住宅落地 IP」拼起来，本质上是两步：

> **先让流量走“快且稳”的中转节点（`transit`），再让平台看到“干净”的静态住宅落地 IP（`exit`）。**
> 示例中：`SG-Transit-VLESS`（订阅节点，作为中转）→ `TH-Residential-SOCKS5`（静态住宅 SOCKS5，作为落地出口，示例 IP `203.0.113.42`）。
> K30 会在下发时自动为 exit 注入 `dialer-proxy` 指向 transit；实机直接出网的是落地 IP，而不是你的真实网络或中转节点 IP。

1. **添加宿主机**：打开左侧栏「**云手机**」，添加局域网内的 VMOS Edge K30 地址（示例 `http://198.51.100.10:18182`），即可看到心跳、CPU / 内存 / 主存储（`/userdata`）/ 温度、镜像与机型（ADI）。
2. **创建或管理实例**：点击「+ 创建云机」拉取镜像与 ADI 机型列表；对已有实例可启停、重启、重置、克隆、一键新机、实时截图预览、复制 ADB 命令，以及打开 H.264 投屏/群控工作台。
3. **准备节点**：在「**网络代理**」管理中导入 HTTP / SOCKS5 静态代理，或打开「VPN 订阅导入」粘贴订阅链接 / 明文节点 URI / Base64 / Clash YAML（支持明文 URI、Base64、Clash 单行/多行块级 YAML；仅允许 `http://` / `https://`，拒绝 `file://` 与回环地址，节点加密保存在本机）。
4. **绑定一机一双跳代理**：在「网络代理」行内点击「**云手机**」批量绑定，或在云手机行内「代理节点（点击快选）」选择：先把 VPN 订阅节点作为 `transit`，再选择静态住宅 SOCKS5 作为 `exit`（示例 `SG-Transit-VLESS` → `TH-Residential-SOCKS5`），默认附带局域网直连白名单；遇到旧版 `409 legacy proxy in use` 时界面会提示确认后再清理旧版代理并切换。
5. **拨测与远程（可选）**：点击「**测出网**」或工具栏「**批量测出网**」，确认真实出口 IP、国家/地区/城市与延迟；切到「API → 远程监工」或启用 Team Server 反向中继，即可在手机浏览器远程查看云手机截图、启停与代理状态。

> **实操与安全提示**
> - `anytls` / `trojan` 在当前 K30 CBS `1.1.9.3.1` 上不兼容，配置后界面会红标提示，请换成 `vless` / `hysteria2` / `shadowsocks` / `vmess` / `socks5` / `http`。
> - **切勿将 K30 的 `18182` / `18185` 端口映射到公网**；远程查看请走 Tailscale 私有网络或 Team Server 反向中继。
> - `cbs_proxy_get` 恒报 `engineType=1 / applied_rev=0` 仅作固件诊断；真实生效字段是请求中的 `nodes`（单跳 `[exit]`，双跳 `[transit, exit]`）。当前版本已修复 `ws-opts` / `skip-cert-verify` / SOCKS5 `username` 等字段透传。
> - **不要手动点击「停止代理」来切换节点**：停止代理是 fail-open，会把实例恢复宿主机直连；直接选新节点即可。客户端会按固件引擎能力安全重绑（`engineType=2` 原子覆盖；`engineType=1` 固件先清理旧绑定再下发，避免直接覆盖造成直连回落）。
> - 宿主机运维：主存储 `/userdata` 由 CBS `mmc_*` 字段展示（可能是系统 NVMe SSD 或板载 eMMC）；只有挂载额外扩展数据盘时才显示扩展盘。Swap 满时先看内存水位，zram 场景优先停闲置云机，不建议盲目扩容 zram。
> - **团队中继与 v0.5.4 体验加固**：经 Team Server 中继共享的云手机，成员端访问 ADB 返回 `403 EDGE_RELAY_UNSUPPORTED`、Shell 仅 owner/admin 可用（operator 返回 `403 REMOTE_ADMIN_REQUIRED`，viewer 返回 `403 REMOTE_ROLE_FORBIDDEN`），投屏顶栏「中继延迟」仅是本机桥接 ↔ Team Server 的 WebSocket RTT。`v0.5.4` 新增 K30 批量出网拨测默认并发度 `5`、Portal 化 `...` 行操作菜单（11 项完整可见不被裁切）、`adi_pass` / `s5_text` 全出口脱敏、`proxy_bridge` SOCKS5 / `sing-box` 明文 HTTP GET 半关闭修复，以及 `MCP-ORD-001` 参数校验前置（`INVALID_INPUT`）；并保留超长内核路径短路径缓存（`%LOCALAPPDATA%\XiyaBrowser\kr`）、弹窗 Esc 保护、代理拨测错误分类与 `formatReadableError` 可读错误解包。

<a id="mcp"></a>
## AI 41-MCP 接入

- **Local REST API / MCP**（默认仅监听 `127.0.0.1`，可配置允许的 Host/Origin）：详见 [docs/local-api.md](docs/local-api.md)。
- **25 个浏览器 / 团队 / 拟人化工具**：`list_profiles`、`list_proxies`、`test_proxy`、`create_profile`、`bind_proxy`、`update_profile_tags`、`check_profile_consistency`、`launch_profile`、`close_profile`、`list_sessions`、`inject_cookies`、`export_cookies`、`export_storage_state`、`import_storage_state`（含 IndexedDB）、`page_navigate`、`page_snapshot`（AXTree）、`page_screenshot`、`human_click`、`human_type`、`human_scroll`、`manage_guardrails`、`list_team_posts`、`download_team_media`、`update_team_post_status`、`page_upload_files`。
- **16 个云手机 MCP 工具（`edge_*`，对应 Local REST `/api/v1/edge/*`）**：`edge_list_hosts`、`edge_host_status`、`edge_list_instances`、`edge_create_instance`、`edge_instance_action`、`edge_proxy_get`、`edge_proxy_set`、`edge_proxy_stop`、`edge_proxy_probe_egress`、`edge_screenshot`、`edge_adb_info`、`edge_exec_shell`、`edge_gps_inject`、`edge_install_apk_batch`、`edge_upload_file_batch`、`edge_update_user_prop`。
- **官方零依赖 SDK** `tools/local-api/xiya-agent-sdk.mjs`：提供 `createXiyaAgentClient` 与物理拟人化工具（`generateWindMousePath`、`gaussianPointInBox`、`logNormalTypingPlan`、`inertialWheelFrames`、`attachHumanizerToCdpSession`），支持端口漂移恢复、`NEEDS_HUMAN_TAKEOVER` / `RATE_LIMIT_COOLDOWN` 透传与团队派单闭环。（*注：SDK 辅助方法目前覆盖浏览器与团队派单；云手机请通过 `/api/v1/edge/*` 或 MCP `edge_*` 调用。*）
- **官方 VMOS Control MCP SSE**：云手机工具与配置会自动附带官方 SSE 地址，见 [docs/vmos-edge-mcp-and-skills.md](docs/vmos-edge-mcp-and-skills.md)。

<a id="team"></a>
## 自托管团队协作（Team Server v0.8.2）

- **Team Server**（`apps/team-server`，纯 Rust 单二进制 + 内嵌 SQLite，AGPL-3.0）：4 角色 RBAC（服务端强制，支持 `operator` 上传自有环境/代理，扩展共享与删除资产限 Owner/Admin）、Argon2id 密码、Session Token 仅存 SHA-256、环境独占锁（TTL 90s + 心跳续租 + 管理员强制解锁）、乐观锁（`expectedRevision`）、29 类责任追踪审计（`GET /api/v1/audit-logs` 仅 `owner/admin` 可访问，`viewer`/`operator` 返回 `403`）+ CSV 导出。
- **明确同步边界**：服务端绝不接收 Vault Key 或明文 Cookie；桌面端使用 `zstd` level 3 压缩（向下兼容读取旧版 `gzip` 快照；同一团队建议全员升级至 **v0.5.4+**）与 AES-256-GCM 加密白名单会话文件（Cookies / History / Bookmarks / Visited Links / Local Storage / Session Storage / IndexedDB / Preferences 等），并启用上传并发合并与 `800ms` 自动共享防抖。**浏览器「保存的密码」（`Login Data`）与 `Web Data` 不属于团队会话快照，始终保留在各设备本机**。
- **跨平台 Cookie 便携传输**：Cookies 上传前在内存 SQLite 副本中转换为便携格式，解包时先在内存中按目标系统重新加密再原子暂存；Linux 使用桌面 Secret Service（服务不可用时拒绝启动，不降级 basic store），旧 `v10` Cookie 仅用于兼容迁移读取并保留原数据。
- **默认关闭与一键开服**：默认 `team.enabled = false`；「团队管理 → 连接与同步」内置免命令行一键启停内嵌 Team 服务。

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
- 环境变量：`XIYA_TEAM_BIND`（默认 `0.0.0.0:18900`）、`XIYA_TEAM_DATA_DIR`（默认 `/data`）、`XIYA_LOCK_TTL_SECS`（默认 `90`）、`XIYA_MAX_SNAPSHOT_MB`（服务端默认 `50`；1C1G 安装脚本写入 `32`）。
- 源码直跑：`cargo run --release --manifest-path apps/team-server/Cargo.toml`。

## 远程监工与反向中继启用步骤

1. **开启本地远程监工**：「本地 API 与 MCP → 远程监工」开启服务并设置访问口令；仅走反向中继时监听 `127.0.0.1:18950` 即可，局域网/Tailscale 直连则选择对应内网 IP。
2. **启用反向中继（推荐）**：先在「团队管理」登录 Team Server，再开启「经 Team Server 反向中继」并填写唯一 `hostId`（如 `my-pc`）。状态变为「已连接」后，复制 `https://<team-server>/relay/<hostId>/remote` 给手机或团队成员访问。
3. **排障**：主机离线返回 `404 host_offline`，隧道超时返回 `504 relay_timeout`；可在桌面端查看「最近错误」与「累计重连次数」。
4. **远程云手机面板**：`/remote/api/edge/*` 复用 `check_auth` 与写操作 CSRF 校验；`viewer` 角色写操作返回 `403`；内存级独占锁 TTL 90s；自动剔除 `adi_pass` 并脱敏代理凭据。
5. **团队中继与网关强鉴权（v0.5.0+ / Team Server v0.8.2，最低 v0.8.0）**：`/relay/:host_id/remote/*` 与 `/relay/:host_id/remote/ws/*` 仅保留 `GET`/`HEAD` `/remote` 与 `/remote/` 登录页公开，其余全部接口强制校验 `Authorization: Bearer` 会话（未鉴权返回 `401`），路径规范化拦截 `..` / `\` / `\0` / `//` / 编码穿越（`400`），无条件剥离外部伪造 `x-xiya-team-*` / `x-xiya-relay-*` 头并由服务端注入可信身份上下文。网关层直接执行 RBAC：`viewer` 禁写操作与 `touch`/`input`（`403 REMOTE_ROLE_FORBIDDEN`），非管理员禁 `/shell` 与 `/adb`（`403 REMOTE_ADMIN_REQUIRED`），跨组资源访问返回 `403 REMOTE_GROUP_FORBIDDEN`，未共享云机宿主返回 `403 edge_host_not_shared`。宿主机 `hello` 仅上报脱敏的 `sharedEdgeHosts` 摘要；成员通过 Bearer 鉴权的 `GET /api/v1/relay/edge/hosts` 发现共享宿主机，HTTP 走 `ANY /api/v1/relay/edge/{relay_host_id}/{*rest}`，投屏/触控 WebSocket 走 `GET /api/v1/relay/edge/{relay_host_id}/ws/*rest`（Token 只在 `Authorization` 头，不放 URL）。团队中继成员访问 `/instances/{db_id}/adb` 返回 `403 EDGE_RELAY_UNSUPPORTED`（不下发宿主 LAN ADB 地址），operator 截图操控兜底改走受控 `POST /instances/{db_id}/input`（成员端 Tauri `k30_relay_input`）。

## 团队共享云手机（v0.5.0 新增，强烈建议 Team Server v0.8.2）

让异地成员直接使用你局域网里的 K30 物理云手机，同时不暴露内网 IP、不开放公网端口、不共享代理密码：

1. **升级并登录**：桌面端升级到 **v0.5.4**，Team Server **强烈建议升级到 v0.8.2**（最低 v0.8.0，v0.8.1 支持 operator 自有环境/代理上传，v0.8.2 补齐中继网关鉴权/RBAC、`ws_bin_v2` 背压与审计收紧）；主控电脑在「团队管理」登录并连接 Team Server。
2. **开启远程监工与反向中继**：在「API → 远程监工」启用本地远程监工（仅监听 `127.0.0.1:18950`），再到「API → 反向中继」启用并设置唯一 `hostId`；同时在 K30 宿主机配置里勾选「通过 Team Server 反向中继共享给团队成员」。
3. **成员零配置接入**：成员登录同一 Team Server 后打开「云手机」，宿主机下拉框的「团队中继共享（经 Team Server）」分组会出现 `中继 · @owner` 的共享宿主机；选中后即可查看实例、执行真实出网拨测、打开 H.264 实时投屏与触控，无需知道宿主局域网 IP，也无需输入远程口令。
4. **权限与防撞车**：`viewer` 角色默认只读观看（网关与 host 端 `touch`/`input` 通道返回 `403 REMOTE_ROLE_FORBIDDEN`）；`operator` 建立 `touch` 后持有 90s TTL 独占锁（自动续租，断开自动释放），其他成员看到占用者后只读旁观；`owner / admin` 可强制接管解锁。写操作复用既有团队审计机制记录操作成员 `teamUsername`。团队中继成员端不提供 ADB 连接（返回 `403 EDGE_RELAY_UNSUPPORTED`，避免宿主局域网地址外泄）；远程 Shell 仅团队 owner/admin 可执行，operator 返回 `403 REMOTE_ADMIN_REQUIRED`、viewer 返回 `403 REMOTE_ROLE_FORBIDDEN`，低带宽截图操控兜底改走受控输入接口，不再下发任意 Shell。
5. **带宽与降级**：1 路 H.264 投屏建议 ≥2 Mbps；Team Server v0.8.2 对 `ws_bin_v2` 有序无损通道（`video/touch` 等，与 `/remote/ws/screencast/` 的 `LatestFrameSlot` 严格分离）使用 `256` 帧 / `8 MiB` 有界 FIFO（不丢帧、不乱序，上游等待超时 `5s`），慢消费者出站队列满时主动发送 WebSocket `1013 ordered_stream_slow` 关闭并通知宿主释放上游连接，界面提示一键切换「低带宽截图操控模式」，不会拖垮整个主机隧道或导致 OOM。实时中继会话顶栏显示「中继延迟 xx ms」，仅标注成员本机桥接 ↔ Team Server 的 WebSocket 往返时延（无新鲜采样显示 `— ms`），不代表 K30 端到端或解码延迟。

> 兼容性：老宿主机（仅 `ws_bin_v1`）连接 Team Server v0.8.2 不会崩溃，但共享云手机只读展示升级提示；新成员客户端连接 v0.7.1 老 Team Server 时会收到 `requires Team Server v0.8.0` 结构化升级提示。

<a id="architecture"></a>
## 技术架构、本地开发与质量门禁

```mermaid
flowchart LR
  Desktop["Xiya 桌面端 (Tauri 2 + Rust + React)"]
  Desktop --> Kernel["FingerprintChromium 148 (独立环境 + MV3)"]
  Desktop --> Proxy["Rust 本地代理桥 (HTTP / SOCKS5 / Relay+Exit · Kill-Switch)"]
  Desktop --> Edge["局域网 VMOS Edge K30 (:18182 云手机 + mihomo · H.264 投屏)"]
  Desktop --> LocalAPI["Local REST API / MCP (127.0.0.1 · 41 工具)"]
  Desktop <-->|"E2EE 同步 / 独占锁 / ws_bin_v1+v2 / edge relay"| TeamServer["自托管 Team Server v0.8.2 (Axum + SQLite)"]
  Mobile["手机 / 出差笔记本 (浏览器直连)"] <-->|"HTTPS / WSS · /relay/{hostId}/remote"| TeamServer
  Mobile -.->|"局域网 / Tailscale 直连 · :18950/remote"| Desktop
```

### 本地开发与构建

```powershell
cd apps/desktop
pnpm install
pnpm run dev      # 仅启动前端预览
pnpm tauri dev    # 启动完整 Tauri 2 桌面应用
pnpm tauri build  # 构建 Windows x64 MSI，输出至 src-tauri/target/release/bundle/msi
```

Windows x64 构建使用仓库 `kernel/148.0.7778.215` 下已解压的内核；开发时可用 `XIYA_KERNEL_DIR` 指定内核根目录。

### 测试与质量门禁

```powershell
python tools/quality/check_quality.py                # 代码质量与基线门禁（含审计报告）
python -m unittest discover -s tools/quality -p "test_*.py" -v
cd apps/team-server; cargo test --locked             # 服务端 RBAC / 锁 / 流式快照 / 审计 / 中继
cd apps/desktop/src-tauri; cargo test --locked       # 桌面端单测（含 K30 / VPN / 远程云手机 / Kill-Switch）
cd apps/desktop; pnpm run build                      # tsc + vite build
node --test tools/local-api/xiya-client.test.mjs tools/local-api/xiya-agent-sdk.test.mjs
node --test apps/desktop/scripts/test-k30-pure-helpers.mjs
```

### 更多技术细节（展开查看）

<details>
<summary><strong>底层能力明细与安全边界</strong></summary>

- **单机指纹浏览器**：双主题 UI（暗夜 / 日照）、无限本地隔离环境、动态自定义分组、固定 `--fingerprint` 种子、7 标签详情抽屉；Rust 本地代理桥为每环境分配动态无密码本地端口，支持 HTTP / SOCKS5 与统一 `Relay + Exit`（`VLESS + Reality` 经受管 `sing-box 1.14.8`，零本机 VPN/TUN），已修复明文 HTTP GET 经 SOCKS5 / `sing-box` 过早半关闭导致的 `0` 字节响应（`S1-NOTE-002`）；启动前测活采用 Happy Eyeballs 并发竞速（`PROBE_QUORUM_HITS=2`、`750ms` 宽限期）+ `10s` SHA-256 负缓存，并发比对 6 家地理库（`ipwho.is` / `ip-api.com` / `ipinfo.io` / `geojs.io` / `ipquery.io` / `country.is`）按多数投票对齐时区/语言；代理连通性失败即阻断启动，启用硬代理熔断后转发桥返回 `502 X-Xiya-Kill-Switch: engaged`，绝不回退直连。Chrome 扩展库 & 内核清单：导入已解压 MV3 扩展并按平台自动挂载；`kernel/manifest.json` 记录推荐版本与下载 SHA-256。本机加密存储：Windows 走 DPAPI，Linux 走 Secret Service，macOS 走 `--use-mock-keychain`；内置六项环境自检与保留 Cookie / 登录态的无损清洗；Chromium 148 的 TextMetrics 问题已由构建期 `tools/patch-kernel-148-textmetrics.ps1` 出厂预补丁，运行期遇到只读未补丁 `chrome.dll` 自动暂存至可写短路径 `%LOCALAPPDATA%\XiyaBrowser\kr\<hash>\` 补丁并校验（失败 fail-closed 返回 `KERNEL_HOTFIX_FAILED`），同时保留 `canvas-text-fix` 扩展。
- **Local REST API / MCP & 物理级 AI 拟人化**：41 工具 MCP（25 浏览器/团队 + 16 云手机 `edge_*`）；`MCP-ORD-001` 前置校验保证非法路径/越界坐标/非法 `dbId` 稳定返回 `INVALID_INPUT`；AI 频控护栏按环境配置每小时/每日动作上限、每日启动上限、静默时段与自动冷却；遇到掉线、2FA/SMS、CAPTCHA/Turnstile 或限流弹窗时立即触发 `NEEDS_HUMAN_TAKEOVER` 并推送 Webhook。详见 [docs/local-api.md](docs/local-api.md)。
- **自托管 E2EE 团队协作**：见上方「自托管团队协作」；服务端不接收 Vault Key 或明文 Cookie；`Login Data` / `Web Data` 不在团队快照范围内；`GET /api/v1/audit-logs` 仅 `owner/admin` 可查。
- **远程监工台 3.0**：主机内置远程监工服务默认关闭，仅监听本机 / 局域网 / Tailscale；常量时间口令比对 + IP 限流 + `HttpOnly; SameSite=Strict` 会话 Cookie；单文件内嵌 HTML（`remote_ui.html`），零外部 CDN；PC 浏览器缩略图巡检墙、`XYF1` 二进制帧推送、触屏/键鼠/中文输入透传、标签页切换、清晰度调节与 5 渠道手机 Webhook 告警（飞书 / 企业微信 / Telegram / Bark / 自定义）。
- **反向中继（PC + 云手机）**：主机仅监听 `127.0.0.1:18950`，通过团队 Token 主动外连 `/api/v1/relay/host`，公网零端口暴露；直连 `/remote` 与中继 `/relay/<hostId>/remote` 复用同一份前端页面；Team Server v0.8.2 在网关层强制 Bearer 鉴权（仅 `GET`/`HEAD` `/remote` 与 `/remote/` 公开）、路径穿越校验、剥离伪造 `x-xiya-team-*` / `x-xiya-relay-*` 头与 RBAC；云手机远程接管挂载 `/remote/api/edge/*`，所有 IPC / Local API / MCP 出口统一剥离 `adi_pass` / `adiPass` / `s5_text` / `s5Text`。`ws_bin_v2` 有序无损通道（`0x05/0x06`）严格与 `/remote/ws/screencast/` 合并丢帧槽分离，使用 `256` 帧 / `8 MiB` 有界 FIFO（上游等待超时 `5s`），慢消费者触发 WebSocket `1013 ordered_stream_slow` 关闭并通知宿主回收；宿主机严格只绑定 `127.0.0.1` 本地桥，不把 `18182` / `18185` 或 `25001` / `29001` 暴露公网。团队中继成员端不提供 ADB（`403 EDGE_RELAY_UNSUPPORTED`），Shell 仅 owner/admin（operator 返回 `403 REMOTE_ADMIN_REQUIRED`，viewer 返回 `403 REMOTE_ROLE_FORBIDDEN`），operator 截图操控走受控 `/input`；投屏顶栏「中继延迟」仅表示本机桥接 ↔ Team Server 的 WebSocket RTT，上游 K30 WebSocket 已禁用 Nagle（`disable_nagle=true`）以降低小帧/关键帧延迟。
- **K30 云手机代理口径**：CBS `1.1.9.3.1` bridge 实例实际由 `engineType=1` 的 FFI 单实例 mihomo 承载（并非 `shared-mihomo`，每实例独立 `mihomo.json`）；`cbs_proxy_get` 恒报 `engineType=1 / applied_rev=0` 仅作诊断；真实生效字段是请求中的 `nodes`（单跳 `[exit]`，双跳 `[transit, exit]`，K30 自动为 exit 注入 `dialer-proxy`）；已修复 `ws-opts` / `skip-cert-verify` / SOCKS5 `username` 等字段透传，并支持「VPN 订阅节点中转 → 静态 SOCKS5 落地」双跳链路；批量出网拨测默认并发度为 `5`。
- **应用更新与多语言字体兼容**：检查更新对照 GitHub Releases 最新版本；Windows x64 支持下载并校验 SHA-256；多语言字体兼容默认开启，使用系统字体回退，避免字体过滤导致中日韩及南亚/东南亚文字方框。
- **诚实限制声明**：macOS 包临时签名、未通过 Apple 公证、不支持 Intel；Linux Cookie 依赖 Secret Service；PC Chromium 支持 HTTP / SOCKS5 代理桥与统一 `Relay + Exit`（`VLESS + Reality` 经受管 `sing-box 1.14.8`，零本机 VPN/TUN），其余 VPN 订阅协议（`hysteria2` / `shadowsocks` / `vmess`）仍仅用于云手机内置 mihomo；`v0.5.4` 写入 `zstd` 快照并兼容读取旧版 `gzip` 快照，团队成员间共享快照需统一升级至 `v0.5.4+`；不要将 K30 的 `18182` / `18185` 暴露公网。

</details>

更多说明见 [CHANGELOG.md](CHANGELOG.md)、[产品定位与商业价值说明](docs/product-overview.md)、[docs/code-quality-audit.md](docs/code-quality-audit.md)、[docs/local-api.md](docs/local-api.md)、[docs/vmos-edge-mcp-and-skills.md](docs/vmos-edge-mcp-and-skills.md) 与 [docs/unix-desktop.md](docs/unix-desktop.md)。

## 开源协议

本项目基于 **AGPL-3.0** 协议开源，详见 [LICENSE](LICENSE) 与 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。
