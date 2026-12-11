# Xiya Browser 本地接口

Xiya 在自己的桌面进程内提供 REST 和 MCP。成员、锁、同步目录与审计接口由独立的 Team Server 提供。

## 地址发现与鉴权

「本地 API 与 MCP」可启用服务、配置实际监听端口和生成 Bearer Token。新配置默认监听 `127.0.0.1:18910`。升级保留已有端口设置，原先的 `0` 继续表示自动分配。固定端口冲突会在面板报错。

监听后，Xiya 在数据目录写入两个发现文件，正常停止时清理。Windows 的默认目录是 `%LOCALAPPDATA%\XiyaBrowser\data`，也可使用 Xiya 已有的 `XIYA_DATA_DIR` 覆盖。

- `api.port` 是实际端口，一行十进制数字。
- `api.endpoint.json` 提供 `service: "xiya-browser-local"`、`port` 和每次监听新生成的 `instanceId`。文件不包含 Token。
- 客户端先核对两个文件的端口，再访问 `GET /health` 比对 `data.service` 和 `data.instanceId`，通过后才发送鉴权头。重启、换端口或端口被别的进程占用时，检测失败后重新读取发现文件。

管理请求需要 `Authorization: Bearer <本地 Token>`，`GET /health` 可在无 Token 时读取。服务默认接受 `Host: 127.0.0.1:<实际端口>`，如有 `Origin` 则同时检查。可信本机转发可在面板分别填写允许的 Host 与 Origin，每行一个。例如在双方均仅监听回环的本机代理中配置 `localhost:18080` 和 `http://localhost:18080`，代理可按该配置保留来源头。地址只接受 `127.0.0.1`、`localhost` 或 `[::1]` 加明确端口。每个管理请求仍须通过 Bearer 校验，转发头和通配符不参与授权。客户端应禁用系统代理和 HTTP 重定向，使 Token 留在本机。

## REST v1

成功响应封装为 `{ "ok": true, "data": ..., "error": null }`，失败为 `{ "ok": false, "data": null, "error": "说明" }`。

| 方法与路由 | 参数和返回 |
| --- | --- |
| `GET /health` | `service`、`instanceId`、`version`、`kernelVersion`、`runningSessions`。 |
| `GET /api/v1/profiles` | 环境摘要数组，含 ID、名称、分组、标签和时间。 |
| `GET /api/v1/sessions` | `profileId`、`pid`、`mode`、`startedAt`、`status`、`cdpPort`、`wsEndpoint`、`bridgePort`。 |
| `POST /api/v1/profiles/:id/launch` | JSON 可含 `mode`（`manual` 或 `agent`）和 `restartIfRunning`（布尔值）。省略模式时使用环境默认值。返回会话摘要。 |
| `POST /api/v1/profiles/:id/close` | 空请求体，返回 `{ "closed": boolean }`。会话已关闭时返回 `false`。 |
| `GET /api/v1/profiles/:id/inspection` | 可选 `successTitle` 为已登录页面的完整标题。读取现有自动化会话状态，无导航操作。返回 `profileId`、`status`、`reason`、`observedAt`。 |
| `POST /api/v1/profiles/:id/cookies/inject` | 已有的本机 `agent` 接口，接受可选 `cookies` 字符串和 `url`。省略时取该环境已存内容和启动 URL。返回 `profileId`、`injected`。 |
| `GET /api/v1/profiles/:id/cookies/export` | 已有的本机 `agent` 接口，返回 `profileId`、`count`、`cookies` 数组、`cookiesJson` 字符串和 `saved`。默认只读，显式 `save=true` 会经应用持久化。团队已有导出权限仍适用。 |
| `GET /api/v1/proxies` / `POST /api/v1/proxies/:id/test` | 查看代理摘要、检测已有代理。 |

常见错误为 `400` 参数错误或业务条件不满足、`401` Token 无效或缺失、`403` 来源不匹配、`404` 无此路由、`409` 运行中的不同模式需要确认或当前无法安全关闭、`413` 请求体超限、`503` 服务暂不可用。业务错误的提示见 `error`。

`manual` 会话没有调试端口。`agent` 的 `wsEndpoint` 只用于本次会话，内核尚未就绪或就绪检查失败时可能为空。对同一个环境重复请求当前模式，返回现有会话。跨模式使用 `{"mode":"agent","restartIfRunning":true}` 显式授权正常关闭并重开，正在人工接管或窗口未确认关闭时返回冲突。旧 CDP 地址随旧会话失效。

浏览器重开沿用同一 profile 目录，保留 Chromium 已持久化的数据。切换模式时跳过「关闭时清理」和已存 Cookie 的自动再次注入。平时主动关闭仍尊重清理设置。正常退出会尝试让 Chromium 先写回数据。被站点设为会话级或已过期的 Cookie 是否依然有效，由 Chromium 和站点决定。

## MCP 连接与恢复

向同一个回环地址的 `/mcp` POST JSON-RPC 2.0。先发送 `initialize`，使用返回的 `protocolVersion`，发送 `notifications/initialized`，随后调用 `tools/list` 或 `tools/call`。`Accept` 为 `application/json, text/event-stream`，协商后发送 `MCP-Protocol-Version`。

当前传输按请求返回单条 JSON，可用 `ping` 自检。`GET /mcp` 返回 `405`。`launch_profile` 的参数与 REST 等价，多一个必填的 `profileId`。其余常用工具为 `list_profiles`、`list_sessions`、`close_profile`、`inject_cookies`、`export_cookies` 和 `test_proxy`。

断线后重新发现端口、重新初始化，并重新拉取列表。只对明确的读取操作退避重试。启动、关闭或保存 Cookie 发出后遇到断线，结果可能已生效，应先查询当前状态，再决定是否重发。重连以新会话列表为准。

## 独立客户端与巡检

Node 26 示例使用 Node 内置模块，PowerShell 示例支持 Windows PowerShell 5.1 和 PowerShell 7。从 Xiya 的面板复制 Token，通过当前进程环境变量 `XIYA_API_TOKEN` 注入。

```powershell
node tools/local-api/xiya-client.mjs health
node tools/local-api/xiya-client.mjs tools
node tools/local-api/xiya-client.mjs inspect prof-demo 'Dashboard'
.\tools\local-api\Get-XiyaLocalApi.ps1 -Command mcp-tools
.\tools\local-api\Get-XiyaLocalApi.ps1 -Command inspect -ProfileId prof-demo -SuccessTitle Dashboard -ProtectedReportPath '.\inspection.dpapi'
.\tools\local-api\Get-XiyaLocalApi.ps1 -Command read-report -ProtectedReportPath '.\inspection.dpapi'
```

检查现有 `agent` 会话时，只检查环境启动页同源的标签页。结果为 `online`、`needs_login`、`checkpoint`、`restricted` 或 `unknown`。只有匹配选填的成功标题才会报告 `online`，未运行、页面无法读取或证据不足时返回 `unknown`。桌面「登录状态巡检」可在用户发起的任务里打开巡检页，发现登录、检查点或限制提示时保留窗口供人工处理。状态报告只含环境 ID、时间与结论。可选报告文件通过 Windows 当前用户 DPAPI 加密。
