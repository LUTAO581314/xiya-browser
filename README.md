# Xiya Browser（希雅浏览器）

<p>
  <img src="https://img.shields.io/badge/version-v0.1.10-4f8cff?style=flat-square" alt="Version v0.1.10" />
  <img src="https://img.shields.io/badge/license-AGPL--3.0-22c55e?style=flat-square" alt="License AGPL-3.0" />
  <img src="https://img.shields.io/badge/platform-Windows%20x64-0078d4?style=flat-square" alt="Platform Windows x64" />
  <img src="https://img.shields.io/badge/stack-Tauri%202%20%2B%20Rust%20%2B%20React-f59e0b?style=flat-square" alt="Tech Stack" />
  <img src="https://img.shields.io/badge/kernel-FingerprintChromium%20148-38bdf8?style=flat-square" alt="Kernel FingerprintChromium 148" />
</p>

开源、免费、可商用的多账号指纹浏览器桌面客户端（基于 **Tauri 2 + Rust + React**，底层内核默认锁定经过 M0 全项实测通过的 **FingerprintChromium `148.0.7778.215`**）。支持单机全功能指纹环境、Local REST API / MCP 自动化、自托管 E2EE 团队协作，以及移动端反向中继远程监工。

## 核心能力总览

| 阶段 | 模块 | 核心能力摘要 |
|---|---|---|
| **M1** | 单机指纹桌面端 | 双主题 UI（暗夜 / 日照）、自定义分组、独立用户目录与 `--fingerprint` 种子、Rust 本地代理桥（HTTP/SOCKS5 免密端口映射 + 出口 IP 校验）、MV3 扩展挂载、DPAPI 本地加密 |
| **M2** | 本地 API / MCP / Cookie Bot | `127.0.0.1` Local REST API + Bearer 鉴权、7 项 MCP 工具集、CDP `wsEndpoint` 接管、Cookie 注入/导出、有头预热与需人工接管告警 |
| **M3** | 自托管 E2EE 团队协作 | 纯 Rust 单二进制 `team-server`（SQLite + Argon2id + 4 角色 RBAC）、环境独占锁与心跳续租、AES-256-GCM 零知识端到端加密同步、全链路审计日志 |
| **M4** | 远程监工台与告警推送 | 本机/局域网/Tailscale `/remote` 移动端零客户端投屏（CDP Screencast + 键鼠/触屏透传）、IP 失败限流、5 渠道 Webhook 告警推送 |
| **M5** | Team Server 反向中继 | 桌面端主动外连 `/api/v1/relay/host`，公网零端口暴露；手机/笔记本免装 VPN 直接通过 `/relay/<hostId>/remote` 远程控屏接管 |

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

前往 [GitHub Releases 最新版本](https://github.com/LUTAO581314/xiya-browser/releases/latest) 下载开箱即用安装包：

- **`Xiya-Browser-0.1.10-windows-x64.msi`**：Windows x64 一体化桌面安装包，已内置 `FingerprintChromium 148.0.7778.215` 内核与许可证声明，安装后可从开始菜单直接启动。
- **`Xiya-Team-Server-0.3.2-windows-x64.exe`**：Windows x64 独立服务端，支持团队资源同步、设备审批和反向中继（Linux/VPS 推荐配合 Docker Compose 部署）。
- **`SHA256SUMS.txt`**：发行包 SHA-256 校验文件，安装前可用 `Get-FileHash -Algorithm SHA256` 核对完整性。

## 核心特性

### M1 单机 MVP

- **双主题桌面界面与图文指南**：暗夜模式 A（Obsidian Precision）↔ 日照模式 D（Frosted Aura Daylight）一键切换，4 种品牌主色，紧凑表格 / 可视化卡片双密度；顶栏内置「帮助说明」图文指南弹窗（含真实界面截图、团队初衷与反馈通道）。
- **环境配置与自定义分组**：无限本地隔离环境、动态自定义环境分组、固定 `--fingerprint` 种子、7 标签详情抽屉（概览 / 指纹 / 网络 / 启动 / 数据 / 安全 / 活动）。
- **Rust 本地代理桥**：为每个运行环境分配动态无密码本地端口，透明转发至带账密的上游 HTTP / SOCKS5 代理，并在启动前支持出口 IP / 国家校验。
- **Chrome 扩展库**：通过 Windows 文件夹选择器或目录路径导入已解压的 MV3 扩展，并按平台范围自动挂载。
- **内核清单管理**：`kernel/manifest.json` 记录推荐版本与下载包的 SHA256。Windows 安装包随附默认的 `148.0.7778.215` 内核。
- **DPAPI 本地加密**：环境档案、代理账密与 Cookie 经 Windows DPAPI 加密后持久化（`state.json`）。
- **环境清洗与自检**（「环境配置」/「团队管理」入口）：支持内核防泄露门禁、DPAPI 加密、重复指纹种子防关联、失效引用、残留锁与缓存空间六项自检，以及保留 Cookie / 登录态的无损一键清洗。

### M2 自动化与本地 API

[本地 REST / MCP API 文档与独立客户端用法](docs/local-api.md)

- **本机 CDP 客户端**：`agent`（自动化）模式启动时自动等待 CDP 就绪、记录 `wsEndpoint`，并把环境已存 Cookie 自动注入到运行中的浏览器；`manual` 模式绝不开调试端口。
- **Cookie 解析 / 注入 / 导出**：支持 EditThisCookie / Cookie-Editor / Playwright JSON 数组与 `k=v; k2=v2` Header 字符串，按 Cookie 分层（Storage / 页面 Network）自动回退。
- **Local REST API / MCP**：仅绑定 `127.0.0.1`，Host / Origin 防护 + 常量时间 Bearer Token + 请求体限流；提供环境/会话/启动/Cookie/代理测活接口与 MCP 工具集，供 Playwright / Patchright 通过 `chromium.connectOverCDP(wsEndpoint)` 接管。
- **Cookie Bot**：站点预热（有头浏览 + 平滑滚动）与登录态巡检（命中验证码/登录关键词即标记 `needs_human` 保留窗口供人工接管），绝不使用 `--headless`。

### M3 团队协作（自托管）

- **Team Server**（`apps/team-server`，纯 Rust 单二进制 + 内嵌 SQLite，AGPL-3.0）：4 角色 RBAC（server 端强制）、Argon2id 密码、Session Token 仅存 SHA-256、环境独占锁（TTL 90s + 心跳续租 + 管理员强制解锁）、乐观锁（`expectedRevision`）、全链路审计日志。
- **端到端加密**：Team Server 绝不接收团队 Vault Key，也不存明文 Cookie / 账号密码 / 会话数据；桌面端用 AES-256-GCM（AAD 绑 `profileId` + `revision`）加密白名单会话文件（Cookies / Local Storage / Session Storage / IndexedDB / Preferences），严格排除各类 Cache 并防御 Tar 路径穿越。
- **协作行为**：启动前申请独占锁（他人持有时提示持有者与设备）→ 必要时下载解密云端快照覆盖本地 → 心跳续租；关闭后加密上传新快照并释放锁；`viewer` 只读、`operator` 禁止导出 Cookie 与修改代理。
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

## M3：一键自托管 Team Server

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

### 桌面端接入步骤

1. 打开「团队管理 → 连接与同步」，填写服务器地址（如 `http://127.0.0.1:18900`），点击「检测」。
2. 若服务端尚未初始化，按提示创建首个 `owner`；否则用已有账号登录。
3. 生成或导入 **Team Vault Key**（团队内共享同一把；服务端不保存，丢失后无法解密云端快照）。
4. 团队成员登录后可在「成员与权限」「环境独占锁」「审计日志」子页管理授权与排查冲突。
5. 启动使用会话快照的团队环境时，桌面端会自动申请独占锁，按需拉取并解密云端快照。关闭环境后回传加密快照并释放锁。

桌面端 0.1.3 与 Team Server 0.3.1 起可通过「团队管理 → 团队资源」同步环境配置、代理节点和扩展。Owner 或 Admin 选择本机资源及授权分组后发布，成员导入既有 Vault Key 后点击「立即同步团队环境」。目录和三个本机列表显示由服务端记录的团队创建者。绑定到环境的代理和手动扩展应先发布到同一分组。

新发布的环境配置让各设备保留独立浏览会话，账号凭据、Cookie 和自定义启动参数留在本机。代理节点的连接凭据随节点加密分发。团队扩展下载后需在本机手动启用。旧版团队会话快照和独占锁仍按原有方式同步。

桌面端 0.1.5 搭配 Team Server 0.3.2 时，成员登录后可在「设备授权」申请，私下把设备配对码交给管理员。管理员批准对应账号和设备后，成员点击「立即同步团队环境」即可自动领取团队密钥。设备私钥和配对码由客户端保管，服务器转发加密的交付记录。

换密钥后，管理员在「团队资源 › 按分组批量重发」预览并勾选资源。客户端先发布代理和扩展，再发布依赖它们的环境，并逐项报告结果。已经批准过的设备可在「设备授权」重新批准，成员下次同步时领取新密钥。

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
cd apps/team-server && cargo test        # 服务端 RBAC / 锁 / 快照 / 审计 / M5 中继（隧道、Set-Cookie Path 改写、真实 WebSocket 双端桥接）
cd apps/desktop/src-tauri && cargo test  # 桌面端单测（含 M4 远程鉴权/限流/坐标 clamp/帧 Ack/Webhook 五渠道，M5 中继 hostId/URL/退避/告警链接）
cd apps/desktop && pnpm run build        # tsc + vite build
```

## 开源协议

本项目基于 **AGPL-3.0** 协议开源，详见 [LICENSE](LICENSE) 与 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。
