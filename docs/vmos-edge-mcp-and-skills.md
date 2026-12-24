# VMOS Edge 原生 MCP SSE 与官方 Skills 轻量复用指南

> Xiya Browser `v0.5.4` 采用**轻量双 MCP 协同架构**：不向桌面端打包重型 LangChain / `better-sqlite3` 依赖，而是让任意 AI Agent / `ai-huoke` 同时连接：
> 1. **Xiya 41 工具 MCP**：负责宿主机管理、建机/克隆/一键新机、透明代理（K30 内置 mihomo TPROXY，每实例独立 FFI mihomo + `transit` 链式 + 真实出网拨测）、PC 指纹浏览器与团队派单。
> 2. **VMOS Edge 每台云机原生 Control MCP SSE**：直接暴露 Android 官方 UI 节点树检查、控件点击/输入、页面观察与自动化原语。

---

## 一、获取单台云手机的官方 MCP SSE 配置

### 方式 1：桌面端一键复制
在 Xiya Browser「**云手机**」页，点击任意运行中云机右侧 `...` → **「复制官方 MCP 配置 (SSE)」**，即可复制兼容 Cursor / Claude Code / Gemini / Antigravity 的 JSON 片段。

### 方式 2：AI Agent 自动发现
调用 Xiya MCP 的 `edge_list_instances` 或 `edge_adb_info` 时，返回 JSON 中已自动附带 `mcpSseUrl` 字段：
- **Bridge / NAT 模式**：`http://{host_ip}:18182/android_api/v2/{db_id}/mcp/sse`
- **Macvlan 模式**：`http://{device_ip}:18185/mcp/sse`

### 客户端配置示例

```json
{
  "mcpServers": {
    "vmos-edge-phone-01": {
      "type": "sse",
      "url": "http://198.51.100.10:18182/android_api/v2/{db_id}/mcp/sse"
    }
  }
}
```

> **安全红线**：`18182` 与 `18185` 端口仅限受信任局域网内访问，严禁直接暴露到公网。远程团队协作请通过 Xiya 反向中继（`/relay/<hostId>/remote`）。团队共享云手机（v0.5.0 新增，v0.5.4 / Team Server v0.8.2 完成强鉴权、RBAC 与背压加固）**最低需 Team Server v0.8.0，强烈建议同步升级到 v0.8.2**：网关层强制 Bearer 鉴权并剥离伪造 `x-xiya-team-*` / `x-xiya-relay-*` 头；成员经 `ws_bin_v2` 有序无损通道（`256` 帧 / `8 MiB` FIFO，慢消费者 `1013 ordered_stream_slow` 关闭）看 H.264 投屏/触控；1 路 H.264 建议带宽 ≥2 Mbps，小带宽可降级截图操控；`viewer` 只读且 `touch`/`input` 返回 `403 REMOTE_ROLE_FORBIDDEN`，非管理员访问 `/shell` 与 `/adb` 返回 `403 REMOTE_ADMIN_REQUIRED`，`operator` 持 90s TTL 独占锁；老 Team Server v0.7.1 会返回 `requires Team Server v0.8.0` 结构化升级提示。

---

## 二、复用 VMOS 官方开源 Skills（MIT）

官方仓库：https://github.com/vmos-dev/vmos-edge-skills

推荐安装以下 3 个最实用的官方 Skill（支持 Claude Code / Codex / Cursor / Gemini CLI / Antigravity）：

```bash
# 查看全部官方 Skill
npx skills add https://github.com/vmos-dev/vmos-edge-skills --list

# 1. 云机 UI 节点树与控件级操控
npx skills add https://github.com/vmos-dev/vmos-edge-skills --skill vmos-edge-control-api

# 2. 容器实例生命周期管理
npx skills add https://github.com/vmos-dev/vmos-edge-skills --skill vmos-edge-container-api

# 3. 编写并静态校验 YAML 自动化 Flow（内置 lint_flow.py）
npx skills add https://github.com/vmos-dev/vmos-edge-skills --skill vmos-edge-flowsmith
```

若需要内置 LangGraph 任务规划与工作流生成，可在独立编排项目（如 `ai-huoke`）中按需安装官方 `@vmosedge/workflow-agent-sdk`（MIT），无需增大 Xiya 桌面端安装包体积。

---

## 三、v0.5.4 安全边界、出口脱敏与参数校验

- **凭据出口脱敏（`K30-SEC-001`）**：`k30_host_overview` 以及全部 K30 Tauri IPC / Local REST API / MCP 出口统一剥离 `adi_pass`、`adiPass`、`s5_text`、`s5Text` 等凭据字段，防止密码泄露给前端或 Agent。
- **参数校验前置（`MCP-ORD-001`）**：`edge_upload_file_batch`（目标路径穿越）、`edge_gps_inject`（经纬度越界 `[-90, 90]` / `[-180, 180]`）、`edge_proxy_get`（非法 `dbId`）均在宿主机存在性检查之前完成本地校验，稳定返回 `INVALID_INPUT`（`download_team_media` 的 `saveAsPath` 穿越在单机/登录态检查前返回 `-32602` + `INVALID_INPUT`）。
- **交互与并发体验（`VIS-01` / Phase 1）**：桌面端云手机列表行右侧 `...` 菜单改为 `createPortal(..., document.body)` + `fixed` 定位与视口翻转，11 项操作（含「复制官方 MCP 配置 (SSE)」）完整可见不被裁切；「批量测出网」队列默认并发度由 `2` 提升至 `5`。

---

## 四、代理是否可用：以真实出网拨测为准

`edge_proxy_get` 返回的 `healthy` 只是 K30 控制面记录（实测 K30 CBS `1.1.9.3.1` 在 SOCKS5/VLESS/Hysteria2 正常出网时仍可能返回 `engineType: 1`、`applied_rev: 0`、`healthy: true`）。判断代理可用**必须**调用 `edge_proxy_probe_egress`：由容器内以 root 身份执行 `curl https://api.ipify.org`（失败回退 `icanhazip.com`），解析 K30 shell 接口同步 stdout（`data.message` 中的 `XIYA_PROBE:<code>:<ip>`）获取真实出口 IP 与退出码，不绑定或暴露任何本机监听端口；只有 `egressOk: true` 且 `exitIp` 合法才算「已通」。`edge_exec_shell` 以 `uid=0(root)` 运行，`adb shell` 为 `uid=2000(shell)`，权限口径不同。
