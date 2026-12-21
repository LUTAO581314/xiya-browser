# Xiya Browser 本地接口与 41-MCP 文档（v0.5.2）

Xiya 在桌面端进程内同时提供 **Local REST API (v1)** 与 **MCP (Model Context Protocol, JSON-RPC 2.0 over HTTP)**；成员、独占锁、团队加密同步、Team Hub 媒体协同与团队中继云手机由 `Team Server v0.8.0` 提供（旧版 v0.7.1 不包含 `/api/v1/relay/edge/*` 云手机中继接口）。

团队共享云手机（v0.5.0 新增，需 Team Server v0.8.0）：`GET /api/v1/relay/edge/hosts`、`ANY /api/v1/relay/edge/{relay_host_id}/{*rest}`、`GET /api/v1/relay/edge/{relay_host_id}/ws/*rest` 均走 `Authorization: Bearer`；video/touch 使用 `ws_bin_v2` 有序无损通道，1 路 H.264 建议带宽 ≥2 Mbps，小带宽/慢消费者可降级低带宽截图操控；`viewer` 只读且 `touch` 返回 `403 REMOTE_ROLE_FORBIDDEN`，`operator` 持 90s TTL 独占锁；老 Team Server v0.7.1 返回 `requires Team Server v0.8.0` 升级提示。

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
