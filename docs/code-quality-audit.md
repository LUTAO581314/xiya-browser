# Xiya Browser 代码质量审计与门禁基线（v0.5.4）

> 本报告由 `python tools/quality/check_quality.py --report docs/code-quality-audit.md` 生成。
> 指标用于治理趋势与防回退，不等同于完整的安全审计或运行时验证。

## 1. 基线与门禁状态

- 静态门禁：**通过**（0 个阻断项，35 个提示项）
- 生产源码：**189** 个文件、**101,342** 行
- 测试：**494** 个测试用例（Rust 483，Node 11），分布在 11 个独立测试文件（16,086 行）和 51 个含内联测试的 Rust 源文件
- 大型文件：38 个超过建议关注阈值 800 行，其中 14 个登记参考行数；行数仅作治理提示，不阻断正常修复
- 跨文件重复：157 个 8 行重复窗口，覆盖约 1.0% 的规范化生产源码行
- 高风险模式：`.ok()?` 静默丢弃 15 处，`unsafe` 20 处，TODO/FIXME/XXX/HACK 0 处

## 2. 自动检查范围

| 检查 | 位置 | 阻断条件 |
|---|---|---|
| 合并冲突标记 | 全仓库文本文件 | 出现成对冲突块标记；孤立 `=======` 的 Markdown 标题不误报 |
| 大型文件趋势提示 | `tools/quality/baseline.json` | 超过参考行数时仅输出提示，不阻断合并 |
| 静默丢弃防回退 | 生产 Rust 源码 | 任意文件 `.ok()?` 数量超过基线 |
| `unsafe` 防扩散 | 生产 Rust 源码 | 任意文件 `unsafe` 数量超过基线 |
| 未完成标记 | 生产源码 | 出现 TODO/FIXME/HACK/XXX |
| 质量门禁自测 | `tools/quality/test_check_quality.py` | unittest 失败（由 CI 执行） |
| Local API 客户端测试 | `tools/local-api/*.test.mjs` | Node 测试失败（由 CI 执行） |
| 既有构建与测试 | `.github/workflows/ci.yml` | Rust / TypeScript / Vite 检查失败（由 CI 执行） |

## 3. 大型文件清单

| 行数 | 文件 | 参考行数 | 提示 |
|---:|---|---:|---|
| 3036 | `apps/desktop/src-tauri/src/launcher.rs` | 2645 | 高于参考值（提示） |
| 2652 | `apps/team-server/src/relay.rs` | 1794 | 高于参考值（提示） |
| 2487 | `apps/desktop/src-tauri/src/lib.rs` | 2283 | 高于参考值（提示） |
| 2141 | `apps/desktop/src-tauri/src/proxy_bridge.rs` | 1471 | 高于参考值（提示） |
| 1987 | `apps/desktop/src/components/TeamView.tsx` | 2043 | 参考值内 |
| 1972 | `apps/desktop/src/components/ProfileDrawer.tsx` | 1901 | 高于参考值（提示） |
| 1885 | `apps/desktop/src-tauri/src/remote_console/k30_remote.rs` | — | 超软阈值（提示） |
| 1641 | `apps/team-server/src/hub.rs` | 1627 | 高于参考值（提示） |
| 1636 | `apps/desktop/src/components/TeamHubView.tsx` | 1635 | 高于参考值（提示） |
| 1619 | `apps/desktop/src-tauri/src/relay.rs` | 1255 | 高于参考值（提示） |
| 1611 | `apps/desktop/src-tauri/src/k30/stream_bridge.rs` | — | 超软阈值（提示） |
| 1574 | `apps/team-server/src/api.rs` | 1529 | 高于参考值（提示） |
| 1562 | `apps/desktop/src/components/k30/edgeProxyState.ts` | — | 超软阈值（提示） |
| 1547 | `apps/desktop/src/components/ApiView.tsx` | 1498 | 高于参考值（提示） |
| 1491 | `apps/desktop/src-tauri/src/relay_sidecar.rs` | — | 超软阈值（提示） |
| 1435 | `apps/desktop/src-tauri/src/team_hub.rs` | 1288 | 高于参考值（提示） |
| 1428 | `apps/desktop/src-tauri/src/proxy_relay.rs` | — | 超软阈值（提示） |
| 1427 | `apps/desktop/src-tauri/src/k30/commands.rs` | — | 超软阈值（提示） |
| 1325 | `apps/desktop/src-tauri/src/cookie_bot.rs` | 1325 | 参考值 |
| 1306 | `apps/desktop/src/App.tsx` | — | 超软阈值（提示） |
| 1276 | `apps/desktop/src-tauri/src/team_sync/session_pack/portable.rs` | — | 超软阈值（提示） |
| 1242 | `apps/desktop/src-tauri/src/remote_console/screencast.rs` | 1242 | 参考值 |
| 1214 | `apps/desktop/src-tauri/src/team_sync/snapshot.rs` | — | 超软阈值（提示） |
| 1192 | `apps/desktop/src-tauri/src/logging.rs` | — | 超软阈值（提示） |
| 1177 | `apps/desktop/src/components/ProfilesView.tsx` | — | 超软阈值（提示） |

## 4. 复杂度热点（Rust 分支代理指标）

分支代理指标统计 `if`、`match`、`for`、`while`、`loop`、`&&`、`||` 与 `?`，用于排序人工审查优先级。

| 分支代理 | 行数 | 函数 |
|---:|---:|---|
| 75 | 409 | `apps/desktop/src-tauri/src/hygiene.rs:203` `inspect_state_health` |
| 66 | 357 | `apps/desktop/src-tauri/src/team_sync/share.rs:93` `team_share_profiles_in` |
| 64 | 718 | `apps/desktop/src-tauri/src/remote_console/screencast.rs:525` `run_screencast` |
| 62 | 420 | `apps/desktop/src-tauri/src/local_api/k30_mcp.rs:351` `dispatch_edge_tool` |
| 52 | 355 | `apps/desktop/src-tauri/src/local_api/rest.rs:396` `rest` |
| 49 | 330 | `apps/desktop/src-tauri/src/local_api/mcp.rs:203` `mcp_page_tools` |
| 49 | 165 | `apps/desktop/src-tauri/src/team_sync/session_pack.rs:539` `unpack_session_with_mode` |
| 48 | 226 | `apps/desktop/src-tauri/src/proxy_bridge.rs:595` `handle_client_connection` |
| 45 | 179 | `apps/desktop/src-tauri/src/consistency.rs:169` `validate_and_align_profile_with_host` |
| 44 | 134 | `apps/desktop/src-tauri/src/k30/egress.rs:140` `vpn_node_to_proxy_request` |
| 42 | 268 | `apps/desktop/src-tauri/src/launcher.rs:1176` `launch_profile_session` |
| 40 | 180 | `apps/desktop/src-tauri/src/hygiene.rs:613` `clean_state_hygiene` |

| 行数 | 分支代理 | 函数 |
|---:|---:|---|
| 718 | 64 | `apps/desktop/src-tauri/src/remote_console/screencast.rs:525` `run_screencast` |
| 420 | 62 | `apps/desktop/src-tauri/src/local_api/k30_mcp.rs:351` `dispatch_edge_tool` |
| 409 | 75 | `apps/desktop/src-tauri/src/hygiene.rs:203` `inspect_state_health` |
| 357 | 66 | `apps/desktop/src-tauri/src/team_sync/share.rs:93` `team_share_profiles_in` |
| 355 | 52 | `apps/desktop/src-tauri/src/local_api/rest.rs:396` `rest` |
| 330 | 49 | `apps/desktop/src-tauri/src/local_api/mcp.rs:203` `mcp_page_tools` |
| 311 | 32 | `apps/team-server/src/relay.rs:1510` `public_ws` |
| 307 | 0 | `apps/desktop/src-tauri/src/local_api/tools.rs:45` `tools` |
| 268 | 42 | `apps/desktop/src-tauri/src/launcher.rs:1176` `launch_profile_session` |
| 254 | 8 | `apps/desktop/src-tauri/src/lib.rs:1590` `run` |
| 248 | 5 | `apps/desktop/src-tauri/src/proxy_relay.rs:390` `parse_relay_node` |
| 241 | 31 | `apps/desktop/src-tauri/src/local_api/k30_routes.rs:64` `handle_edge_rest` |

## 5. 重复代码热点

下表统计两个文件之间共享的 8 行规范化窗口数量，用于定位优先抽公共模块的候选；协议端/客户端成对实现需先核对协议兼容性再抽取。

| 重复窗口 | 文件 A | 文件 B |
|---:|---|---|
| 33 | `apps/desktop/src-tauri/src/team_hub.rs` | `apps/team-server/src/hub.rs` |
| 31 | `apps/desktop/src/components/k30/devices/EdgeInstanceGrid.tsx` | `apps/desktop/src/components/k30/devices/EdgeInstanceTable.tsx` |
| 14 | `apps/desktop/src-tauri/src/consistency.rs` | `apps/desktop/src-tauri/src/guardrails.rs` |
| 11 | `apps/desktop/src/components/k30/EdgeDevicesView.tsx` | `apps/desktop/src/components/k30/devices/useEdgeProxyActions.ts` |
| 9 | `apps/desktop/src/components/ExtensionsView.tsx` | `apps/desktop/src/components/proxies/ProxyRow.tsx` |
| 8 | `apps/desktop/src/App.tsx` | `apps/desktop/src/hooks/useTeamSync.ts` |
| 8 | `apps/desktop/src-tauri/src/local_api/k30_routes.rs` | `apps/desktop/src-tauri/src/remote_console/k30_remote.rs` |
| 6 | `apps/desktop/src/components/ApiView.tsx` | `apps/desktop/src/utils/alert.ts` |
| 5 | `apps/desktop/src/api/team.ts` | `apps/desktop/src/components/TeamHubView.tsx` |
| 5 | `apps/desktop/src-tauri/src/remote_console/k30_stream_relay.rs` | `apps/team-server/src/relay_edge.rs` |

## 6. 风险模式分布

### `.ok()?` 静默丢弃（生产 Rust）

- `apps/desktop/src-tauri/src/updates.rs`: 3
- `apps/team-server/src/hub.rs`: 3
- `apps/desktop/src-tauri/src/remote_console/auth.rs`: 2
- `apps/desktop/src-tauri/src/session_tabs.rs`: 2
- `apps/desktop/src-tauri/src/team_sync/snapshot.rs`: 2
- `apps/desktop/src-tauri/src/kernel.rs`: 1
- `apps/desktop/src-tauri/src/local_api/rest.rs`: 1
- `apps/desktop/src-tauri/src/remote_console/controller.rs`: 1

### `unsafe`（生产 Rust）

- `apps/desktop/src-tauri/src/remote_console/network.rs`: 9
- `apps/desktop/src-tauri/src/launcher.rs`: 4
- `apps/desktop/src-tauri/src/folder_picker.rs`: 3
- `apps/desktop/src-tauri/src/storage_dpapi.rs`: 3
- `apps/desktop/src-tauri/src/team_sync/session_pack/portable.rs`: 1

## 7. 死代码与测试缺口线索

- 生产源码 TODO/FIXME/HACK/XXX：**0** 处。
- 启发式单引用私有 Rust 函数：**3** 个。
- 启发式单引用导出 TypeScript/JavaScript 符号：**12** 个。
- 该启发式会跳过 `#[cfg(test)]` 模块，但仍可能漏报宏生成或跨平台条件编译符号；最终以 CI 的 Rust 编译告警与人工复核为准。

- Rust: `apps/desktop/src-tauri/src/team_sync/session_pack/portable.rs:364 `secure_store_rejects_unavailable_service``
- Rust: `apps/desktop/src-tauri/src/team_sync/session_pack/portable.rs:375 `secure_store_rejects_failed_key_persistence``
- Rust: `apps/desktop/src-tauri/src/team_sync/session_pack/portable.rs:384 `secure_store_verifies_created_key``
- TS/JS: `apps/desktop/src/api/k30.ts:57 `k30ListImages``
- TS/JS: `apps/desktop/src/api/k30.ts:62 `k30ListAdi``
- TS/JS: `apps/desktop/src/api/k30.ts:207 `k30FetchSubscription``
- TS/JS: `apps/desktop/src/api/k30.ts:225 `k30SaveVpnNodes``
- TS/JS: `apps/desktop/src/api/k30.ts:371 `k30ListStreamSessions``
- TS/JS: `apps/desktop/src/api/profiles.ts:193 `deleteProfile``
- TS/JS: `apps/desktop/src/api/system.ts:72 `listExtensions``
- TS/JS: `apps/desktop/src/api/system.ts:107 `listKernels``
- TS/JS: `apps/desktop/src/api/team.ts:88 `teamSyncPull``
- TS/JS: `apps/desktop/src/components/k30/edgeFormatters.ts:6 `redactProxyDisplay``
- TS/JS: `apps/desktop/src/components/k30/edgeProxyPayload.ts:295 `vpnNodeRawConfig``
- TS/JS: `apps/desktop/src/components/k30/edgeProxyState.ts:1007 `buildK30ProxyRequestFromXiyaProxy``

## 8. 优先整改清单

1. **P0｜数据安全路径**：优先消除恢复、回滚、快照提交路径中的 `.ok()?` 静默丢弃，并补齐失败路径与断电式中断测试。
2. **P0｜状态一致性**：业务判断使用结构化错误/枚举，禁止通过中文提示文案反推锁冲突或操作结果；用户提示必须来自真实执行结果。
3. **P1｜拆分巨型文件**：先处理 `launcher.rs`、`lib.rs`、`TeamView.tsx`、`ProfileDrawer.tsx` 与 Team Server `relay.rs`/`hub.rs`/`api.rs`，每轮只搬一个职责并保持行为不变。
4. **P1｜降低重复**：优先复核 `team_hub.rs` 与 `hub.rs` 的共享协议逻辑，以及 `ExtensionsView.tsx` 与 `ProxiesView.tsx` 的列表/状态 UI 重复。
5. **P1｜复杂度热点**：对 `inspect_state_health`、`mcp_page_tools`、`rest`、`handle_client_connection`、`build_launch_args_with_geo` 按阶段拆分，并为每个阶段补表驱动测试。
6. **P2｜持续门禁**：文件行数只作为治理提示，不因正常修复增加行数而阻断合并；`.ok()?`、`unsafe`、TODO 风险基线不得无故放宽，确需调整时须在 PR 说明原因、影响范围与回收计划。

## 9. 门禁与基线维护

```bash
python tools/quality/check_quality.py
python tools/quality/check_quality.py --report docs/code-quality-audit.md
node --test tools/local-api/xiya-client.test.mjs tools/local-api/xiya-agent-sdk.test.mjs
```

CI 在 `.github/workflows/ci.yml` 的 `quality-gate` 任务中执行静态门禁和 Local API 测试；现有 Rust、TypeScript、Vite 与 Unix 打包检查继续由原工作流负责。

## 提示项

- apps/desktop/src/App.tsx: 1306 lines is above advisory review threshold 1200 (non-blocking)
- apps/desktop/src/components/ApiView.tsx: 1547 lines is above advisory reference 1498 (non-blocking); review whether a focused extraction is warranted
- apps/desktop/src/components/k30/EdgeProxyModal.tsx: 1123 lines exceeds advisory soft limit 800; consider a focused module split when touching this file
- apps/desktop/src/components/k30/edgeProxyState.ts: 1562 lines is above advisory review threshold 1200 (non-blocking)
- apps/desktop/src/components/k30/EdgeScreenPlayer.tsx: 1166 lines exceeds advisory soft limit 800; consider a focused module split when touching this file
- apps/desktop/src/components/NewProfileModal.tsx: 879 lines exceeds advisory soft limit 800; consider a focused module split when touching this file
- apps/desktop/src/components/ProfileDrawer.tsx: 1972 lines is above advisory reference 1901 (non-blocking); review whether a focused extraction is warranted
- apps/desktop/src/components/ProfilesView.tsx: 1177 lines exceeds advisory soft limit 800; consider a focused module split when touching this file
- apps/desktop/src/components/TeamHubView.tsx: 1636 lines is above advisory reference 1635 (non-blocking); review whether a focused extraction is warranted
- apps/desktop/src-tauri/src/hygiene.rs: 1004 lines exceeds advisory soft limit 800; consider a focused module split when touching this file
- apps/desktop/src-tauri/src/k30/commands.rs: 1427 lines is above advisory review threshold 1200 (non-blocking)
- apps/desktop/src-tauri/src/k30/stream_bridge.rs: 1611 lines is above advisory review threshold 1200 (non-blocking)
- apps/desktop/src-tauri/src/k30/vpn.rs: 884 lines exceeds advisory soft limit 800; consider a focused module split when touching this file
- apps/desktop/src-tauri/src/kernel.rs: 980 lines exceeds advisory soft limit 800; consider a focused module split when touching this file
- apps/desktop/src-tauri/src/launcher.rs: 3036 lines is above advisory reference 2645 (non-blocking); review whether a focused extraction is warranted
- apps/desktop/src-tauri/src/lib.rs: 2487 lines is above advisory reference 2283 (non-blocking); review whether a focused extraction is warranted
- apps/desktop/src-tauri/src/local_api/k30_mcp.rs: 889 lines exceeds advisory soft limit 800; consider a focused module split when touching this file
- apps/desktop/src-tauri/src/local_api/mcp.rs: 863 lines exceeds advisory soft limit 800; consider a focused module split when touching this file
- apps/desktop/src-tauri/src/logging.rs: 1192 lines exceeds advisory soft limit 800; consider a focused module split when touching this file
- apps/desktop/src-tauri/src/proxy_bridge.rs: 2141 lines is above advisory reference 1471 (non-blocking); review whether a focused extraction is warranted
- apps/desktop/src-tauri/src/proxy_relay.rs: 1428 lines is above advisory review threshold 1200 (non-blocking)
- apps/desktop/src-tauri/src/relay.rs: 1619 lines is above advisory reference 1255 (non-blocking); review whether a focused extraction is warranted
- apps/desktop/src-tauri/src/relay_sidecar.rs: 1491 lines is above advisory review threshold 1200 (non-blocking)
- apps/desktop/src-tauri/src/remote_console/http_api.rs: 954 lines exceeds advisory soft limit 800; consider a focused module split when touching this file
- apps/desktop/src-tauri/src/remote_console/k30_remote.rs: 1885 lines is above advisory review threshold 1200 (non-blocking)
- apps/desktop/src-tauri/src/session_lifecycle.rs: 1000 lines exceeds advisory soft limit 800; consider a focused module split when touching this file
- apps/desktop/src-tauri/src/team_hub.rs: 1435 lines is above advisory reference 1288 (non-blocking); review whether a focused extraction is warranted
- apps/desktop/src-tauri/src/team_resources.rs: 1155 lines exceeds advisory soft limit 800; consider a focused module split when touching this file
- apps/desktop/src-tauri/src/team_sync/session_pack/portable.rs: 1276 lines is above advisory review threshold 1200 (non-blocking)
- apps/desktop/src-tauri/src/team_sync/session_pack.rs: 959 lines exceeds advisory soft limit 800; consider a focused module split when touching this file
- apps/desktop/src-tauri/src/team_sync/snapshot.rs: 1214 lines is above advisory review threshold 1200 (non-blocking)
- apps/team-server/src/api.rs: 1574 lines is above advisory reference 1529 (non-blocking); review whether a focused extraction is warranted
- apps/team-server/src/hub.rs: 1641 lines is above advisory reference 1627 (non-blocking); review whether a focused extraction is warranted
- apps/team-server/src/relay.rs: 2652 lines is above advisory reference 1794 (non-blocking); review whether a focused extraction is warranted
- tools/local-api/xiya-agent-sdk.mjs: 1155 lines exceeds advisory soft limit 800; consider a focused module split when touching this file
