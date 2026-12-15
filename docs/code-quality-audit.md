# Xiya Browser 代码质量审计与门禁基线（v0.3.6）

> 本报告由 `python tools/quality/check_quality.py --report docs/code-quality-audit.md` 生成。
> 指标用于治理趋势与防回退，不等同于完整的安全审计或运行时验证。

## 1. 基线与门禁状态

- 静态门禁：**通过**（0 个阻断项，12 个提示项）
- 生产源码：**109** 个文件、**60,870** 行
- 测试：**265** 个测试用例（Rust 254，Node 11），分布在 9 个独立测试文件（9,261 行）和 32 个含内联测试的 Rust 源文件
- 大型文件：26 个超过建议关注阈值 800 行，其中 14 个登记参考行数；行数仅作治理提示，不阻断正常修复
- 跨文件重复：101 个 8 行重复窗口，覆盖约 1.1% 的规范化生产源码行
- 高风险模式：`.ok()?` 静默丢弃 28 处，`unsafe` 19 处，TODO/FIXME/XXX/HACK 0 处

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
| 2645 | `apps/desktop/src-tauri/src/launcher.rs` | 2645 | 参考值 |
| 2283 | `apps/desktop/src-tauri/src/lib.rs` | 2283 | 参考值 |
| 2043 | `apps/desktop/src/components/TeamView.tsx` | 2043 | 参考值 |
| 1901 | `apps/desktop/src/components/ProfileDrawer.tsx` | 1901 | 参考值 |
| 1794 | `apps/team-server/src/relay.rs` | 1794 | 参考值 |
| 1635 | `apps/desktop/src/components/TeamHubView.tsx` | 1635 | 参考值 |
| 1627 | `apps/team-server/src/hub.rs` | 1627 | 参考值 |
| 1529 | `apps/team-server/src/api.rs` | 1529 | 参考值 |
| 1498 | `apps/desktop/src/components/ApiView.tsx` | 1498 | 参考值 |
| 1471 | `apps/desktop/src-tauri/src/proxy_bridge.rs` | 1471 | 参考值 |
| 1325 | `apps/desktop/src-tauri/src/cookie_bot.rs` | 1325 | 参考值 |
| 1288 | `apps/desktop/src-tauri/src/team_hub.rs` | 1288 | 参考值 |
| 1255 | `apps/desktop/src-tauri/src/relay.rs` | 1255 | 参考值 |
| 1242 | `apps/desktop/src-tauri/src/remote_console/screencast.rs` | 1242 | 参考值 |
| 1192 | `apps/desktop/src/components/ProxiesView.tsx` | — | 超软阈值（提示） |
| 1185 | `apps/desktop/src/App.tsx` | — | 超软阈值（提示） |
| 1155 | `tools/local-api/xiya-agent-sdk.mjs` | — | 超软阈值（提示） |
| 1094 | `apps/desktop/src-tauri/src/team_resources.rs` | — | 超软阈值（提示） |
| 1028 | `apps/desktop/src/components/ProfilesView.tsx` | — | 超软阈值（提示） |
| 1004 | `apps/desktop/src-tauri/src/hygiene.rs` | — | 超软阈值（提示） |
| 997 | `apps/desktop/src/api.ts` | — | 超软阈值（提示） |
| 963 | `apps/desktop/src-tauri/src/session_lifecycle.rs` | — | 超软阈值（提示） |
| 945 | `apps/desktop/src-tauri/src/team_sync/session_pack.rs` | — | 超软阈值（提示） |
| 927 | `apps/desktop/src-tauri/src/remote_console/http_api.rs` | — | 超软阈值（提示） |
| 879 | `apps/desktop/src/components/NewProfileModal.tsx` | — | 超软阈值（提示） |

## 4. 复杂度热点（Rust 分支代理指标）

分支代理指标统计 `if`、`match`、`for`、`while`、`loop`、`&&`、`||` 与 `?`，用于排序人工审查优先级。

| 分支代理 | 行数 | 函数 |
|---:|---:|---|
| 75 | 409 | `apps/desktop/src-tauri/src/hygiene.rs:203` `inspect_state_health` |
| 64 | 718 | `apps/desktop/src-tauri/src/remote_console/screencast.rs:525` `run_screencast` |
| 53 | 339 | `apps/desktop/src-tauri/src/local_api/mcp.rs:207` `mcp_page_tools` |
| 50 | 341 | `apps/desktop/src-tauri/src/local_api/rest.rs:368` `rest` |
| 45 | 210 | `apps/desktop/src-tauri/src/proxy_bridge.rs:539` `handle_client_connection` |
| 45 | 179 | `apps/desktop/src-tauri/src/consistency.rs:169` `validate_and_align_profile_with_host` |
| 40 | 180 | `apps/desktop/src-tauri/src/hygiene.rs:613` `clean_state_hygiene` |
| 39 | 222 | `apps/desktop/src-tauri/src/team_sync/share.rs:92` `team_share_profiles_in` |
| 39 | 161 | `apps/team-server/src/hub.rs:797` `create_post` |
| 37 | 126 | `apps/desktop/src-tauri/src/team_sync/session_pack.rs:603` `unpack_session_with` |
| 34 | 161 | `apps/desktop/src-tauri/src/team_hub.rs:696` `download_media_to_path` |
| 34 | 143 | `apps/team-server/src/api.rs:1173` `upload_snapshot` |

| 行数 | 分支代理 | 函数 |
|---:|---:|---|
| 718 | 64 | `apps/desktop/src-tauri/src/remote_console/screencast.rs:525` `run_screencast` |
| 409 | 75 | `apps/desktop/src-tauri/src/hygiene.rs:203` `inspect_state_health` |
| 341 | 50 | `apps/desktop/src-tauri/src/local_api/rest.rs:368` `rest` |
| 339 | 53 | `apps/desktop/src-tauri/src/local_api/mcp.rs:207` `mcp_page_tools` |
| 307 | 0 | `apps/desktop/src-tauri/src/local_api/tools.rs:45` `tools` |
| 222 | 39 | `apps/desktop/src-tauri/src/team_sync/share.rs:92` `team_share_profiles_in` |
| 210 | 45 | `apps/desktop/src-tauri/src/proxy_bridge.rs:539` `handle_client_connection` |
| 207 | 30 | `apps/desktop/src-tauri/src/launcher.rs:990` `launch_profile_session` |
| 207 | 33 | `apps/desktop/src-tauri/src/local_api/mcp.rs:547` `mcp_hub_tools` |
| 199 | 11 | `apps/desktop/src-tauri/src/cdp/human.rs:286` `human_type_in_session` |
| 188 | 8 | `apps/desktop/src-tauri/src/lib.rs:1457` `run` |
| 188 | 16 | `apps/team-server/src/relay.rs:335` `host_connection` |

## 5. 重复代码热点

下表统计两个文件之间共享的 8 行规范化窗口数量，用于定位优先抽公共模块的候选；协议端/客户端成对实现需先核对协议兼容性再抽取。

| 重复窗口 | 文件 A | 文件 B |
|---:|---|---|
| 33 | `apps/desktop/src-tauri/src/team_hub.rs` | `apps/team-server/src/hub.rs` |
| 19 | `apps/desktop/src/components/ExtensionsView.tsx` | `apps/desktop/src/components/ProxiesView.tsx` |
| 14 | `apps/desktop/src-tauri/src/consistency.rs` | `apps/desktop/src-tauri/src/guardrails.rs` |
| 8 | `apps/desktop/src/App.tsx` | `apps/desktop/src/hooks/useTeamSync.ts` |
| 6 | `apps/desktop/src/components/ApiView.tsx` | `apps/desktop/src/utils/alert.ts` |
| 5 | `apps/desktop/src/api.ts` | `apps/desktop/src/components/TeamHubView.tsx` |
| 4 | `apps/desktop/src/components/NewProfileModal.tsx` | `apps/desktop/src/components/ProfileDrawer.tsx` |
| 4 | `apps/desktop/src-tauri/src/consistency.rs` | `apps/desktop/src-tauri/src/hygiene.rs` |
| 4 | `apps/desktop/src-tauri/src/guardrails.rs` | `apps/desktop/src-tauri/src/hygiene.rs` |
| 2 | `apps/desktop/src/api.ts` | `apps/desktop/src/utils/fingerprintOptions.ts` |

## 6. 风险模式分布

### `.ok()?` 静默丢弃（生产 Rust）

- `apps/desktop/src-tauri/src/team_sync/session_pack.rs`: 4
- `apps/desktop/src-tauri/src/cdp/cookies.rs`: 3
- `apps/desktop/src-tauri/src/relay.rs`: 3
- `apps/desktop/src-tauri/src/remote_console/http_api.rs`: 3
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

## 7. 死代码与测试缺口线索

- 生产源码 TODO/FIXME/HACK/XXX：**0** 处。
- 启发式单引用私有 Rust 函数：**0** 个。
- 启发式单引用导出 TypeScript/JavaScript 符号：**0** 个。
- 该启发式会跳过 `#[cfg(test)]` 模块，但仍可能漏报宏生成或跨平台条件编译符号；最终以 CI 的 Rust 编译告警与人工复核为准。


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

- apps/desktop/src/api.ts: 997 lines exceeds advisory soft limit 800; consider a focused module split when touching this file
- apps/desktop/src/App.tsx: 1185 lines exceeds advisory soft limit 800; consider a focused module split when touching this file
- apps/desktop/src/components/NewProfileModal.tsx: 879 lines exceeds advisory soft limit 800; consider a focused module split when touching this file
- apps/desktop/src/components/ProfilesView.tsx: 1028 lines exceeds advisory soft limit 800; consider a focused module split when touching this file
- apps/desktop/src/components/ProxiesView.tsx: 1192 lines exceeds advisory soft limit 800; consider a focused module split when touching this file
- apps/desktop/src-tauri/src/hygiene.rs: 1004 lines exceeds advisory soft limit 800; consider a focused module split when touching this file
- apps/desktop/src-tauri/src/local_api/mcp.rs: 855 lines exceeds advisory soft limit 800; consider a focused module split when touching this file
- apps/desktop/src-tauri/src/remote_console/http_api.rs: 927 lines exceeds advisory soft limit 800; consider a focused module split when touching this file
- apps/desktop/src-tauri/src/session_lifecycle.rs: 963 lines exceeds advisory soft limit 800; consider a focused module split when touching this file
- apps/desktop/src-tauri/src/team_resources.rs: 1094 lines exceeds advisory soft limit 800; consider a focused module split when touching this file
- apps/desktop/src-tauri/src/team_sync/session_pack.rs: 945 lines exceeds advisory soft limit 800; consider a focused module split when touching this file
- tools/local-api/xiya-agent-sdk.mjs: 1155 lines exceeds advisory soft limit 800; consider a focused module split when touching this file
