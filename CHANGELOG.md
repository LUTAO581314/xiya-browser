# 更新记录

## 0.5.4（2026-12-24）

- **Team Server v0.8.2：P0 安全加固、`ws_bin_v2` 背压保护与审计权限收紧**
  - `TS-SEC-001`：`/relay/:host_id/remote/*` 与 `/relay/:host_id/remote/ws/*` 强制 Bearer 会话鉴权（仅保留 `GET`/`HEAD` `/remote` / `/remote/` 静态登录页公开）；无条件剥离外部伪造 `x-xiya-team-*` / `x-xiya-relay-*` 请求头并由服务端注入可信身份上下文；网关层强制执行 RBAC（`viewer` 禁止写方法与 `touch`/`input`，非管理员禁止 `/shell` 与 `/adb`，跨组/未共享宿主返回 `403`），阻断全部非法透传。
  - `TS-PERF-001`：`ws_bin_v2` 有序无损流严格与可丢帧媒体流分离（有界有序队列 `256` 帧 / `8 MiB`，绝不被 `LatestFrameSlot` 覆盖），50 帧零延迟突发 `50/50` 严格有序零丢帧；慢消费者队列满时主动发送 WebSocket `1013 ordered_stream_slow` 关闭并通知宿主回收连接。
  - `K30-SEC-001`：`GET /api/v1/audit-logs` 收紧为仅 `owner/admin` 可访问（`viewer`/`operator` 返回 `403`），服务端底层查询同步收紧非管理员可见范围。
- **Desktop v0.5.4：防检测内核补丁、信息脱敏、GUI 修复、网络/MCP 健壮性与性能 Phase 1**
  - `S1-BUG-001`：新增构建期 Chromium 148 `chrome.dll` TextMetrics 补丁脚本 `tools/patch-kernel-148-textmetrics.ps1` 并接入 `windows-release.yml`（发版 MSI 出厂即已补丁）；运行期若目标 `chrome.dll` 未补丁且所在目录只读（如 `Program Files`），不再静默忽略，自动暂存至用户可写短路径目录 `kr/<hash>/` 清除只读位并完成补丁，仍失败则 fail-closed 返回 `KERNEL_HOTFIX_FAILED`。
  - `K30-SEC-001`：`k30_host_overview` 及全部 K30 IPC / Local API / MCP 出口统一执行 `sanitize_overview_json` / `sanitize_instance_json`，彻底剥离 `adi_pass` / `adiPass` / `s5_text` / `s5Text` 等敏感字段。
  - `VIS-01` ~ `VIS-07`：云手机行操作 `...` 菜单改为 `createPortal(..., document.body)` + `fixed` 动态定位与视口翻转（11 项完整可见不被滚动容器裁切）；统一 `.xiya-btn-*` 按钮内边距/高度与间距；代理列表与云手机列表在 1024px / 1280px 下表头水平不竖排、操作列 sticky 固定防裁切、Toast 移至右下角不遮挡页头、代理诊断 `<pre>` 支持滚动、团队 3 步条窄屏适配、示例文案静态私网 IP 与 `.local` 替换为 RFC 5737 / `example.com`。
  - `S1-NOTE-002`：修复 `proxy_bridge` 明文 HTTP GET 转发后过早 `upstream_writer.shutdown()` 导致经 SOCKS5 / `sing-box` 路径回包 0 字节的问题（保留 502 Kill-Switch 防漏红线）。
  - `MCP-ORD-001`：将 `download_team_media`（`saveAsPath` 路径穿越）、`edge_upload_file_batch`、`edge_gps_inject`、`edge_proxy_get` 的参数校验前置到单机模式/宿主机存在性检查之前，稳定返回 `INVALID_INPUT`。
  - Cookie 同步与性能 Phase 1：`export_cookies` 新增持久化 Cookie 库就绪重试并确保返回 JSON 数组；代理测活改 Happy Eyeballs 首包竞速 + 10s 负缓存；团队会话快照改用 `zstd` level 3 压缩（向下兼容读取旧 `gzip` 快照）并增加上传并发合并与 800ms 自动共享防抖；K30 批量出网拨测默认并发度由 2 提升至 5。
- **兼容性说明**：
  - **强烈建议同步升级 Team Server 至 v0.8.2** 以启用中继网关鉴权/RBAC（`TS-SEC-001`）、审计权限收紧（`K30-SEC-001`）与 `ws_bin_v2` 背压保护（`TS-PERF-001`）。
  - 桌面端 **v0.5.4** 使用 `zstd` 写入团队快照并向下兼容读取旧版 `gzip` 快照；同一团队共享快照时建议全员升级至 **v0.5.4**（旧版桌面端无法解压 `zstd` 快照）。
- **测试**：本地门禁全绿（`apps/team-server` `cargo test --locked` 59 通过 / 1 忽略，`apps/desktop/src-tauri` 403 通过 / 11 忽略，前端 `tsc + vite build` 与纯函数测试 46/46，Local API SDK 10 通过 / 1 跳过，质量门禁 9/9 单测通过）；PR #22 `CI`、`windows-release.yml`、`unix.yml`（Ubuntu 24.04 + macOS ARM64）及 `publish-release.yml`（静态 musl + 5 资产上传）均通过；真实局域网 K30 写操作与 8 机并发-5 墙钟实测、忽略式真机 E2E 与 `relay_http_roundtrip_e2e` 未运行。

## 0.5.3（2026-12-24）

- **Team Server v0.8.1：operator 可上传并共享自己创建的环境/代理，同时收紧防越权红线**
  - `profiles` 新增 `created_by`（旧库启动时幂等补列并用原 `updated_by` 回填，存量环境不丢数据）；`ProfileMeta` 返回 `createdBy`，兼容旧客户端忽略新字段。
  - `PUT /api/v1/sync/profiles/:id`：`viewer` 一律 `403`；`owner/admin` 保持全量权限；`operator` 仅可在 `allowedGroups` 授权分组创建自己创建的环境，更新自己创建的环境（`created_by == user.id`），尝试覆盖他人/管理员环境返回 `403 profile_not_owned`。
  - `PUT /api/v1/sync/resources/:kind/:id`：`extension` 仍仅 `owner/admin` 可上传；`profile` / `proxy` 允许 `operator` 在授权分组上传且仅更新 `created_by == user.id` 的资源，新建资源写入 `created_by = user.id`，越权返回 `403 resource_not_owned`；`DELETE` 与取消共享仍仅 `owner/admin`。
  - 保持 `operator` 先登记自己创建的环境后可正常申请独占锁并上传首次快照；审计日志记录 operator 的创建/上传/快照行为。
- **Desktop v0.5.3：运行权限成员（operator）自有环境/代理共享**
  - 拆分管理员管理权限与上传权限：`operator` 可共享自己创建的未共享环境，并随环境加密共享其本地新建且尚未共享的代理到授权分组；未共享扩展自动跳过并提示「扩展需由 Owner/Admin 统一共享到团队」，不阻断环境上传。
  - `operator` 缺少团队 `vault_key` 时拒绝共享并返回结构化错误（`vault_key_missing`），绝不擅自生成新团队主密钥；需联系 Owner/Admin 初始化或通过接入码/设备授权获取。
  - 对他人/管理员已创建的团队环境：`operator` 的共享/推送跳过元数据 `upsert`，仅持锁上传最新会话快照；显式覆盖尝试由桌面端与服务端双重拒绝。
  - 代理/Profile 模板资源发布增加统一所有权、分组与类型守卫；扩展发布仍仅 Owner/Admin；批量重发、取消共享、团队密钥生成仍仅 Owner/Admin。
  - UI 更新环境列表/详情/代理页权限与分组选择器：operator 仅能看到并选择授权分组、仅对自己的环境或未共享本机环境显示共享/上传更新入口，他人环境保留启动与快照同步但不显示覆盖/删除/取消共享；扩展页仍仅 Owner/Admin 显示共享；团队页与帮助说明同步更新。
- **兼容性**：桌面端 **v0.5.3** 与 Team Server **v0.8.1** 配套支持 operator 上传；Team Server v0.8.0 仍可读但会拒绝 operator 写操作。旧 `profiles` 行回填 `created_by` 依赖历史 `updated_by`（老库无法恢复真正创建者，按最后修改者归属），管理员仍可管理全部历史环境。
- **测试**：Team Server 集成测试覆盖 operator 创建/更新/锁/首次快照、越权覆盖/未授权分组/扩展/删除/viewer 拒绝、旧库迁移回填与历史管理员环境保护；Desktop Rust 覆盖 operator 自建环境+本地代理、跳过未共享扩展、缺 Vault Key 拒绝自造密钥、他人环境快照-only、资源所有权守卫；前端构建与质量门禁通过。

## 0.5.2（2026-12-21）

- **统一 Relay + Exit 网络模型（零本机 VPN 依赖）**：
  - 浏览器代理新增 `Relay + Exit` 模型：主/备 Relay 支持 `VLESS + Reality`（`xtls-rprx-vision`），支持 Relay 直出（`direct`，由 Relay 服务端按 `auth_user` 选择出口）与链式落地（`chain`，经 Relay 连接 SOCKS5/HTTP Exit）。
  - 新增受管 `sing-box` 伴随进程（固定版本 1.14.8，SHA-256 校验，仅回环随机端口 + 随机 SOCKS5 认证，配置文件仅写本机受控目录并在就绪后清理，退出/异常自动回收，无 TUN/系统代理/管理员权限依赖）。
  - `proxy_bridge` 继续保留 502 kill-switch（`X-Xiya-Kill-Switch: engaged`）与 SSRF 防护；Relay/Exit 断开或伴随进程退出时 fail-close，绝不回退本机直连。
  - `test_proxy`/`ip_geo` 支持经 Relay 探测，返回 `viaRelay`、`relayName`、`sourcesCount`、`geoConfidence`（`full`/`partial`/`conflict`）与冲突告警 `conflicts`；单源超时不再静默变绿。
  - VPN 订阅拉取支持经已配置 Relay 的代理（Tauri 命令新增可选 `proxyId`）。
- **K30 云手机防漏与绑定闭环**：
  - `edge_proxy_set` 支持 VPN 订阅节点库 `relayNodeId` / `exitNodeId`（VLESS + Reality 直接绑定或 Relay+Exit 双跳）与可选 `skipProbe`；默认绑定成功后自动执行真实出网拨测并持久化 `latestProbe`（`egressOk`、`exitIp`、`exitCountry`、`latencyMs`、`checkedAt`、`errorCode`）。
  - `edge_proxy_get`、实例列表与 UI 水合最新拨测结果；仅 `egressOk=true` 显示绿灯，控制面 `healthy=true` 不再造成假阳性；绑定/停止自动失效旧探针。
  - 新增一机一 IP 冲突检测（跨 K30 实例与浏览器环境、相同出口 IP/代理/绑定配置）与出口国家 vs 云机国家/时区/语言一致性告警（提示人工确认后对齐，不静默修改）。
  - 保留 `engineType=1` 先清理旧绑定再下发的安全顺序与 `engineType=2` 原子覆盖。
  - 订阅节点 TCP 测速文案明确标注“仅端口可达，不代表协议可用或真实出网”。
- **UI / MCP / 日志**：
  - 侧边栏 `API` 徽章与 API/帮助页改为读取后端实时在线 MCP 工具数（不再写死 `25 MCP`/`41`）。
  - 修复左下角状态栏在窄/矮窗口下的截断与换行、设置按钮裁切；K30 表格代理列统一为 `节点名 · exitIp · 延迟 · 状态`，镜像列固定宽度并可 hover/复制完整值。
  - 统一非法代理类型错误文案为“不支持的代理类型”；保持 `edge_create_instance.userProp` 与 `edge_update_user_prop.userProp` 的对象/字符串双形态一致；MCP `export_cookies` 去重并明确推荐 `export_storage_state`。
  - 新增结构化脱敏运行日志 `data/logs/xiya.log`（JSON Lines，2 MiB × 5 轮转，记录启动、更新、代理/Relay 失败、K30 拨测失败与 panic，自动脱敏 Token/UUID/Reality 密钥/密码/Cookie）。
- **兼容性**：桌面端 **v0.5.2**；Team Server 保持 **v0.8.0**，无需升级服务端；旧版 `ProxyConfig` / K30 绑定自动兼容（新增字段均为可选并带默认值）。

## 0.5.1（2026-12-20）

- **云手机界面防闪修复（v0.5.0 实测反馈）**：
  - 修复 App 每 3 秒无条件刷新 `runningSessions` 引起的全树重渲染：新增 UI 字段签名（`profileId / pid / mode / needsHuman / cdpPort`），签名无变化直接跳过 `setAppState`；`ProxiesView` / `EdgeDevicesView` 的 `onNotify`、`onOpenRelay` 改为稳定 `useCallback`。
  - `useEdgeInstances` 使用 `notifyRef` 将 `loadHosts` 与 Toast/父级重渲染解耦，初始化 effect 仅执行一次；保存宿主机/切换共享开关走 `{ silent: true }` 静默刷新，不再重置初始加载态；宿主机列表与团队中继信息语义未变时保持引用，稳定 `activeHost`。
  - 修复宫格缩略图截屏全部失败时的 `useEffect` 死循环：空结果/无变化不替换 `thumbnails` 引用，按宿主机记录自动尝试一次，切换宿主机或用户手动刷新时重置。
  - 首次加载且尚未取得宿主机时显示简洁加载占位卡片，不再先渲染空表格再跳回引导页；无宿主机引导新增「刷新团队共享」按钮、团队成员无需填写局域网 IP 的提示及 Team Server 升级告警。
  - `EdgeScreenPlayer` 的中继延迟 1 秒轮询仅在取整后的数值变化时更新状态；视频舞台节点不因顶栏/stats/RTT 状态更新发生重挂或重建。
  - 补充 `runningSessionsSignature`、缩略图空结果合并/自动尝试守卫、`loadHosts` 依赖与稳定回调等回归测试（`test-k30-pure-helpers.mjs` 共 41 项通过）。
- **兼容性与服务端**：桌面端 **v0.5.1** 仅修复桌面 UI/状态问题；**Team Server 保持 v0.8.0**，无需升级服务端或调整洛杉矶主机配置。

## 0.5.0（2026-12-20）

> **服务端升级要求：本版「团队共享云手机中继 + H.264 实时投屏」需要将 Team Server 同步升级到 v0.8.0。** 老版 Team Server v0.7.1 仍可继续使用既有 PC 反向中继与团队协作功能，但成员端会收到 `requires Team Server v0.8.0` 的结构化升级提示。1 路 H.264 投屏建议带宽 **≥2 Mbps**，小带宽可一键切换截图操控模式。

- **Team Server v0.8.0 `ws_bin_v2` 有序无损二进制通道**：
  - `hello` / `hello_ack` 同时协商 `ws_bin_v1` 与 `ws_bin_v2`（老客户端/老服务端自动按 v1 或 JSON 兼容，不崩）；`ws_open` 新增可选 `"ordered": true`，仅云手机 video/touch 等需保序通道启用。
  - 新增二进制帧类型 `0x05`（viewer→host ordered bin）与 `0x06`（host→viewer ordered bin）；有序流使用严格保序、绝不覆盖中间帧的有界 FIFO（512 帧 / 16 MiB，约覆盖 30fps 17 秒跨洋抖动），慢消费者持续打满 5s 以 `1013 ordered_stream_slow` 明确关闭该流并写 `[relay]` 日志，不拖垮主机隧道、不 OOM；既有 PC 截屏继续走 `XYF1` 合并丢帧模式，零回归。
  - 新增成员鉴权发现与转发接口：`GET /api/v1/relay/edge/hosts`、`ANY /api/v1/relay/edge/{relay_host_id}/{*rest}`、`GET /api/v1/relay/edge/{relay_host_id}/ws/*rest`。全部使用 `AuthedUser` Bearer 头鉴权（Token 严禁进 URL），Team Server 校验共享宿主机与目标 `hostId`，剥离任意外部 `x-xiya-team-*` 伪造头并注入可信 `teamUserId/teamUsername/teamRole`；关键写操作复用团队审计记录操作成员，响应不包含局域网 IP、代理凭据或 `adi_pass`。
- **宿主机侧：K30 实时投屏/触控中继与成员独占锁**：
  - `K30HostConfig` 新增 `shareViaRelay`（默认 `false`，仅显式开启才在 `hello.sharedEdgeHosts` 上报 `{id,name,instanceCount}` 脱敏摘要，不上报 IP/URL/代理密码）；宿主机「云手机」页新增共享开关、连接状态徽章与未连中继时跳转 `API → 远程监工/反向中继` 的一键引导。
  - 新增独立模块 `remote_console/k30_stream_relay.rs`：`/remote/ws/edge/{db_id}/video` 与 `/touch`（仅 `127.0.0.1` loopback 由中继隧道/既有远程鉴权访问）；实时调用 K30 `get_db` 解析 `tcp_port` / `tcp_control_port`，通过 `tokio-tungstenite` 连接 K30 WebSocket 并双向无损转发二进制/文本帧。
  - 独占锁：`touch` 按真实 `teamUserId` 持有 90s TTL 锁（30s 自动续租、断开自动释放），同机仅 1 名成员可写；其余成员只读旁观并看到占用者 `@username`；`owner/admin` 可强制接管解锁并关闭旧流；`viewer` 可看 `video` 但 `touch` 返回 `403 REMOTE_ROLE_FORBIDDEN`（宿主机在主动建立 K30 touch 前先做冲突预检，连接成功后正式持锁）。
  - 新增宿主远程 HTTP 缺口：`POST /remote/api/edge/instances/{db_id}/proxy/probe`（真实出网拨测与国家/城市）、`POST /remote/api/edge/instances/{db_id}/proxy/from-xiya`（宿主共享代理，绝不回传密码/账号）、`GET /remote/api/edge/host/hardware`、`GET /remote/api/edge/host/status`（含存储/Swap）；统一 `db_id` 校验、共享开关检查、角色写权限与独占锁校验，并补齐受控 `/shell`（仅团队 owner/admin）与受控 `/input` 供低带宽截图操控使用。
- **成员桌面端：云手机页无线接入团队中继宿主机 + 原生 H.264 工作台**：
  - 新增 `k30/relay_client.rs` 与 `k30_list_relay_hosts` IPC：成员登录 Team Server 后动态拉取共享云手机宿主机，逻辑 ID 为 `relay::<relayHostId>::<edgeHostId>`，`mode: "team_relay"`；宿主机下拉框分组展示「本机直连宿主机 / 团队中继共享（经 Team Server）」并带 `中继 · @owner` 标识；Team Server < v0.8.0 返回结构化升级提示。
  - `k30/stream_bridge.rs` 扩展中继上游模式：本地仍绑定 `127.0.0.1:<ephemeral_port>` 复用前端 `@vmosedge/web-sdk` 与 CSP；上游使用 `tokio-tungstenite` 携带 `Authorization: Bearer` 连接 Team Server 的 `/api/v1/relay/edge/{relay_host_id}/ws/edge/{db_id}/(video|touch)?hostId=...`，无损双向转发 WS 消息；支持 `touch_only`、`video_only` 与只读旁观。
  - `viewer` / 被他人持锁的成员默认只读：视频正常播放，触控端口为本地丢弃 sink（绝不向宿主/K30 建立写通道）；`EdgeScreenPlayer` 展示「中继投屏」「你正在操控」「只读观看 · 正被 @xxx 使用」徽章，保留并突出「一键切换低带宽截图模式」，中继慢消费者断开时自动提示降级。
  - 保持既有 41 工具 MCP / Local API 行为不变；未授权成员无法访问本机未鉴权接口；代理密码/Token/UUID 不进 URL、日志、错误信息或成员端。
- **测试与真机验收**：
  - Team Server：新增 `ws_bin_v2` 50/50 零丢帧严格保序、与 v1 丢帧通道互不干扰、慢消费者 5s 关闭、未登录 401、外部伪造 `x-xiya-team-*` 剥离、viewer 写/`touch` 403、跨宿主隔离与成员审计测试。
  - Desktop Rust：新增独占锁 A/B 抢占与管理员接管、mock K30 WS 连接、成员端中继 `ws://127.0.0.1` 二进制帧转发、`v0.7.1` Team Server 结构化升级提示测试；新增忽略式真机 E2E `live_team_relay_edge_video_touch_and_lock_release`。
  - 本地全量单测/质量门禁/前端构建与 PR CI 全绿后合并；真机实测经真实 Team Server + 真实宿主机桌面端 + 真实 K30 `phone-01` 收到 H.264 首帧/连续多帧、member 触控锁、viewer 只读观看与 touch 403，断开后锁释放且宿主上游连接归零。
- **真人体感 QA 修复（QA-001 ~ QA-007）**：
  - **QA-001 超长路径启动失败**：Windows 内核可执行文件路径超过安全长度（UTF-16 120 字符）时，自动将内核目录暂存缓存到 `%LOCALAPPDATA%\XiyaBrowser\kr` 短路径运行（带源目录指纹校验与复用）；启动新增预留锁与启动握手窗口，捕获内核进程提前退出并给出退出码（含十六进制）、内核路径长度与可操作诊断，不再静默闪退或误报「环境已启动」。
  - **QA-002 弹窗 Esc 统一关闭**：新增 `useEscapeToClose` hook，统一处理弹窗栈、输入法组合输入（IME）进行中与提交/写操作进行中的保护，并接入 K30 创建/批量/确认/宿主机、代理表单/导入、VPN 订阅等弹窗。
  - **QA-003 VPN 手动导入与刷新提示**：手动粘贴明文节点 URI 导入时同步生成结构化 `rawConfig`；旧版节点缺失结构化参数的提示仅对带远程 URL 的订阅提供「刷新订阅补齐」，手动粘贴生成的订阅标注为「本地手动粘贴导入（无远程订阅链接）」且不再提供无效刷新。
  - **QA-004 宿主机离线提示**：宿主机离线或连接失败时不再误显示「尚未导入镜像」，改为显示离线横幅与错误原因；创建云机弹窗在宿主机离线（含连接错误）时禁用镜像/ADI 选择并给出离线提示。
  - **QA-005 代理拨测错误摘要**：拨测失败按类别汇总（认证 / 连接被拒绝 / 超时 / TLS 握手 / DNS / 响应异常 / 网络错误），不再把底层 URL、代理商或 `reqwest` 原文暴露到界面；代理行/通知中的长错误文本截断并保留完整 tooltip。
  - **QA-006 本机 Team Server 回环地址展示**：本机一键开服仅绑定回环地址（`127.0.0.1` / `::1` / `localhost`）时不再列出局域网/Tailscale 地址，改为显示仅回环可访问提示。
  - **QA-007 原始 JSON/IPC 错误解包**：新增 `formatReadableError`，在 App、代理、VPN、团队、更新、环境档案抽屉、环境清洗、扩展等视图统一把后端 JSON 字符串或结构化 IPC 错误解包为可读消息，不再直接展示 `{"code":...}` 原始报文。
- **团队共享云手机中继补充与权限加固**：
  - 团队中继成员访问 `/instances/{db_id}/adb` 固定返回 `403 EDGE_RELAY_UNSUPPORTED`，不再向成员下发宿主局域网 ADB 地址；本地远程监工直连的旧 LAN 路径仍保留且要求写权限。
  - `/instances/{db_id}/shell` 收紧为仅团队 owner/admin 可执行，operator 返回 `403 REMOTE_ADMIN_REQUIRED`，viewer 返回 `403 REMOTE_ROLE_FORBIDDEN`；无团队身份时沿用本机团队角色校验且状态读取失败 fail-closed 拒绝。低带宽截图操控兜底改走受控 `POST /instances/{db_id}/input`（成员端 Tauri 命令 `k30_relay_input`），不再使用任意 Shell。
  - K30 投屏工作台顶栏对实时中继会话新增「中继延迟 xx ms」：仅表示成员本机桥接 ↔ Team Server WebSocket 往返时延（ping/pong RTT），不代表 K30 端到端或解码延迟，无新鲜采样时回退「— ms」。
  - K30 上游 WebSocket 连接禁用 Nagle（`disable_nagle=true`），降低小触控帧与关键帧转发延迟；`ws_bin_v2` 有序队列上限统一为 512 帧 / 16 MiB。

## 0.4.3（2026-12-20）

- **K30 云手机代理出网根治（基于 CBS 1.1.9.3.1 真机抓包与 mihomo.json 对照）**：
  - 真机结论：K30 bridge 实例实际由 `engineType=1` 的 FFI 单实例 `mihomo` 承载（每实例独立 `mihomo.json`），并非 `shared-mihomo`；`cbs_proxy_set` 的旧版 26 字段白名单会丢弃 `ws-opts` / `headers` / `skip-cert-verify` / `username` 等字段，且 `cbs_proxy_get` 恒上报 `engineType=1 / applied_rev=0`。
  - 真正生效的载荷是请求体中的 `nodes` 数组：单跳 `nodes=[exit]`，双跳 `nodes=[transit, exit]`（顺序不可反），K30 会把每个 node 原样写入 `proxies[]`，并自动为 exit 注入 `dialer-proxy: transit`。顶层字段继续保留现代 + 旧版兼容形态用于回读与兼容。
  - Rust 请求体构造修复：`extra` / `nodes[]` / 顶层统一递归清洗 null、空串、`"null"`、`"undefined"`、`"none"`、`"~"`，保留 `false` / `0`；自动修复旧缓存中损坏的字符串形态 `ws-opts` / `headers`（如 `"{ path: /3021/index"`、`"{ Host: ... } }"`）；VLESS WS 的 `ws-opts`、`skip-cert-verify`、`reality-opts`、`grpc-opts`、`alpn`、`client-fingerprint` 完整透传到 `nodes[0]`；Hysteria2 保留自签跳过校验参数。
  - SOCKS5 / HTTP 认证修复：同时写入 `username` 与旧字段 `account`（extra / 顶层 / nodes 保持一致），无用户名时显式写入 `account: ""` 并清除旧认证残留；实测带鉴权 SOCKS5 单跳真机出网成功，`cbs_proxy_get.account` 与代理自身用户名一致。
  - 新增 VPN 节点中转链路：`k30_proxy_set_from_xiya` 支持可选 `transitRequest`（出口凭据仍只在 Rust 加密状态中读取，不回传前端）；`k30_proxy_set` 支持 `transitProxyId`；绑定界面中转下拉按「VPN 订阅高速节点（过滤 anytls/trojan 与缺字段节点）」与「Xiya 代理库」分组，并展示 `云手机 → 中转节点 → 出口落地 → 互联网` 链路。实测 VLESS Reality 中转 → TH 静态 SOCKS5 出口成功出网，最终出口 IP 为 TH 落地 IP。
- **K30 代理状态、探测与不可用协议显性告警**：
  - 出网探测 curl 超时调整为 `--connect-timeout 8 --max-time 12`（ipify 失败回退 icanhazip），单次 shell 请求超时提升至 30s；结果新增 `curlExitCode` / `activeProtocol` / `protocolWarning` / `diagnostic`，`egressOk` 仍是唯一成功依据。
  - 云手机列表状态检测：已绑定 `anytls` / `trojan` 或已下发配置缺失必要字段（server/port/uuid/ws-path/sni 等）时直接标红「当前绑定协议 K30 不支持，必断网，请更换节点」/「已下发配置缺失必要字段，必断网，请更换节点」，不再显示中性黄色「已下发(未拨测)」。
  - 前端旧缓存 `rawConfig` 修复：下发前自动恢复 `ws-opts.path` 与 `headers.Host` 并剔除 `flow: "null"`；URI 解析补充 SOCKS5/HTTP(S) 结构化解析（含账密）与 gRPC serviceName；Clash YAML 补充 inline flow 嵌套对象测试。
  - 协议矩阵调整为内建提示：anytls / trojan 均标记 K30 CBS 1.1.9.3.1 不支持；此前 cached 机场 VLESS 节点在当前网络已失效或握手后关闭属于上游节点问题，非解析字段问题。
- **实时投屏错误分阶段与降级**：
  - `EdgeScreenPlayer` 区分 `open_stream_session` 建链失败、WebSocket 断连、WebCodecs 解码失败三类阶段错误并展示失败阶段；保留并强化「一键切换截图兜底模式」按钮。
  - 新增真机忽略式集成测试 `live_k30_stream_bridge_serves_first_video_frame`，验证 Rust 本地 loopback 桥接连接 `phone-01` 25001/29001 端口并收到首帧二进制视频帧（118 bytes，触控握手 101）。
- **MCP 目录与文档口径修复**：界面副标题、API 页工具总数统一为 41（25 浏览器/团队 + 16 `edge_*`），API 页补齐 16 个云手机 MCP 工具分组；README/CHANGELOG/质量审计同步至 v0.4.3。
- **自动化**：新增 SOCKS5/HTTP 账密与脱敏、缓存畸形 ws-opts 修复、VLESS WS / Hysteria2 字段透传、双跳 nodes 顺序、中转请求校验、探测协议诊断、状态标红、探测字段归一化等单元测试；新增真机忽略式 E2E（单跳带账密 SOCKS5、单跳 Hysteria2 自签、单跳 VLESS WS + TLS 自签、双跳 VLESS Reality → TH SOCKS5、本地桥接首帧）并在本地实机通过。Team Server 协议与版本仍为 **v0.7.1**，本版桌面端无需升级服务端。

## 0.4.2（2026-12-19）

- **K30 云手机代理断网根治（基于 K30 CBS 1.1.9.3.1 真机实测）**：
  - 真机定位：该固件的 `cbs_proxy_set` 对 VLESS / Hysteria2 仅传现代结构化字段时不会真正转发；同时 `cbs_proxy_get` / `proxy_get` 即使 SOCKS5 已真实出网仍返回 `engineType: 1`、`applied_rev: 0`、`healthy: true`。现改为「现代 + 旧版兼容」双形态请求体（顶层 `proxyName` / `type` / `ip` + 展平 `extra` + `nodes[0]`），并在重绑前自动清理 legacy 与 shared-mihomo 旧绑定（该固件热重绑会返回 200 但不生效）。
  - 新增 `proxy_probe_egress` / Tauri Command `k30_proxy_probe_egress` / MCP 工具 `edge_proxy_probe_egress`：容器内以 root 执行 `curl https://api.ipify.org`（失败回退 `icanhazip.com`），解析 K30 shell 同步 stdout（`data.message` 中的 `XIYA_PROBE:<code>:<ip>`）取回真实 `exitIp`、退出码与耗时，不绑定任何本机监听端口；控制面 `healthy` 仅作诊断字段，`egressOk` + 合法 `exitIp` 才是唯一完成标准，并提供三态 `status`（`egress_verified` / `control_plane_only` / `egress_failed`）、`egressIp`、`errorCode`、`controlPlane`。云手机行内改为三态徽章（已通 / 已下发未拨测 / 出网不通）并提供「测出网」按钮与绑定后自动拨测。
  - Clash YAML 解析重写：`null` / `Null` / `NULL` / `~` 正确解析为 null（根治 `flow: "null"`），支持多行缩进块级 YAML 与 `ws-opts` / `headers` / `reality-opts` / `grpc-opts` / `alpn` / `skip-cert-verify` 等嵌套字段；`extra` 递归清洗 null / undefined / 空串 / 字面量 `"null"` / `"undefined"`，拦截异常 SNI；VLESS 保留 `skip-cert-verify` / `alpn` / `ws-opts`；链式 `transit` 按契约序列化为 `type`（反序列化兼容旧 `proxyType`）；Shadowsocks 兼容旧版节点类型。
  - 所有云手机绑定入口默认附带宿主所在网段的 `bypassIpList`（如 `192.168.1.0/24`）；宿主机 KPI 增加 Swap ≥ 85% 醒目告警（实测 K30 Swap 100%）；真机协议矩阵实测 `socks5` / `vless` / `hysteria2` / `shadowsocks` 可用，`anytls` 返回 `healthy: true` 但容器流量超时，已在 UI/筛选与协议校验中停用并明确提示。
  - 代理请求校验统一前移到 `proxy_set` / `proxy_replace` 入口（非法请求不会先清除旧绑定）；旧绑定清理成功后新绑定失败返回结构化错误码 `PROXY_CLEARED_REBIND_FAILED` 并附 fail-open 高危提示；单侧 stop 失败/未绑定响应不再阻断首次绑定。
- **修复浏览器 `page_screenshot` 15s 超时**：首次截图改为 `fromSurface + optimizeForSpeed` 的 4s 短超时；超时或失败后在同一 CDP 连接发送 `Page.bringToFront` 与 `Emulation.setFocusEmulationEnabled(true)` 再重试一次。真实 Chromium 148 实测后台标签页与最小化窗口均可恢复并返回非空 JPEG/PNG。
- **MCP 规范与安全加固**：
  - `page_screenshot` / `edge_screenshot` 的 MCP `tools/call` 返回标准 `image` 内容块（raw base64 + 标准 `mimeType`）与精简 `text` 元信息块；`image/jpg` 归一化为 `image/jpeg`；REST 截图响应保持兼容。
  - `edge_gps_inject` 本地校验经纬度范围与可选数值字段；`edge_upload_file_batch` 校验目标路径，拒绝 `..`、反斜杠、控制字符与白名单外目录；`edge_create_instance` 校验 `count` 1..=12；`edge_proxy_set` 本地预校验协议与必填字段；`edge_update_user_prop` / `edge_create_instance` 统一 `userProp` 接受 JSON 对象或合法 JSON 对象字符串。
  - `export_cookies` 的 MCP 响应移除冗余 `cookiesJson`；`inject_cookies` 空存档错误明确区分「环境存档无 Cookie」与运行态实时 Cookie；团队作品不存在/媒体清理错误统一为 `文案（code）` 格式。
  - **41 工具 MCP**：新增 `edge_proxy_probe_egress`（25 个浏览器/团队工具 + 16 个 `edge_*` 工具），同步更新 Skill 与 README。
  - Team Server SQLite 启用 `auto_vacuum=INCREMENTAL`（旧库安全迁移）、启动与周期清理执行 `wal_checkpoint(TRUNCATE)` / `incremental_vacuum`，避免空库长期占用十余 MB。
- 自动化：新增 K30 解析/双形态请求/同步 shell 探测、YAML 多行、MCP image 块、GPS/路径校验、团队 DB 维护等单元与集成测试。Team Server 协议与版本仍为 **v0.7.1**，本版桌面端无需升级服务端。

## 0.4.1（2026-12-19）

- **轻量接入 VMOS Edge 原生云机 MCP SSE**：
  - `k30_mcp.rs` 在 `edge_list_instances` 与 `edge_adb_info` 返回中自动附带 `mcpSseUrl`（`bridge` 模式 `http://{host}:18182/android_api/v2/{db_id}/mcp/sse`，`macvlan` 模式 `http://{ip}:18185/mcp/sse`），不增加工具数量（保持 40 工具 MCP），让任意 AI Agent 可直接发现并协同调用 VMOS 原生 UI 节点树与控件级操控能力。
  - `edgeUtils.ts` 新增 `buildVmosMcpSseUrl` 与 `buildVmosMcpConfigSnippet`；「云手机」行内 `...` 更多菜单新增 **「复制官方 MCP 配置 (SSE)」**，一键生成兼容 Cursor / Claude Code / Gemini / Antigravity 的 JSON 配置。
- **官方 `vmos-edge-skills`（MIT）协同指南**：新增 [docs/vmos-edge-mcp-and-skills.md](docs/vmos-edge-mcp-and-skills.md)，梳理双 MCP 协同架构及 `vmos-edge-control-api`、`vmos-edge-container-api`、`vmos-edge-flowsmith` 一键安装方法。
- Team Server 仍为 **v0.7.1**，无需升级服务端。

## 0.4.0（2026-12-19）

- **云手机升级为 `@vmosedge/web-sdk` 实时 H.264/WebCodecs 投屏与独立工作台**：
  - 集成 VMOS Edge 官方开源 SDK `@vmosedge/web-sdk@^1.2.7`（ISC 协议、零依赖），移除旧版纯截图抽屉 `EdgePreviewDrawer.tsx`，统一为独立多窗 **「云手机实时投屏工作台」**（`EdgeStreamWorkbench.tsx` + `EdgeScreenPlayer.tsx`），支持单屏 1~4 台并排硬件加速渲染、原生多指触控、滚轮、键盘直接输入、剪贴板双向同步、画面旋转与实时 FPS/解码器状态显示；WebCodecs 不可用或建链失败时自动无缝降级为截图 + Shell 兜底。
  - 新增 Rust 本地 Loopback TCP/WebSocket 桥接模块 `k30/stream_bridge.rs`（`k30_open_stream_session` / `k30_close_stream_session` / `k30_list_stream_sessions`）：每次开流实时从 K30 `get_db` 解析真实端口（自动适配 `bridge` 动态 `tcp_port` / `tcp_control_port` 与 `macvlan` 固定 `9999` / `9997`），通过 `127.0.0.1` 随机端口 + `TCP_NODELAY` 零封装双向透传，Tauri CSP 仅最小化放行 `ws://127.0.0.1:*` 与 `worker-src 'self' blob:`。
- **VMOS 级一键群控（Group Control）**：
  - 复用 `@vmosedge/web-sdk` 原生 `isGroupControl` / `joinGroupControl` / `leaveGroupControl` 协议与 Rust `touch_only` 桥接：1 台主控机开启实时画面 + 触控，其余 N 台从控机仅建立触控通道（零额外视频解码开销），实现毫秒级多机同步点击、滑动、按键与文字输入。
- **代理连通闭环与批量操作体验优化**：
  - `edgeUtils.ts` 解析 K30 `cbs_proxy_get` 实时 `healthy` 字段，云手机行内代理选择器旁直接展示绿/橙健康状态点；绑定后延迟 1.6s 自动复查健康状态。
  - `VpnNodesPanel.tsx` 自动检测缺少嵌套 `rawConfig` 的旧版 VLESS/AnyTLS/Hy2/Trojan 节点并提供「一键刷新订阅补齐」横幅。
  - 优化「批量操作」弹层：未勾选云机时顶部直接提供「一键全选运行中（N 台）」快捷入口。
- **远程监工台 K30 互动操控升级**：
  - `remote_console/k30_remote.rs` 新增 `POST /remote/api/edge/instances/{db_id}/input`（受 `check_auth` + CSRF + `viewer` 只读 `403` + 90s 独占锁保护，严格校验参数与 POSIX 转义），并在 `remote_ui.html` 云手机弹窗中支持团队成员直接点击/滑动/按键/发文字。
- Team Server 仍为 **v0.7.1**，无需升级服务端。

## 0.3.10（2026-12-19）

- **修复「云手机」页面崩溃（`页面加载失败`）**：重写 `EdgeNodePicker.tsx`，修复 `formatLatencyTone` 错传 `latencyMs` 数值导致 `TypeError` 崩溃、代理名错读 `p.name`（应为 `p.label`）以及点击「全局默认」误触发 `onClear()` 的 3 个问题。
- **修复 Clash YAML 节点绑定报 `invalid vless uri: missing uuid`**：
  - 升级 `vpnParser.ts` `parseInlineYamlObject`，完整解析嵌套对象与数组（`ws-opts`、`reality-opts`、`grpc-opts`、`headers`）。
  - 升级 `edgeUtils.ts` `buildK30ProxyRequestFromVpnNode` 与 `BindProxyToEdgeModal.tsx`：存在 `rawConfig` 时改为下发结构化 `{ name, proxyType, server, port, extra }`（包含 `uuid` / `tls` / `network` / `ws-opts` / `reality-opts` 等完整字段，自动映射 `ss` → `shadowsocks`），避免再把无 UUID 的占位 URI 发给 K30。
- **云手机预览抽屉升级为可交互控制窗（`EdgePreviewDrawer.tsx`）**：
  - 接入 K30 真实控制接口：经 `k30ExecShell` 下发 Android `input tap` / `input swipe` / `input text` / `input keyevent`（规避实测 K30 `android_api/v2` 偶发 Go HTTP `malformed MIME header` 故障），并实时读取 `display/info` 获取真实渲染分辨率（例如 `phone-01` 实际为 `720×1184`）精确映射触控坐标。
  - 修复 `EdgePreviewDrawer` 底部重启按钮错传 `'restart'`（真实动作名 `'reboot'`），打开窗口默认开启 2s 自动刷新且每次操作后 350ms 自动刷帧。
- **解锁全部实测 K30 mihomo 协议并修复「创建云机」/「高级代理」隐藏 Bug**：
  - 实测 K30 `1.1.9.3.1` 底层 mihomo 支持 `ss` / `vmess` / `vless` / `trojan` / `hysteria2` / `anytls` / `socks5` / `http` 全协议（`HEALTHY=True`），但拒绝 `proxyType: "shadowsocks"`（须传 `"ss"`）与旧版 `proxyUrl` 中的 `anytls://`；已统一改走结构化对象并在 `edgeUtils.ts` 增加 URI → 结构化转换（`parseStructuredFromUri`）。
  - 修复 `CreateEdgeInstanceModal.tsx` 错误字段名（`imageRepository` / `adiId` / `boolStart` / `boolMacvlan` / `locale` / `resolution` 对象，移除 `as any`）。
  - 修复 `EdgeProxyModal.tsx`（`instance.userName`、`proxyLabel`、`JSON.stringify`、`ss` / `trojan` / `hysteria2` / `anytls` 下拉选项）及 `EdgeBatchOpsModal.tsx` 实例名称读取。
- Team Server 仍为 **v0.7.1**，无需升级服务端。

## 0.3.9（2026-12-19）

- **多订阅 VPN、TCP 并发测速与全局默认节点**：
  - 新增 `K30VpnSubscription` 独立订阅分组管理（刷新、删除整条订阅、按 URI 继承历史延迟、解析 `Subscription-Userinfo` 流量/到期头），自动识别并分离机场信息伪节点、安全解码节点名并精简显示 `PROTOCOL · server:port`。
  - 新增 `k30_test_vpn_nodes`（并发 Tokio TCP 测速，超时 4s，结果加密落盘），支持 `一键测速` / 单节点测速 / 按延迟排序 / 仅看可用 / 仅看 K30 兼容筛选。
  - 明确标注 K30 CBS `shared-mihomo TPROXY` 协议兼容性（仅支持 `ss / vmess / vless / socks5 / http`，`anytls / hysteria2 / trojan` 提前拦截提醒）。
  - 新增全局默认出口节点（`k30_get_global_default_proxy` / `k30_set_global_default_proxy`），支持在「网络代理」页与「云手机」页一键应用到全部或所选云手机。
- **节点 ↔ 云手机双向联动与 VMOS 风格完整控制台**：
  - 「网络代理」行内与 VPN 节点卡片新增「已绑云手机」徽章；顶部 KPI 收紧为 5 个紧凑单行芯片（含 VPN 节点数与已绑云机数）。
  - 「云手机」页修复 `systemInfo.data` 未解包导致 KPI 全 `-`、双层滚动导致标题裁切的问题，新增 CPU / 内存 / MMC 水位进度条与 `tabular-nums`。
  - 对齐 VMOS 控制台工具栏与完整列（`全选 / 反选 / 批量操作 ▾`、`ADB端口` 一键复制、行内 `EdgeNodePicker` 搜索下拉、实时缩略图宫格视图），接入真实 K30 批量操控 API（`exec_shell`、`gps_inject`、`install_apk_from_url_batch`、`upload_file_from_url_batch`、`update_user_prop`、一键新机与克隆）及一机一节点轮询分配。
- **真机联调与安全审计修复（8 项）**：
  - 修复 `EdgeProxyModal.tsx` 3 个 tab 的错误 IPC 参数（移除 `as any` 强转，修复 `k30ProxySetFromXiya` / `proxyUrl` / `extra` 传参及冲突切换）。
  - 修复 `edgeUtils.ts` 读取 K30 真实 `cbs_proxy_get` 返回结构（`data.proxy_config`、`ip`、`enabled: false`），修正 Shell 输出读取 `data.message`，以及 `remote_ui.html` 解包 `systemInfo.data`。
  - 加固 `k30/vpn.rs` SSRF 防护（拦截 `127.0.0.0/8`、`0.0.0.0`、`::`、`[::ffff:127.0.0.1]`、`169.254.0.0/16`、`*.localhost` 并对重定向逐跳校验）。
  - 加固 `k30/models.rs`、`k30/client.rs`、`local_api/k30_mcp.rs`、`local_api/k30_routes.rs` 与 `remote_console/k30_remote.rs` 脱敏（剥离 `adi_pass` / `s5_text`，补齐 `ssr/hy2/hysteria2/anytls` URI 掩码，`proxy_stop` 返回脱敏，`control_forward` 拒绝 `%2e/%2f/%5c/%00` 编码穿越）。
- **MCP 扩充至 40 个工具**：新增 `edge_exec_shell`、`edge_gps_inject`、`edge_install_apk_batch`、`edge_upload_file_batch`、`edge_update_user_prop`（已同步更新 40 工具单测断言）。
- Team Server 仍为 **v0.7.1**，无需升级服务端。

## 0.3.8（2026-12-19）

- **K30 边缘实机团队远程调用（经既有远程监工台 + Team Server 反向中继）**：
  - 新增独立模块 `apps/desktop/src-tauri/src/remote_console/k30_remote.rs`，挂载 `/remote/api/edge/*`（自动支持局域网/Tailscale 直连与 `/relay/<hostId>/remote/api/edge/*` 二进制反向中继，**无需暴露 `18182`/`18185` 到公网**）。
  - 复用 `check_auth` 会话鉴权与写操作 CSRF 校验；启用团队协作且角色为 `viewer` 时拒绝写操作（`403`）；写操作记录非敏感审计日志。
  - 新增内存级 K30 设备独占锁（`lock`/`unlock`，TTL 90s，防止多成员同时操作同一实例撞车）。
  - 远程 `/instances` 自动剔除 `adi_pass` 并脱敏代理凭据；`/proxies` 仅返回不含账密的节点摘要，支持远程通过 `proxyId` + 可选 `transitProxyId` 绑定代理。
  - `remote_ui.html`（零外部依赖单文件 UI）新增「**云手机（边缘实机）**」面板（宿主机 KPI、截图预览、启停/重启、代理绑定与 fail-open 停止确认、ADB 命令）。
- **侧边栏与网络代理体验打通**：
  - 左侧栏入口由「K30 云机」统一简称为「**云手机**」；
  - 「网络代理」每一行新增「**云手机**」快捷绑定按钮（`BindProxyToEdgeModal.tsx`），支持一键批量绑定到多台云手机、可选 `transit` 中转链式代理及 `409` 旧版代理一键切换。
- **VPN / 机场订阅导入**：
  - 新增 `k30/vpn.rs`、`utils/vpnParser.ts` 与 `VpnSubscribeModal.tsx`，支持粘贴购买的 VPN 订阅链接（`http://`/`https://`，拒绝本地回环与 `file://`）或直接粘贴明文节点 URI / Base64 / Clash inline YAML；节点加密保存于本机并可一键绑定至云手机。
- Team Server 仍为 **v0.7.1**，无需升级服务端。

## 0.3.7（2026-12-19）

- **跨平台会话与 Cookie 安全加固**（合入 `v0.3.6` 之后 4 个修复提交 `74dc4f6`、`85bb573`、`c1c27c8`、`cac7766`）：
  - **Linux Cookie 迁移保数据**：修复旧 basic-store `v10` Cookie 迁移到 Secret Service（`v11`）时的原子暂存与回滚逻辑，确保迁移异常时保留原始配置与数据目录。
  - **跨平台会话加固**：统一内存 SQLite online backup 转换路径，遇到未知格式/损坏数据/错密钥时 fail-closed 整包拒绝，避免半残快照覆盖云端。
  - **Linux Secret Service CI 与确定性测试**：补齐 `.github/workflows/unix.yml` 桌面测试所需的 Secret Service 环境，使密钥存储检查稳定可复现。
- **口径对齐**：明确团队快照**只同步 Cookies 与站点存储白名单，不同步 `Login Data`（已保存密码）和 `Web Data`**；修正 `v0.3.6` 旧条目与 `docs/unix-desktop.md` / `README.md` 的描述差异。
- **错误处理收敛**：清理 `team_sync/session_pack.rs`、`cdp/cookies.rs`、`relay.rs`、`remote_console/http_api.rs` 中的 13 处 `.ok()?` 静默丢弃，改为显式匹配与非敏感上下文日志（全仓基线从 28 收紧至 15）。
- **VMOS Edge K30 虚拟手机接入**（桌面端独立 `k30/` 模块 + Local API/MCP 扩展 + 双主题 UI）：
  - 新增 `apps/desktop/src-tauri/src/k30/` 独立模块（多宿主机配置持久化、心跳/系统/镜像/ADI、实例生命周期、截图与 ADB、`shared-mihomo TPROXY` `cbs_proxy_set` 含 `transit` 链式代理与 `409` 旧版冲突一键切换）。
  - 新增 Local REST API（`/api/v1/edge/*`）与 MCP `edge_*` 工具，并同步扩展 `tools/local-api/xiya-agent-sdk.mjs`。
  - 新增独立 React 双主题视图 `apps/desktop/src/components/k30/`（宿主机 KPI、实例管理、创建弹窗、代理绑定与链路视图、实时截图预览抽屉）。
- Team Server 仍为 **v0.7.1**，无需升级服务端。

## 0.3.6（2026-12-17）

- **macOS 团队登录态**：快照打包时把 Cookie 解密为可跨系统便携格式随端到端加密快照传输，解包时按本机 Chromium 加密方案重新加密，Windows、macOS、Linux 之间共享环境不再需要重新登录。Launch 参数统一使用确定性密钥存储，旧本机登录态升级后首次需重新登录一次。
- **macOS 自动更新**：关于页会识别官方 `Xiya-Browser-<版本>-macos-arm64.dmg`，校验 SHA-256 后通过 `hdiutil` 挂载并替换应用。
- **Canvas 文本指标修复**：内置 `canvas-text-fix` 扩展随指纹内核加载，修正 Chromium 148/150 在 Canvas 指纹噪声下 `measureText` 宽度被缩小的问题；Linux/macOS 恢复 Canvas 指纹伪装。
- **Linux / macOS 进程清理**：启动 Chromium 时创建独立进程组，关闭环境时整组终止；常规关闭优先发送 SIGTERM。
- **macOS 最低系统版本**：应用与内核要求 macOS 12.0 及以上（Intel 不支持）。
- **CI**：macOS 构建增加 runner 容量不足重试；Cookie 便携迁移与快照测试补齐。

- **快照同步范围修正（已由后续提交 `74dc4f6` 收口）**：`Login Data` / `Login Data For Account` 与 `Web Data` **不再纳入**团队会话快照白名单，始终保留在各设备本机；原 `v0.3.6` 早期说明已修正以对齐代码与 `docs/unix-desktop.md`。
- **旧环境备份不再整目录搬走**：缺少版本标记的待上传会话只复制白名单文件到 `conflict-backups`，原目录保留；下载失败时本地会话完整保留，拉取成功后扩展本体等非白名单文件原地保留。
- **空会话 fail-closed**：本地会话已清除、云端有快照但未配置 Vault Key 时拒绝启动并保留清除标记，避免空会话覆盖云端。

## 0.3.5（2026-12-15）

- **修复成员打开共享环境后总要重新登录**：Windows 版 Chromium 的 Cookie 加密密钥绑定在当前电脑和 Windows 账户上，换一台电脑就解不开，成员打开环境后 Cookie 被丢弃，还会把“已登出”的会话传回云端。现在快照会（端到端加密地）携带 Cookie 密钥，成员下载后用自己的 Windows 账户重新保护并写回，登录态可以跨电脑保留。
- **升级提醒**：新快照包含密钥条目，旧版本会拒绝解压，团队内所有设备需一起升级到 0.3.5。升级后请在有登录态的电脑上打开环境并关闭一次，重新上传快照，成员再拉取。云端已有的旧快照不含密钥，需要重新上传。
- Linux 与 macOS 同步发布 0.3.5。Team Server 仍为 v0.7.1，无需升级。

## 0.3.4（2026-12-15）

- **修复「没人使用却一直显示被占用」**：关闭环境时团队会话快照上传失败（版本冲突、网络或 HTTP 502），现在会立即释放独占锁并保留本地会话，不再无限续租。
- **会话冲突可以自己处理**：「团队管理 → 环境独占锁」新增“待处理会话冲突”，显示云端最近由谁、何时更新，可选“使用云端版本（本地先备份到 conflict-backups）”或“保留本地并覆盖云端”。
- **团队资源**：
  - 批量重发不再把已在同一分组发布过的扩展误判为“未发布”。
  - 内容没变的资源不再重复发布，避免无意义抬高版本号、让所有设备重新下载。
  - 发布代理或扩展时，同步更新它在其他分组里的副本，避免各分组版本不一致。
  - 扩展压缩包上限由 16 MiB 提高到 30 MiB（如 1Password）。
  - 替换扩展后删除旧解包目录，并清理 `team-extensions` 下无人引用的遗留目录。
  - 同一资源版本连续下载失败 3 次后退避 10 分钟，不再每 30 秒重复下载。
- **上传更稳**：快照上传遇到 502/503/504/524 或连接中断时自动重试 2 次；版本冲突和超限不会重试。
- Team Server 仍为 **v0.7.1**，无需升级服务端；建议团队内各设备一起更新。

## 0.3.3（2026-12-14）

- **关闭浏览器可靠回传会话快照（Cookie / 历史 / 书签）**：
  - 关闭按钮、窗口消失、删除正在运行的环境，以及退出希雅应用，都走同一条结束路径：先打包白名单会话并上传，成功后再释放独占锁，最后才做本地清理。
  - 「关闭时清除 Cookie / 历史 / 缓存」改为上传成功之后才删除。团队快照上传失败时保留本地 Cookie 与独占锁，并跳过下次启动时用旧云端快照覆盖。
  - 心跳在网络失败或租约失效时不再丢掉本地租约；关闭时会用原租约上传，失败则重新申请锁再传。
  - 模式切换仍然不在中途上传、也不释放独占锁；切换后的新窗口如果没能启动，不再误释放原来的锁。
  - 快照解包改为暂存目录 + 备份改名。解包写到一半崩溃时，下次会先恢复备份，避免留下空的 Cookie 库。
  - 30 秒静默同步若发现本机还有未共享的环境修改，不再用云端整份配置盖掉；合并时保留本机运行次数、时长和活动记录。
- **文案与同步范围对齐**：帮助、团队页和 README 改为「关闭回传、下次启动拉取」。每 30 秒同步环境配置、代理与扩展，不同步正在打开的会话快照。环境档案中的账号会随配置加密同步；浏览器保存的密码（`Login Data`）仍不在同步白名单内，是否纳入尚未决定。
- **快照冲突保护**：云端版本已更新时停止上传并保留本地会话，待处理会话不会被静默覆盖；请备份后与管理员人工处理。
- **团队会话保护**：未上传的本地会话在退出登录或权限不足时仍保留，避免清理导致数据丢失。
- **桌面加载体验**：次要页面按需加载，加载失败时显示提示。
- Team Server 仍为 **v0.7.1**。本次修复都在桌面端，不需要更新服务端。

## 0.3.2（2026-12-13）

- **Cookie Bot 与远程监工无缝模式切换及独立标签页隔离**：
  - **修复已打开环境启动失败**：`launch_profile_in_with_search` 与远程监工 `api_launch` 自动传入 `restartIfRunning = true`；当目标环境已在「人工纯净模式（manual）」打开或已处于「自动化 CDP 模式（agent）」运行时，不再报错「已在运行。如需切换模式，请明确允许重启」，而是无缝切换/复用会话且不重复计入日启动配额（`daily_launches`）。
  - **独立标签页隔离与原窗口保留**：Cookie Bot 检测到环境原本已打开时，通过 `cdp::create_isolated_page_ws` 新建独立 `about:blank` 标签页执行预热或巡检，完结后调用 `cdp::close_isolated_page_target` 仅关闭临时任务页（最后单页则退回空白页）并完整保留用户原有标签页与窗口；仅对本次任务新启动的窗口在结束后正常释放进程与代理桥，并同步更新 [CookieBotPanel](apps/desktop/src/components/CookieBotPanel.tsx) 交互提示。
- **细节自检优化**：
  - Cookie Bot「登录状态巡检」遇到代理/网络导致的页面访问失败时，改为标记「失败」并给出原因，不再误显示为「已完成」。
  - 人工 ↔ 自动化模式无缝切换时，补记旧窗口的运行时长，并在环境活动记录中写入切换事件（不释放团队独占锁）。
  - 桌面端检测到窗口关闭或模式切换后自动整体刷新环境数据，运行时长、最近启动与活动记录不再停留在旧值。
  - Local API / MCP 环境摘要补齐可写字段的回读（`acceptLang`、`autoTimezoneByIp`、`autoLangByIp`）及 `osVersion`、`defaultMode`、`webgpuPolicy`、`deviceScaleFactor`，便于 AI 校验对齐；文档移除已废弃的 `--fingerprint-location` 描述。
  - Linux 环境的一致性校验补齐 Apple M4 / macOS / Direct3D 冲突识别。
  - Team Server 定期清理时执行 `PRAGMA wal_checkpoint(TRUNCATE)`，避免 1C1G 主机上 `-wal` 文件长期占用磁盘（需重新部署服务端后生效）。
  - 清理全部 Clippy 告警（库代码与测试代码）。
- **代理出口 IP 多源地理库交叉校验**：
  - 测活改为并发请求 6 家地理库（`ipwho.is`、`ip-api.com`、`ipinfo.io`、`geojs.io`、`ipquery.io`、`country.is`），按多数投票确定国家、时区与语言，解决单一接口（或像 `pingip.co` 优先采信 `ipquery.io`）在非原生跨区广播 IP 上给出不同时区导致的对不上问题。
  - 若各库对国家或出口 IP 存在分歧，保留 `geoConflict` 与各源投票详情 `sources`，在代理列表显示「地理库分歧」橙色徽标，并在测活通知、环境网络页及启动日志中给出明确提示，建议更换原生 IP。

## 0.3.1（2026-12-13）

- **底层静态指纹深度抗检测优化（Kernel 148 + WebGPU + DPI + 字体与 OS 细节对齐）**：
  - **修复 Chromium 148 `measureText` 零/负宽度内核 Bug**：针对上游 `148.0.7778.215` 内核 `CanvasRenderingContext2D::measureText` 将 `[-5e-6, +5e-6]` 误当乘数传入 `TextMetrics::Shuffle` 导致宽度坍塌至 `~0.0001 px` 或负值的致命漏洞，在 `kernel.rs` 新增幂等 PE 原生热补丁（自动重写为 `1.0 + [-5e-6, +5e-6]`），恢复真实文本宽度测量并保留按种子 ±0.0005% 微扰差异。
  - **默认禁用 WebGPU 物理显卡透传防穿帮**：默认注入 `--disable-features=WebGPUService`（保留 `'gpu' in navigator === true` 同时使 `requestAdapter()` 返回 `null`），并新增 `webgpuPolicy`（`"disabled" | "passthrough"`）配置项；当启用 WebGL 元数据/图像伪装时强制禁用透传，彻底杜绝 WebGPU 物理显卡与 WebGL 伪装型号矛盾。
  - **高 DPI 小数缩放规整（`deviceScaleFactor`）**：新增 `deviceScaleFactor`（默认 Windows `1.0` / macOS `2.0`，支持 `1.0 / 1.25 / 1.5 / 2.0 / 0`），通过 `--force-device-scale-factor` 规整宿主机 1.75x 等非标准缩放导致的 `2195×1235` 奇异分辨率指纹，并保持真实 `window.outerWidth > 0` 与任务栏可用高度。
  - **恢复按种子独立字体枚举扰动与 CJK/多语言兜底**：新建与一键迁移均默认关闭 `disableFontSpoof` 与全局 `useSystemFontFallback`，利用内核原生 2% 按种子字体子集隔离不同环境指纹（同时保留系统 LastResort 字体兜底以正常渲染中日韩泰文字）。
  - **Client Hints 版本多样化与启动参数净化**：Windows 默认随机轮换 `10.0.0` / `15.0.0` / `19.0.0` 并自动规范化旧值 `"10"` / `"11"`，品牌收敛至与内置 UA/Client Hints 严格对齐的 `Chrome` / `Edge`，清理冲突自定义 UA；移除内核零引用无效参数 `--fingerprint-screen-width/height` 与 `--fingerprint-location`，扩大危险自定义启动参数拦截黑名单并在 Windows 宿主跨系统模拟时展示提示。

## 0.3.0（2026-12-13）

- **全栈 7 层架构深度自检与系统性安全 / 防风控加固（Xiya Browser v0.3.0 + Team Server v0.7.0）**：
  - **内核 CLI 与 WebRTC / DNS 防泄漏对齐（Layer 1–2）**：经实机逆向比对 FingerprintChromium 148 内核识别参数，移除无效旧标志并统一启用 `--webrtc-ip-handling-policy=disable_non_proxied_udp` 与 `--disable-quic`，在启动本地代理桥时自动注入 `--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1 , EXCLUDE localhost` 阻断本地 DNS 旁路查询；补齐 `--fingerprint-screen-width/height` 与 `--fingerprint-location` 地理参数对齐，按宿主 OS 智能匹配系统字体回退与跨平台一致性（禁选非 Windows 平台 Edge 品牌），扩大关闭清洗范围与 `customArgs` 危险标志黑名单，并用 4×60ms 原子重命名保护 `Preferences` 落盘。
  - **Rust Proxy Bridge 硬化（Layer 3）**：禁止转发内网/回环 SSRF 目标（支持策略化单测开关），限制 256 并发隧道与 15s 握手读超时，修复纯 HTTP 请求转发复用与关停波及取消信号，严格校验 `CONNECT 200` 状态行。
  - **CDP 隐身拟人、MCP 闭环与沙盒安全（Layer 4–5）**：过滤 `chrome-extension://` 目标并收窄 `evaluate_json` 作用域；后台独立守护任务持续维持非 `about:blank` 新建标签页的 Focus / Visibility / 视口仿真；StorageState 导出上限提升至 2000 条并修复 IndexedDB 事务提交竞态；补齐 US 键盘 Shift/Ctrl+A 退格与平滑随机驻留拟合；`upload_files` 与媒体保存路径严格限制在 `hub_media_cache` / `agent_uploads` / `agent_downloads` 沙盒内并拒绝 `..`；收窄人工接管误报词至标题/URL 并补全 17 个主流时区偏移。
  - **E2EE 团队同步、远程监工防跨站与 Team Server v0.7.0（Layer 6）**：Vault Key 与 AES-GCM Nonce 全量切换 `rand_core::OsRng`；修复 `push_profile_snapshot_outcome` 提前误释运行锁漏洞，强制两阶段原子解包先清旧 `-wal`/LevelDB 再落盘，`pack_session` 增加 Windows 文件共享锁重试，`prepare_launch` 下载快照失败立即释锁并中止启动，心跳增加 3 次瞬态容错；远程监工 `/remote/api/*` 强制 `X-Requested-With: XiyaRemote` 防 CSRF、WebSocket `/remote/ws/screencast` 校验同域 `Origin`（兼容中继 `x-xiya-forwarded-host`）并分离直连/中继 IP 限流桶；Team Server v0.7.0 新增 `AuthLoginLimiter` 防爆破与固定耗时假哈希防用户名枚举、校验代理来源头、异步 `tokio::fs` 流式落盘与过期会话定期清理、`externalMediaUrl` / `publishedUrl` 协议白名单及资源与中继并发信号量限制。
  - **Tauri 桌面外壳 CSP 与构建零警告（Layer 7）**：启用严格 `tauri.conf.json` 内容安全策略（CSP），启动时清理遗留两小时以上的更新临时目录，修复 Tailwind CSS 正则语法误解析警告（实现 0 Vite CSS 警告）与只读「零遥测」状态展示。

## 0.2.10（2026-12-12）

- **远程监工台 3.0 完整多标签页管理与弹窗自动跟随（不覆盖现有页面）**：
  - **新建 / 新开 / 切换 / 关闭全闭环**：新增 `POST /remote/api/profiles/{id}/tabs/new` 与 `/tabs/close` 接口，在桌面端顶部浮岛与移动端底部抽屉新增 **`+ 新页`**（保留当前页面并新建空白页）、**`新开` / `Alt+Enter`**（直接在新标签页打开输入网址）及 **`✕`**（关闭当前页并智能切换相邻页，末页受保护防止误关浏览器）；修复旧版导航未传 `targetId` 导致多标签下误覆盖首个标签页的问题。
  - **空白页支持与网页弹窗自动跟随**：`targets_from_list` 放行 `about:blank` 新建页（继续屏蔽 `chrome://` / `devtools://` / `file://`）；标签下拉框增加 `[1/N]` 多页序号标注；投屏连接通过 `Page.bringToFront` 激活前台渲染并订阅 `Target.setDiscoverTargets`，点击网页内 `target="_blank"` 或 `window.open` 链接打开新标签时自动刷新列表并切换跟随（顶部下拉可随时切回原页面），弹窗自关闭后自动回落相邻页。
  - **桌面端悬浮控制岛单行精简对齐**：收紧 `#desktop-hud` 控件字距与输入框宽度并居中适配，常用桌面视口下全部按钮收敛于单行、消除右侧空余留黑。
  - **彻底消除滑动/滚动时画面闪烁与偶发黑屏**：
    - 锁定 `<canvas>` GPU 像素缓冲区（`canvasLogicalW`/`canvasLogicalH`）：修复运动流（`Page.screencastFrame` 缩放帧）与静止高清晰补帧（`Page.captureScreenshot` 全 DPR 帧）交替导致 `canvas.width/height` 反复重设、瞬间清空画布露出 `#000` 黑底的根因。
    - 帧渲染升级为 **`createImageBitmap` 离屏预解码 + `requestAnimationFrame` VSync 不透明合成（`alpha: false`）**（降级通道同步等待 `img.decode()`），确保像素未就绪绝不上屏。
    - 静止高清补帧防抖延后至 `480ms`（避免手指/滚轮间隙误打断连续滑动），并在滚动/拖拽/惯性滑行期间挂起 `setViewport` 重配，同时忽略手机浏览器地址栏伸缩（`< 80px` 高度微变）触发的投屏流重启。

## 0.2.9（2026-12-12）

- **远程监工台 3.0（Manus / Codex 式全屏零边框接管重构 · 电脑与手机端彻底分离）**：
  - **100% 全屏铺满与 0ms 首帧直出**：移除固定顶栏/底栏占屏黑框；进入投屏即按当前端真实可视区域（通过 `Emulation.setDeviceMetricsOverride` 设置精确内视口并支持窗口大小变化防抖重排，退出自动还原宿主机原窗口）满屏渲染，消除两侧/上下黑边；连接瞬间立即主动抓拍高清晰首帧并移除阻挡操作的全屏模糊遮罩；后端前进/后退升级为原生 `Page.getNavigationHistory` / `Page.navigateToHistoryEntry`。
  - **边缘收敛、触碰再弹出的隐形悬浮 HUD**：
    - **电脑端**：顶部中央收敛为半透明微药丸，鼠标触碰顶部边缘才弹出毛玻璃悬浮控制岛（总览、标签、前进/后退/刷新、地址栏、清晰度、铺满/原窗切换、接管、📌 固定），移开鼠标或点击页面自动收起。
    - **手机端**：收敛为贴右边缘、可上下拖拽位置的半隐小把手，轻点弹出轻薄底部悬浮操作抽屉（支持切换手机自适应 / 桌面宽屏视口、手动滑块拖拽锁定、呼出输入法），点击画面即刻收起。
  - **原生直觉操控与双端独立输入引擎（去掉冗余网页虚拟键盘面板）**：
    - **电脑端**：直接使用本地物理键盘与系统中文输入法在页面上实时打字（候选窗跟随点击光标），悬停可输入区域自动切换文本光标，支持 `Ctrl/Cmd+C/X/V` 与远端双向剪贴板同步，以及鼠标侧键后退/前进。
    - **手机端**：服务端基于隔离执行世界实时同步可编辑输入框几何位置（不触发 `Runtime.enable`），手机轻点网页输入框直接弹出系统原生软键盘（匹配 `search`/`email`/`tel`/`url`/`numeric` 键盘类型，并利用 `visualViewport` 自动避让软键盘 + 仅在输入时出现 32px 微型 `Esc / Tab / 粘贴 / 收起` 胶囊）；默认单指滑动带惯性滚动，长按 `0.26s` 自动震动切入按住拖拽（直接划过滑块验证），彻底告别「滚动/触控模式」手忙脚乱切换。

## 0.2.8（2026-12-12）

- **Cookie Bot（站点预热 & 登录状态巡检）全链路底层修复与拟人化升级**：
  - **根治 `模拟滚动失败：页面脚本执行失败: Uncaught`**：修复 `cdp::smooth_scroll` 多余右花括号语法错误，并重构 `cdp::extract_cdp_exception_message` 解析真实 V8 `exception.description`（不再仅暴露笼统的 `"Uncaught"`）。
  - **零主世界 JS 物理滚动与 CSP 全免疫**：站点预热滚动升级为原生 CDP 物理输入事件（`WindMouse` 轨迹 `mouseMoved` + `humanizer` 分段惯性 `mouseWheel`）并开启后台焦点伪装（`Emulation.setFocusEmulationEnabled`），登录状态巡检与 DOM 就绪检测全面迁移至隔离执行世界（`Page.createIsolatedWorld`），彻底免疫严格 CSP 与反自动化脚本检测。
  - **高延迟海外代理容错与跨域名异常接管**：`Page.navigate` 超时提升至 35 秒并检查 `errorText` 与 `chrome-error://` 错误页；单站失败时记录日志并自动跳过继续下一站，全部完成前仅在零站成功时判失败并在状态栏汇报成功站点数与累计 Cookie 条数；登录巡检接入 `classify_live_anomaly` 实时捕捉跨域名登录跳转与人机验证弹窗；窗口关闭前先断开 CDP 客户端以确保 SQLite Cookie 落盘，`cookie-bot.log` 终端面板支持自动滚动跟随最新日志。

## 0.2.7（2026-12-12）

- **远程监工台 2.0（Manus / OpenAI Codex 式接管体验与二进制低延迟引擎，Team Server v0.6.0）**：
  - **全链路零拷贝二进制中继（`ws_bin_v1` + `XYF1` + `TCP_NODELAY`）**：Team Server v0.6.0 与桌面端中继/投屏全面启用 `TCP_NODELAY`，通过 `hello`/`hello_ack` 握手自动升级为 9 字节二进制隧道与 20 字节 `XYF1` 帧协议，消除三层 Base64/JSON 序列化与 Nagle 延迟，并保留对 `v0.5.0` 服务端的自动 JSON 降级兼容；控制指令队列优先抢占视频帧、旧帧自动合并丢弃，彻底消除队头阻塞。
  - **「动时丝滑、静时锐利」与交互接管升级**：解锁竖屏 900px 高度限制、修复中继 350–650ms RTT 误降清晰度问题，新增页面静止 `280ms` 自动 `Q90` 高清截屏重绘（`高清静止帧`）；新增 `🖥 适配屏幕`、`适应窗口 / 适宽铺满 / 150% / 200%`、移动端双指捏合与桌面 `Ctrl+滚轮` 缩放、悬停鼠标透传、物理按键/修饰键与 `Ctrl+V` 直接粘贴，桌面端默认收起底部输入框释放 ~30% 视野。
  - **Codex 式实时缩略图巡检墙**：`/remote` 总览升级为 16:10 实时缩略图卡片墙（3s 缓存 + 4s 轮询、展示当前标签页标题与 URL、`needsHuman` 置顶高亮与一键接管），并在「API › 远程监工」展示 `⚡ 原生二进制流` 状态与 Clash/FlClash `DIRECT` 分流提示。
- **团队管理权限实时生效与环境同步可靠性全面修复**：
  - **成员角色/分组权限秒级热更新**：桌面端 `get_team_status`、`team_sync_pull`、`team_sync_all` 每次均通过 `GET /api/v1/auth/me` 刷新成员 `role` 与 `allowedGroups`，管理员提权或调权后成员端无需重登立即生效；代理管理/Cookie 导出/团队共享等鉴权拦截前自动向服务端二次核验，消除「已改 Owner 仍报 operator 禁止」的问题。
  - **环境与依赖资源容错全量同步**：支持运行中环境（自动化模式自动采集实时 Cookie）一键共享到团队；扩展目录缺失或遇到 Nginx `HTTP 413` 上传受限时不再整批阻断环境与代理同步，并给出清晰的 `client_max_body_size 128m;` 提示；修复快照上传异常时的独占锁泄漏；新建环境弹窗增加默认勾选的「创建后自动共享到团队」，编辑已共享环境自动静默同步，环境列表标注 `仅本机` 并支持一键共享。
- **代理 IP 与环境时区 / 语言全链路一致性修复**：
  - **创建即对齐、开机自愈、测活即同步**：扩展 `country_to_timezone` / `COUNTRY_LOCALE_MAP` 至 60+ 国家/地区，补全代理节点前缀（如 `in` / `vn` / `th` / `TH`）与中文国名智能推断；新建环境打开与切换代理时实时同步时区和语言，绑定代理、单机测活、环境启动（`resolve_effective_profile_with_proxy`）与 `get_app_state` 均自动对齐并持久化写回真实 IANA 时区与语言；启动内核同时注入 `--timezone`、`TZ` 环境变量及 CDP `Emulation.setTimezoneOverride`，并升级 `check_proxy_ip` 三源 GeoIP 容灾探测。

## 0.2.5（2026-12-12）

- **「帮助说明」6 步图文指南全面升级与 `v0.2.5` 真实高分界面重采**：
  - **6 步 `v0.2.x` 核心能力全覆盖**：重写 `HelpGuideModal.tsx` 引导内容并保持导航锚点，完整覆盖 `01 · 环境与护栏`（7 标签粘性配置抽屉、Kernel 148 高熵一致性体检与 AI 频控配额）、`02 · 代理与熔断`（4 卡健康 KPI、国别前缀识别与 Proxy Kill-Switch）、`03 · 清洗与自检`（六项体检与保留登录态无损清洗）、`04 · 团队与审计`（本机一键 Team 服务 / 1H1G 部署 / 微信邀请码与五维责任审计表）、`05 · 团队协同派单`（动态侧栏频道、1H1G 媒体池 5GB 配额水位与 AI 发布派单闭环）、`06 · 25-MCP与远控`（25 工具闭环 MCP / 无 `Runtime.enable` 隐身 SDK / Webhook 告警与 Team Server 反向中继）。
  - **快捷键速查与作者信息保留**：顶部概览区新增 `Ctrl+N` 新建环境 / `Ctrl+K` 快速搜索 / `Esc` 关闭弹窗快捷键速查条，并升级关于我们卡片体系。
  - **6 张 `v0.2.5` 真实高分 UI 截图**：重采 `apps/desktop/public/guide/` 下全套 `1280×820 @2x` 高清实景截图（`guide-profiles.png`、`guide-proxies.png`、`guide-hygiene.png`、`guide-team.png`、`guide-team-hub.png`、`guide-remote.png`），支持点击大图预览与 `Esc` 关闭。

## 0.2.4（2026-12-12）

- **Obsidian & Frosted Aura v2 设计系统与桌面端 UI/UX 全面升级**：
  - **Tokens / 主题与 CSS 原语**：建立对标 Figma 设计规范的 `theme.ts` 与 `index.css` 语义化颜色、阴影、毛玻璃、圆角、字阶与状态徽章原语，打通暗夜模式（Obsidian Precision）与日照模式（Frosted Aura Daylight）视觉一致性。
  - **分组侧边栏与全局快捷键**：重构左侧分组导航与顶栏交互，支持全局 `Ctrl+N` 快速新建环境与 `Ctrl+K` 快速检索定位，优化页面切换与沉浸浏览体验。
  - **环境详情抽屉（Sticky Drawer）与配额仪表**：升级 7 标签环境详情抽屉顶部吸顶操作栏、状态胶囊，以及安全页 AI 动作/启动配额可视化进度条与冷却状态展示。
  - **代理与扩展 KPI 仪表盘**：代理池与扩展库顶部新增关键指标 KPI 卡片，代理节点引入测活延迟分段色标徽章与状态反馈，扩展卡片统一排版密度。
  - **团队协同 IM 与派单卡片、五维审计表**：重塑团队协同频道实时沟通气泡、高对比派单状态卡片与 1H1G 媒体池水位条，并将团队责任追踪升级为五维结构化审计表。
  - **API / 25-MCP 展示与弹窗体系**：升级 Local API & 25 项 MCP 工具分类陈列页、远程监工配置卡片，以及新建环境、环境清洗自检、Cookie Bot、帮助指南等全套弹窗组件交互。

## 0.2.3（2026-12-12）

- **动态侧边栏「团队协同」中心与频道实时沟通（Team Server v0.5.0）**：
  - 仅在已启用并登录 Team Server 后于左侧导航「团队管理」下方动态显示 **「团队协同」** 入口及待发布作品琥珀色计数徽章（退出团队登录自动切回「环境配置」，无后台 Toast 干扰）。
  - 右侧 **「团队频道实时沟通」** 支持 `全员大厅 (*)` 与用户授权分组频道切换、每 5 秒自动同步成员消息与高亮派单动态通知卡片（`post_notice`，支持一键定位对应作品）以及 `Enter` 快捷发送。
- **待发视频/作品派单池与 1H1G 零 OOM 流式传输**：
  - 桌面端新增原生 Win32 多选媒体选择器（`choose_media_files`）与 64 KiB 磁盘流式上传/HTTP `Range` 断点续传下载 + SHA-256 校验缓存（`ai-media-cache`），百兆视频全程不进 WebView 内存。
  - 支持平台筛选（`TikTok` / `Facebook` / `Instagram` / `小红书` / `YouTube` / `通用`）、文案/Hashtags 一键复制、外链媒体、人工接手/已发布 URL 回填/需复核状态流转，以及一键复制 **AI 自动发布 MCP 指令**。
  - 顶部新增 **1H1G 媒体池水位条**：实时监控服务端存储水位（默认 5.0 GB 池上限、单文件 250 MB、已发布视频 72h 自动清理、配额循环淘汰已发布视频并返回 `410 Gone` 释放空间同时保留作品文案与已发布链接），Owner/Admin 支持一键释放已发布视频空间。
- **25 工具 MCP 全闭环（新增 4 项协同与隐身上传工具）**：
  - 新增 `list_team_posts`、`download_team_media`、`update_team_post_status` 与无 `Runtime.enable` CDP `DOM.setFileInputFiles` 隐身注入工具 `page_upload_files`，并同步升级 `tools/local-api/xiya-agent-sdk.mjs` 与 5 条对应 Local REST 路由。

## 0.2.2（2026-12-12）

- **AI 控号防风控 21 工具 MCP 全闭环**：Local REST API 与 MCP 服务从 7 个工具扩展至 **21 个全闭环工具**（新增 `list_proxies`、`test_proxy`、`create_profile`、`bind_proxy`、`update_profile_tags`、`check_profile_consistency`、`export_storage_state`、`import_storage_state`、`page_navigate`、`page_snapshot`、`page_screenshot`、`human_click`、`human_type`、`human_scroll`、`manage_guardrails`），无 `Runtime.enable` 采集 AXTree 与完整 `StorageState`（含 IndexedDB）。
- **WindMouse / 高斯采样 / 失焦保活欺骗**：内置物理拟人化引擎（`humanizer.rs` + `tools/local-api/xiya-agent-sdk.mjs`），覆盖 WindMouse 光标轨迹、高斯点击区域采样、对数正态打字节律与惯性滚轮；新增 **后台失焦/可见性保活欺骗 (`spoofFocusVisibility`)** 与 `Emulation.setFocusEmulationEnabled` / 地理位置协同覆盖。
- **硬代理熔断与高熵跨平台一致性体检**：上游代理不可达或国家不匹配时自动触发 **Proxy Kill-Switch**（阻断启动或返回 `502 X-Xiya-Kill-Switch: engaged`，绝不直连泄漏真实 IP）；新增 `consistency.rs` 与前端 **「高熵跨平台一致性体检」**，自动对齐内核 148 UA/`sec-ch-ua`/macOS WebGL 参数；新建代理对齐环境默认同步开启 IP 语言与时区匹配。
- **AI 频控护栏与人工接管**：新增环境级每小时/每日动作与启动配额、按环境时区的静默活跃时段门禁、超限自动冷却及 `NEEDS_HUMAN_TAKEOVER` 跨域名风控识别（支持在环境详情「安全」页可视化配置、监控台账与一键重置冷却/解除接管）。
- **1H1G Linux 静态 Team Server 优化（v0.4.0）**：服务端升级至 **Team Server v0.4.0**，支持 64 KiB 零 OOM 流式快照上传/下载、Argon2id/快照并发信号量限流、SQLite 1C1G 低内存 Pragma、`x86_64-unknown-linux-musl` 静态无依赖二进制及 `deploy/team-server/install-linux-1c1g.sh` 一键部署脚本。

## 0.2.1（2026-12-12）

- **团队管理与全量 Cookie / 历史同步重构**：
  - 支持将本地环境的 Cookies、浏览历史（`History`）、书签（`Bookmarks`）、`Web Data`、扩展状态、账号凭据、关联代理与扩展一键加密打包共享到团队（`team_share_profiles`），跨分组同名资源自动隔离；登录且配置 Vault Key 后激活即刻及每 30 秒后台静默增量同步。
  - 新增 **微信一键邀请接入码（`xiya-team://v1/...`）**：管理员新建或为已有成员一键生成包含服务器地址、账号及 Vault Key 的微信邀请卡片；成员在「团队管理」粘贴整段消息即可一键完成登录、配密钥与全量资源同步；成员权限分组全面升级为可视化勾选框。
  - 在「环境配置」「网络代理」「插件扩展」主列表及详情抽屉直接提供一键共享/同步/回传快照操作及共享状态徽章，同时支持团队环境与资源「取消共享」。
  - 修复点击浏览器右上角 `[X]` 关闭窗口时未触发快照回传与锁释放的问题。
- **五维全链路责任追踪中心（Team Server v0.4.0）**：
  - 审计日志升级为「责任追踪日志」，服务端记录 `actorIp` 与 `deviceName`，新增客户端行为上报接口（`POST /api/v1/audit-logs/events`）与登录失败审计（`auth_login_failed`），覆盖 24 类动作中文标签、风险等级徽章、目标名称解析、详情中文摘要、多维筛选与 UTF-8 BOM CSV 报表导出。
- **远程控制弱网与虚拟网卡优化**：
  - 准确识别并降级 `Karing TUN`、`Clash`、`Mihomo`、`WSL`、`Hyper-V`、`VirtualBox` 等虚拟网卡（标注「虚拟网卡，手机不可达」），远程监工优先展示真实 `Tailscale` 与 `局域网 Wi-Fi/有线` 多地址复制胶囊。
  - 远程投屏升级零膨胀帧背压（`frameAck` + `seq` + `min_frame_interval`）、`TCP_NODELAY` 低延迟传输、移动端 RTT 实时测速、`自适应` 清晰度滞回调节、30 Hz 鼠标节流及指数退避自动重连。

## 0.1.10（2026-12-12）

- 优化代理节点默认命名规则：新增国家代码前缀自动识别与补全（如 `JP SOCKS5 198.51.100.12`、`US ...`、`VN ...`），覆盖一键批量导入、智能粘贴填充、手动新增/留空回退及测活 GeoIP 结果自动回写；已有默认名称会在加载或测活后无损补齐国家前缀，自定义节点别名始终保持不变。

## 0.1.9（2026-12-12）

- 全局消息通知与团队操作提示改为顶部悬浮叠层卡片（Floating Toast，支持一键关闭与自动收起），彻底消除测活、启停环境或复制地址时页面组件整体下移抖动的问题。

## 0.1.8（2026-12-12）

- 修复 Windows 桌面端停留在远程监工/团队管理页面或关闭环境时弹出 PowerShell / 命令行黑框一闪而逝的问题——改用原生 Win32 `GetAdaptersAddresses` 进程内毫秒级枚举网卡 IPv4，彻底移除后台 PowerShell 调用，并为 `taskkill` 进程树回收加上 `CREATE_NO_WINDOW` 无窗口标志。

## 0.1.7（2026-12-12）

- 「团队管理 → 连接与同步」新增「在本机运行 Team 服务」一键启停面板，内嵌 Team Server（支持 `0.0.0.0` 局域网/Tailscale 共享与 `127.0.0.1` 本机模式、展示共享连接地址并自动回填探测）。
- 新增「环境清洗与自检」工作台（入口位于「环境配置」与「团队管理」），支持内核防泄露门禁、DPAPI 加密、重复指纹种子防关联体检、失效引用、残留锁与缓存空间六项自检，以及保留 Cookie/登录态的无损一键清洗。
- 顶栏暗夜/日照切换按钮旁新增「帮助说明」图文指南弹窗，内置 5 张真实界面高清截图、卢涛团队外贸研发初衷说明与建议反馈邮箱（`lutao581314@gmail.com`）。
- 优化桌面端 Rust 库构建目标（`rlib`），兼容 Windows GNU（MinGW）与 MSVC 工具链。

## 0.1.6（2026-12-11）

- 新配置使用固定的本地 API 端口。新增端口和实例发现文件，以及受限的本机代理 Host / Origin 配置。已有端口设置继续生效。
- 桌面、REST 和 MCP 支持复用同模式会话，以及明确授权后重启并切换模式。正常关闭优先等待 Chromium 保存 profile，切换时保留已有本机数据。
- 新增只读登录状态巡检。桌面巡检识别登录、检查点和站点限制，必要时留给人工接管。独立 PowerShell 客户端可以使用 Windows DPAPI 保存报告。
- 补齐 REST、Cookie 和 MCP 本地接口文档，并加入 Node 26 与 PowerShell 5.1 / 7 的发现及断线恢复示例。
- 修复 launcher.rs 损坏问题，恢复优雅关闭与模式切换。
