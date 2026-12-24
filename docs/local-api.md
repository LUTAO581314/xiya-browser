# Xiya Browser 本地接口与 41-MCP 文档（v0.5.4）

Xiya 在桌面端进程内同时提供 **Local REST API (v1)** 与 **MCP (Model Context Protocol, JSON-RPC 2.0 over HTTP)**；成员、独占锁、团队加密同步、Team Hub 媒体协同与团队中继云手机由 **`Team Server v0.8.2`** 提供（`v0.8.0+` 起支持 `/api/v1/relay/edge/*` 与 `ws_bin_v2`，`v0.8.1+` 起支持 `operator` 自有环境/代理上传，**强烈建议升级至 `v0.8.2`** 以启用中继网关强鉴权/RBAC、`ws_bin_v2` `256` 帧 / `8 MiB` 背压与 `owner/admin` 专属审计日志；旧版 `v0.7.1` 不包含云手机中继接口）。

团队共享云手机（v0.5.0 新增，强烈建议 Team Server v0.8.2）：`GET /api/v1/relay/edge/hosts`、`ANY /api/v1/relay/edge/{relay_host_id}/{*rest}`、`GET /api/v1/relay/edge/{relay_host_id}/ws/*rest` 均走 `Authorization: Bearer`；video/touch 等有序流使用 `ws_bin_v2` 有序无损通道（`256` 帧 / `8 MiB` 有界 FIFO，慢消费者主动发送 WebSocket `1013 ordered_stream_slow` 关闭），1 路 H.264 建议带宽 ≥2 Mbps，小带宽/慢消费者可降级低带宽截图操控；`viewer` 只读且 `touch` 返回 `403 REMOTE_ROLE_FORBIDDEN`，`operator` 持 90s TTL 独占锁；老 Team Server v0.7.1 返回 `requires Team Server v0.8.0` 升级提示。

---

## 1. 地址发现、防重绑定与鉴权

在桌面端「**API → 本地 API 与 MCP**」启用服务并生成 Bearer Token 后，Xiya 默认监听 `127.0.0.1:18910`（可自定义固定端口或 `0` 自动分配），并在 `%LOCALAPPDATA%\XiyaBrowser\data`（或环境变量 `XIYA_DATA_DIR`）写入只含端口和实例 UUID 的发现文件（绝不写入 Token）：

- `api.port`：实际监听端口号。
- `api.endpoint.json`：`{ "service": "xiya-browser-local", "port": ..., "instanceId": "..." }`。
- 客户端（见 `tools/local-api/xiya-agent-sdk.mjs`）必须核对两文件端口一致，再访问免鉴权的 `GET /health` 核对 `service` 与 `instanceId` 匹配，然后才附带 `Authorization: Bearer <Token>` 发起业务调用。
- 服务端严格校验 `Host`、`Origin`（拒绝非回环或跨源访问）与 `Sec-Fetch-Site: cross-site`，拦截 DNS 重绑定与网页端跨站探测。

---

## 2. REST API v1 完整路由

成功响应固定为 `{ "ok": true, "data": ..., "error": null }`，失败响应为 `{ "ok": false, "data": null, "error": "说明" }`。

| 分组 | 方法与路由 | 说明 |
|---|---|---|
| 健康检查 | `GET /health` | 返回 `service`、`instanceId`、`version`、`kernelVersion`、`runningSessions`（免 Token） |
| 环境编排 | `GET /api/v1/profiles` | 列出全部环境摘要（含 `proxyId`、`tags`、`guardrails` 状态） |
| | `POST /api/v1/profiles` | 创建新环境并运行 `consistency` 指纹对齐 |
| | `PATCH /api/v1/profiles/:id` | 更新环境名称、备注、标签或代理绑定 |
| | `DELETE /api/v1/profiles/:id` | 安全删除环境（运行中禁止删除） |
| | `POST /api/v1/profiles/:id/proxy` | 绑定或解绑代理并同步地区/时区/语言 |
| | `PUT` / `POST /api/v1/profiles/:id/tags` | 覆盖或更新环境标签 |
| | `GET` / `POST /api/v1/profiles/:id/consistency` | 执行或自动修复 Kernel 148 高熵跨平台一致性 |
| 代理测活 | `GET /api/v1/proxies` | 列出已配置的代理摘要与延迟状态 |
| | `POST /api/v1/proxies/:id/test` | 经本地 Rust 桥测活并返回出口 IP/国家/时区 |
| 会话控制 | `GET /api/v1/sessions` | 列出运行中的会话与 `cdpPort` / `wsEndpoint` |
| | `POST /api/v1/profiles/:id/launch` | 启动环境（支持 `mode`: `manual` / `agent`，`restartIfRunning`） |
| | `POST /api/v1/profiles/:id/close` | 关闭指定运行会话 |
| | `GET /api/v1/profiles/:id/inspection` | 登录态巡检（只读同源标签，返回 `online` / `needs_login` / `checkpoint` / `restricted` / `unknown`） |
| 存储迁移 | `POST /api/v1/profiles/:id/cookies/inject` | 注入 Cookie |
| | `GET /api/v1/profiles/:id/cookies/export` | 导出 Cookie（`?save=true` 可落盘，受团队权限控制） |
| | `GET /api/v1/profiles/:id/storage-state` | 导出完整 Playwright 兼容 `StorageState`（Cookie + `localStorage` + `sessionStorage` + `IndexedDB`） |
| | `POST /api/v1/profiles/:id/storage-state` | 恢复完整 `StorageState`（请求体上限 `4 MiB`） |
| 隐身控页 | `POST /api/v1/profiles/:id/page/navigate` | 导航到目标 URL，自动侦测风控挑战并触发 `NEEDS_HUMAN_TAKEOVER` |
| | `GET` / `POST /api/v1/profiles/:id/page/snapshot` | 零 `Runtime.enable` AXTree 结构快照 + 坐标框 |
| | `GET` / `POST /api/v1/profiles/:id/page/screenshot` | 页面截图（PNG/JPEG） |
| | `POST /api/v1/profiles/:id/page/click` | WindMouse 轨迹 + 高斯中心带随机落点点击 |
| | `POST /api/v1/profiles/:id/page/type` | 物理键码映射 + 对数正态节奏输入（CJK 走 `Input.insertText`） |
| | `POST /api/v1/profiles/:id/page/scroll` | 物理分段惯性滚轮滚动 |
| | `POST /api/v1/profiles/:id/page/upload` | 无主世界 JS 经 `DOM.setFileInputFiles` 上传本地文件（默认限制在沙箱目录内） |
| 风控护栏 | `GET /api/v1/profiles/:id/guardrails` | 读取小时/日配额台账与冷却状态 |
| | `PUT` / `POST /api/v1/profiles/:id/guardrails` | 执行 `configure` / `request_takeover` / `clear_takeover` / `reset_cooldown` |
| 团队协同 | `GET` / `POST /api/v1/team-hub/posts` | 查询或创建 Team Hub 发帖派单任务 |
| | `POST /api/v1/team-hub/messages` | 发送 `#全员大厅` 或分组频道消息 |
| | `POST /api/v1/team-hub/posts/:post_id/download-media` | 流式下载并校验 SHA-256 团队视频/图文素材到本地沙箱 |
| | `PATCH /api/v1/team-hub/posts/:post_id/status` | 回填 `pending` / `claimed` / `published` / `needs_review` 与作品链接 |

---

## 3. MCP 41 工具闭环清单（`POST /mcp`）

支持协议版本 `2025-11-25`、`2025-06-18`、`2025-03-26`。完整 **41 个内置 MCP 工具**（25 个浏览器/团队/护栏工具 + 16 个 `edge_*` 云手机工具）：

1. **代理与环境编排 (7)**：`list_profiles`、`list_proxies`、`test_proxy`、`create_profile`、`bind_proxy`、`update_profile_tags`、`check_profile_consistency`
   - `list_profiles` / `create_profile` 返回的脱敏环境摘要包含：`id`、`name`、`group`、`platform`、`tags`、`proxyId`、`os`、`osVersion`、`brand`、`brandVersion`、`timezone`、`lang`、`acceptLang`、`autoTimezoneByIp`、`autoLangByIp`、`startUrl`、`defaultMode`、`webgpuPolicy`、`deviceScaleFactor`、`spoofFocusVisibility`、`guardrails`、`actionLedger`、`createdAt`、`lastLaunch`（不含 Cookie、账号密码、TOTP 与备注）。
2. **会话与状态迁移 (7)**：`launch_profile`、`list_sessions`、`close_profile`、`inject_cookies`、`export_cookies`、`export_storage_state`、`import_storage_state`
3. **零 `Runtime.enable` 隐身控页与拟人交互 (7)**：`page_navigate`、`page_snapshot`、`page_screenshot`、`human_click`、`human_type`、`human_scroll`、`page_upload_files`
4. **防风控护栏与团队协同派单 (4)**：`manage_guardrails`、`list_team_posts`、`download_team_media`、`update_team_post_status`
5. **云手机边缘实机控制 (16)**：`edge_list_hosts`、`edge_host_status`、`edge_list_instances`、`edge_create_instance`、`edge_instance_action`、`edge_proxy_get`、`edge_proxy_set`、`edge_proxy_stop`、`edge_proxy_probe_egress`、`edge_screenshot`、`edge_adb_info`、`edge_exec_shell`、`edge_gps_inject`、`edge_install_apk_batch`、`edge_upload_file_batch`、`edge_update_user_prop`

---

## 4. 安全边界与拟人化细节（自 v0.3.0 起持续加固）

- **文件沙箱隔离**：`page_upload_files` 默认仅允许上传 `%LOCALAPPDATA%\XiyaBrowser\data\hub_media_cache` 与 `agent_uploads` 目录内的文件（防止间接提示词注入窃取宿主配置）；`download_team_media` 的 `saveAsPath` 收敛于 `agent_downloads` / `hub_media_cache` 目录内，禁止 `..` 路径穿越。
- **常驻 CDP 仿真守护**：`agent` 会话启动后后台维持长驻 CDP 连接保持 `Emulation.setFocusEmulationEnabled`、经纬度与时区持续生效，并结合 Kernel 148 原生 `--timezone` 与 `--webrtc-ip-handling-policy=disable_non_proxied_udp`（v0.3.1 起已移除内核零引用的 `--fingerprint-location` 参数，地理坐标由 CDP 仿真守护维持）。
- **错误码与重试准则**：遇到 `409 NEEDS_HUMAN_TAKEOVER` 或 `429 RATE_LIMIT_COOLDOWN` 必须立即停手交由人工接管或等待冷却；`xiya-agent-sdk.mjs` 默认仅对只读接口自动退避重试，不对点击/输入/上传等非幂等动作在超时后重放。

---

## 5. 官方 SDK 与 CLI 自测

```powershell
node tools/local-api/xiya-client.mjs health
node tools/local-api/xiya-client.mjs tools
node --test tools/local-api/xiya-client.test.mjs
node --test tools/local-api/xiya-agent-sdk.test.mjs
```

---

## 6. v0.5.2 统一 Relay + Exit 与 K30 防漏契约

- **浏览器 Relay + Exit**：`ProxyView.relay` 返回非敏感摘要 `{exitMode, primaryName, primaryServer, primaryPort, backupName?, backupServer?, backupPort?, hasPrimaryUri, hasBackupUri}`；`CreateProxyInput` 支持 `relay: {primaryUri, backupUri?, primaryName?, backupName?, exitMode}` 与 `removeRelay`。`exitMode="relay"` 使用 `proxyType="direct"`（出口由 Relay 服务端按 `authUser` UUID 选择）；`exitMode="chain"` 使用 `proxyType="socks5"|"http"` + Exit 主机/端口/账密。Relay URI 中的 UUID、Reality public-key/short-id 仅保存在加密状态中，任何 MCP/REST 返回、日志、错误与 UI 均不回显。
- **`test_proxy` / `ip_geo`**：经 Relay 探测时返回 `viaRelay: true`、`relayName`、`sourcesCount`（成功源数）、`geoConfidence`（`full` / `partial` / `conflict` / `unknown`）与 `conflicts`（一机一 IP 冲突告警）。单源超时导致成功源少于基准时标记 `partial`，不得静默改绿。Relay 或 Exit 断开时返回 `ok: false`，绝不再走本机直连。
- **订阅拉取经 Relay**：`k30_fetch_subscription(url, proxyId?)` / `k30_fetch_subscription_meta(url, proxyId?)` 支持传入已配置 Relay 的代理 ID；`proxyId` 非空时经临时 `sing-box` 隧道拉取，失败 fail-close，结果附 `viaRelay` / `relayName`。
- **K30 `edge_proxy_set` 新参数**：
  - `relayNodeId`：引用 VPN 订阅节点库中的 `VLESS + Reality` 节点（单跳 Relay direct）；`relayNodeId` + `exitNodeId` 为 Relay → Exit 双跳；仅 `exitNodeId` 为单跳出口节点。
  - `skipProbe?: boolean`（默认 `false`）：默认绑定成功后自动调用真实出网拨测并持久化 `latestProbe`；`true` 时跳过拨测，返回 `probeSkipped: true`。
  - 保留 `engineType=1` 先 `clear_proxy_bindings` 再 `cbs_proxy_set`、`engineType=2` 原子覆盖；保留 `proxyId` / `transitProxyId` / `proxyUrl` / 结构化字段模式，不能与新节点模式混用。
- **K30 拨测持久化与展示**：`edge_proxy_get` 返回 `latestProbe`（`egressOk`、`exitIp`、`exitCountry`、`latencyMs`、`checkedAt`、`errorCode`、`status`、`controlPlaneHealthy` 等）、`probeStale`、`egressConflicts`；`edge_list_instances` / `edge_host_status` 每个实例附 `latestProbe` 与 `egressConflicts`；`edge_proxy_probe_egress` 写回持久化并返回 `checkedAt`、`persisted`、`conflicts`。绑定变更或 `edge_proxy_stop` 会使旧拨测失效。仅 `egressOk=true` 显示绿色，控制面 `healthy=true` 不等于真实出网成功。
- **一机一 IP 冲突检测与地理一致性**：同一 `exitIp`、同一代理或同一绑定配置被多个 K30 实例/浏览器环境共享时返回 `duplicate_exit_ip` / `duplicate_proxy` / `duplicate_binding` 警告；`computeK30GeoWarnings` 对出口国家与云机国家/时区/语言不一致给出 `GEO_*` 提示（仅提示人工确认，不自动修改）。订阅节点 TCP 测速文案明确为“TCP 建连测速（仅端口可达，不代表协议可用或真实出网）”。
- **MCP 工具与导出**：`edge_proxy_set`、`edge_proxy_get` 描述已更新；非法代理协议报错为 `不支持的代理类型，仅支持 ...`；`export_cookies` 仅返回 `cookies`（不再重复 `cookiesJson`），完整浏览器状态请使用 `export_storage_state`。
- **MCP 工具计数**：`GET /health` 与 `AppStateResponse.mcpToolCount` / `LocalApiStatus.mcpToolCount` 提供实时在线工具数（当前 41），UI 不再写死 `25 MCP` / `41`。
- **运行日志**：启动、设置变更、更新检查/安装、代理 Relay/探测失败、Kill-Switch 502、K30 拨测失败、panic 均写入 `<data_dir>/logs/xiya.log`（JSON Lines，默认 2 MiB × 5 轮转）；敏感字段与文本自动脱敏，不记录 Token、UUID、Reality 密钥、代理密码或 Cookie 明文。

### `/api/v1/edge/*` REST 路由（与 MCP `edge_*` 对应）

| 方法 | 路由 | 说明 |
|---|---|---|
| GET | `/api/v1/edge/hosts` | 列出已配置 K30 宿主机 |
| GET | `/api/v1/edge/host/status` | 宿主机概览（实例附 `latestProbe`/`egressConflicts`） |
| GET / POST | `/api/v1/edge/instances` | 列出实例 / 创建实例 |
| POST | `/api/v1/edge/instances/action` | `run`/`stop`/`reboot`/`reset`/`delete`/`replace_devinfo` |
| GET / POST | `/api/v1/edge/instances/:db_id/proxy` | 读取脱敏代理状态（含 `latestProbe`）/ 绑定代理（支持 relayNodeId/exitNodeId/skipProbe） |
| POST | `/api/v1/edge/instances/:db_id/proxy/probe` | 真实出网拨测并持久化 |
| POST | `/api/v1/edge/instances/:db_id/proxy/stop` | 停止代理并清除旧拨测记录 |
| GET | `/api/v1/edge/instances/:db_id/screenshot` | 实例截图 |

## 7. v0.5.3 团队权限：operator 自有环境/代理共享（Team Server v0.8.1）

- **版本配对**：桌面端 **v0.5.3** 与 Team Server **v0.8.1** 配套支持 `operator` 上传；Team Server v0.8.0 仍可读取既有数据，但会拒绝 `operator` 写操作。
- **数据迁移（无损）**：`profiles` 新增 `created_by TEXT NOT NULL DEFAULT ''`；启动时幂等检测缺列并 `ALTER TABLE`，历史空值行用 `updated_by` 回填。`ProfileMeta` / 环境列表新增 `createdBy`（用户 ID），旧客户端忽略新增字段不受影响。历史行无法恢复真正创建者，按最后修改者归属；`owner/admin` 仍可管理全部历史环境。
- **`PUT /api/v1/sync/profiles/:id` 权限**：
  - `viewer`：`403 forbidden`。
  - `owner/admin`：保持全量权限。
  - `operator`：目标 `group` 必须非空且通过 `can_view_group`（`allowedGroups` 为空不可上传，`"*"` 视为全部）；`expectedRevision == 0` 且不存在时允许创建并写入 `created_by = user.id`；已存在时仅当 `created_by == user.id` 且原/新分组均授权才允许更新，否则返回 `403 profile_not_owned`（“无权修改他人创建的团队环境配置”）。首次登记自己的环境后，可直接申请独占锁并上传首次快照，无需额外特权。
- **`PUT /api/v1/sync/resources/:kind/:id` 权限**：
  - `viewer`：一律 `403`。
  - `extension`：仍仅 `owner/admin` 可上传；`operator` 返回 `403`。
  - `profile` / `proxy`：`owner/admin` 全量；`operator` 仅可上传到授权分组；新建资源写入 `created_by = user.id`；更新仅当既有资源 `created_by == user.id` 且原/新分组均授权，否则 `403 resource_not_owned`；既有资源分组不可变更（`409 resource_group_conflict`）。
  - `DELETE /api/v1/sync/resources/:kind/:id` 与 `DELETE /api/v1/sync/profiles/:id`：保持仅 `owner/admin`，防止误删/恶意删除团队资产；桌面端 operator 不显示取消共享/删除团队资源入口。
- **桌面端行为**：
  - `operator` 共享自己创建的环境时，可随环境一并加密共享其本地新建且尚未共享的代理到授权分组；挂载的未共享扩展自动跳过并提示「扩展需由 Owner/Admin 统一共享到团队」，不阻断环境本身。
  - 缺失团队 `vault_key_base64` 时 `operator` 不得自动生成新密钥，返回结构化错误 `{"code":"vault_key_missing","message":"..."}`（需联系 Owner/Admin 初始化或通过加入码/设备授权获取）。
  - 对他人/管理员创建的已共享环境：`operator` 的共享/推送跳过元数据 `upsert`，仅持锁上传最新会话快照；显式覆盖元数据由桌面端与服务端双重拒绝（`profile_not_owned`）。
  - 资源发布同样校验扩展仅管理员、自有资源与授权分组（`resource_not_owned` / `group_not_allowed` / `resource_kind_forbidden`）；`operator` 不具备生成团队密钥、取消共享、删除团队资产与批量重发权限。
- **前端权限**：区分 `isTeamAdmin`（`owner/admin`）与 `canShareOwnProfile`（`owner/admin/operator`）；`operator` 仅在未共享本机环境或 `createdBy === userId` 的自建环境显示共享/上传更新入口，分组选择器仅展示授权分组（空则禁用并提示联系管理员）；他人环境保留启动、快照同步，不显示覆盖/删除/取消共享；扩展页仍仅 `owner/admin` 显示共享；代理页允许 `operator` 共享自己新建/未共享代理到授权分组。

## 8. v0.5.4 安全加固、协议契约与性能 Phase 1（Team Server v0.8.2）

- **`TS-SEC-001` 反向中继网关鉴权与 RBAC**：
  - 仅 `GET` / `HEAD` `/remote` 与 `/remote/` 保留公开（静态登录壳）；所有 `/relay/:host_id/remote/api/*`、`/relay/:host_id/remote/ws/*` 与其他路径必须携带有效 `Authorization: Bearer` Team Session Token（缺失/无效返回 `401`）。
  - 路径规范化拒绝 `..`、`\`、`\0`、`//` 与编码穿越（`%2e`、`%2f`、`%5c`、`%00`），统一返回 `400`。
  - 网关无条件剥离客户端伪造的 `x-xiya-team-*` 与 `x-xiya-relay-*` 请求头，并由服务端按认证主体注入可信 `x-xiya-team-user-id`、`x-xiya-team-username`、`x-xiya-team-role`。
  - 网关 RBAC 拦截（非法透传到达宿主机次数为 `0`）：`viewer` 写方法（`POST`/`PUT`/`PATCH`/`DELETE`）与 `touch`/`input` 返回 `403 REMOTE_ROLE_FORBIDDEN`；非管理员访问 `/shell`、`/adb`、`adb_*`、`adb-*` 返回 `403 REMOTE_ADMIN_REQUIRED`；跨组 `group=`/`profiles/{id}`/`screencast/{id}`/`resources/{kind}/{id}` 返回 `403 REMOTE_GROUP_FORBIDDEN`；未共享云机宿主返回 `403 edge_host_not_shared`。
- **`TS-PERF-001` `ws_bin_v2` 有序无损流与慢消费者背压**：
  - 有序流与合并丢帧媒体流严格分离：`/remote/ws/screencast/` 走 `LatestFrameSlot`；`ws_bin_v2` 有序通道（如 K30 video/touch）使用有界 FIFO（`ORDERED_MAX_FRAMES = 256`、`ORDERED_MAX_BYTES = 8 MiB`，上游等待超时 `ORDERED_SLOW_TIMEOUT = 5s`），绝不覆盖或丢弃中间帧。
  - 当慢消费者出站队列满时，流进入 poisoned 状态，通知宿主机 `ws_close`（`ordered_stream_slow`），并向客户端发送 WebSocket Close **`1013 ordered_stream_slow`** 后回收连接。
- **`K30-SEC-001` 出口脱敏与审计权限收紧**：
  - `k30_host_overview` 与全部 K30 IPC / Local API / MCP 出口统一执行脱敏，彻底剥离 `adi_pass`、`adiPass`、`s5_text`、`s5Text`。
  - Team Server `v0.8.2` 将 `GET /api/v1/audit-logs` 收紧为仅 `owner`/`admin` 可访问（`viewer`/`operator` 返回 `403`）；底层 `audit::list` 亦严格将非管理员查询范围限定为 `actor_id = viewer.id`。
- **`MCP-ORD-001` 参数校验前置**：
  - `download_team_media`（`saveAsPath` 路径穿越或超出沙箱目录）在单机模式/登录态检查前返回 JSON-RPC `-32602` + `INVALID_INPUT`。
  - `edge_upload_file_batch`（目标路径穿越）、`edge_gps_inject`（经纬度越界 `[-90, 90]` / `[-180, 180]`）、`edge_proxy_get`（非法 `dbId`）在宿主机存在性检查前返回工具错误（`isError: true`）+ `INVALID_INPUT`。
- **`S1-BUG-001` Chromium 148 TextMetrics 补丁与只读兜底**：
  - 构建期脚本 `tools/patch-kernel-148-textmetrics.ps1` 已接入 `windows-release.yml`（发版 MSI 内置已补丁 `chrome.dll`）。
  - 运行期若检测到目标 `chrome.dll` 未补丁且原目录只读（如 `Program Files`），不再静默忽略，自动暂存至可写短路径 `%LOCALAPPDATA%\XiyaBrowser\kr\<hash>\`、清除只读位并完成补丁校验；仍失败则 fail-closed 返回 `KERNEL_HOTFIX_FAILED`。
- **`S1-NOTE-002` `proxy_bridge` 明文 HTTP 半关闭修复**：
  - 明文 HTTP GET 经 SOCKS5 / `sing-box` 转发时启用 `TCP_NODELAY`，发送完请求体后执行 `flush()` 而非过早 `upstream_writer.shutdown()`，待完整响应回传后再关闭双向连接；保留 `502` + `X-Xiya-Kill-Switch: engaged` 硬熔断红线。
- **Cookie 同步就绪与性能 Phase 1 契约**：
  - `export_cookies_with_readiness`：当持久化 Cookies 库非空时最多重试 `6` 次（间隔 `200ms`）并回退页面级 `Network.getAllCookies`，始终返回标准 JSON 数组（不返回 `null`）。
  - 代理测活采用 Happy Eyeballs 并发竞速（`PROBE_QUORUM_HITS = 2`、`750ms` 次包宽限期）+ `10s` SHA-256 负缓存。
  - 团队会话快照改用 **`zstd` level 3** 编码（解码自动识别 `zstd` 与旧版 `gzip` 魔数；同一团队共享快照需统一升级至 `v0.5.4+`），并增加在途上传并发合并与 `800ms` 自动共享防抖。
  - K30 批量出网拨测队列（`BoundedProbeQueue`）默认并发度由 `2` 提升至 `5`。
