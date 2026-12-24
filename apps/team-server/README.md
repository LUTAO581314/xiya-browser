# xiya-team-server

自托管团队协作服务端（Rust + Axum + 内嵌 SQLite），作为「希雅」桌面端的可选同步后端。
服务端只存储客户端的**密文**，不持有 Team Vault Key，因此无法解读团队保险库内容。

- 许可证：AGPL-3.0
- 版本：0.8.2
- 默认监听：`0.0.0.0:18900`
- 数据目录：`./team-data`（`team.db` + `blobs/`）

## 构建与运行

```bash
cd apps/team-server
cargo run
# 或者
cargo build --release
./target/release/xiya-team-server
```

首次启动后需要先调用 bootstrap 创建首个 `owner`：

```bash
curl -s http://127.0.0.1:18900/api/v1/auth/bootstrap \
  -H 'content-type: application/json' \
  -d '{"username":"admin","password":"change-me-please"}'
```

返回的 `token` 后续通过 `Authorization: Bearer <token>` 传递。

## 环境变量

| 变量 | 默认值 | 说明 |
| --- | --- | --- |
| `XIYA_TEAM_BIND` | `0.0.0.0:18900` | 监听地址 |
| `XIYA_TEAM_DATA_DIR` | `./team-data` | 数据目录（SQLite 与快照） |
| `XIYA_LOCK_TTL_SECS` | `90` | 独占锁租约时长（秒） |
| `XIYA_MAX_SNAPSHOT_MB` | `50` | 单个密文快照大小上限（MiB） |

## 角色与可见性

角色：`owner` > `admin` > `operator` > `viewer`。

- `owner` / `admin`：可见全部档案，可管理成员与档案，可上传扩展、删除/取消共享团队资产。
- `operator`：`allowedGroups` 为空时无任何分组；包含 `"*"` 时可见全部；否则仅可见
  `group` 在 `allowedGroups` 中的档案。可持锁上传/下载快照，可在授权分组内创建并更新**自己创建**
  的环境与 profile/proxy 资源（`created_by == user.id`，新建时服务端写入 `created_by`）；
  不能覆盖他人或管理员创建的环境/资源、不能上传扩展、不能删除资源或管理成员。
- `viewer`：与 operator 相同的分组可见性，但只读，且不能申请独占锁、读写快照或上传任何资源。

## HTTP API

统一错误响应：

```json
{ "error": { "code": "lock_conflict", "message": "档案正被其他设备锁定" } }
```

`lock_conflict` 额外带 `holder` 与 `remainingSeconds`，乐观锁冲突额外带 `currentRevision`。

| 方法 | 路径 | 权限 | 说明 |
| --- | --- | --- | --- |
| GET | `/health` | 公开 | 版本与是否已初始化 |
| POST | `/api/v1/auth/bootstrap` | 公开 | 创建首个 owner（仅用户表为空时） |
| POST | `/api/v1/auth/login` | 公开 | 登录，返回 7 天有效的会话 token |
| POST | `/api/v1/auth/logout` | 已认证 | 吊销当前 token |
| GET | `/api/v1/auth/me` | 已认证 | 当前成员 |
| GET | `/api/v1/members` | owner/admin | 成员列表 |
| POST | `/api/v1/members` | owner/admin | 创建成员 |
| PATCH | `/api/v1/members/:id` | owner/admin | 修改角色/分组/停用/密码 |
| GET | `/api/v1/locks` | 已认证 | 当前活跃租约（按分组过滤） |
| POST | `/api/v1/profiles/:id/lock` | operator+ | 申请/续租独占锁 |
| POST | `/api/v1/profiles/:id/lock/heartbeat` | 持锁者 | 心跳续租 |
| DELETE | `/api/v1/profiles/:id/lock` | 持锁者；owner/admin 可 `?force=true` | 释放/强制释放锁 |
| GET | `/api/v1/sync/profiles` | 已认证 | 档案元数据列表（按分组过滤） |
| GET | `/api/v1/sync/resources` | 已认证 | 团队资源目录（按分组过滤） |
| PUT | `/api/v1/sync/resources/:kind/:id` | owner/admin；profile/proxy 允许 operator 自有资源 | 发布加密资源；`extension` 仅 owner/admin |
| GET | `/api/v1/sync/resources/:kind/:id` | 已认证（分组可见） | 下载加密资源 |
| DELETE | `/api/v1/sync/resources/:kind/:id` | owner/admin | 删除团队资源 |
| PUT | `/api/v1/sync/profiles/:id` | owner/admin；operator 仅授权分组内自己创建的环境 | 乐观锁创建/更新档案元数据；越权返回 `403 profile_not_owned` |
| DELETE | `/api/v1/sync/profiles/:id` | owner/admin | 删除档案与快照 |
| GET | `/api/v1/sync/profiles/:id/snapshot` | operator+ | 下载密文快照 |
| PUT | `/api/v1/sync/profiles/:id/snapshot?expectedRevision=N&leaseId=...` | 持锁者 | 上传密文快照 |
| GET | `/api/v1/audit-logs?action=&targetId=&limit=` | owner/admin | 团队审计日志（非管理员返回 `403`） |
| ANY | `/relay/:host_id/remote/*` 与 `/relay/:host_id/remote/ws/*` | 已认证 + RBAC | 强制 Bearer 鉴权（仅 `GET`/`HEAD` `/remote` 与 `/remote/` 登录页公开），剥离外部伪造 `x-xiya-team-*` / `x-xiya-relay-*` 头并注入可信身份上下文；`viewer` 禁止写操作与 `touch`/`input`，非管理员禁止 `/shell` 与 `/adb`，跨组/未共享宿主返回 `403` |

所有时间字段为 RFC3339 UTC 毫秒精度字符串（如 `2026-01-01T00:00:00.000Z`），JSON 字段均为 camelCase。

### 同步流程示例

```bash
# 1. 申请独占锁
curl -s -X POST http://127.0.0.1:18900/api/v1/profiles/<profile-id>/lock \
  -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -d '{"deviceName":"macbook"}'
# → {"leaseId":"...","expiresAt":"...","...":...}

# 2. 上传密文快照（body 为原始字节，不是 JSON）
curl -s -X PUT "http://127.0.0.1:18900/api/v1/sync/profiles/<profile-id>/snapshot?expectedRevision=0&leaseId=<lease-id>" \
  -H "authorization: Bearer $TOKEN" \
  --data-binary @vault.bin
# → {"profileId":"...","snapshotRevision":1,"snapshotSize":123,"sha256":"...","updatedAt":"..."}

# 3. 下载快照
curl -s http://127.0.0.1:18900/api/v1/sync/profiles/<profile-id>/snapshot \
  -H "authorization: Bearer $TOKEN" -o vault.bin
# 响应头带 x-snapshot-revision 与 x-snapshot-sha256
```

`expectedRevision` 在快照上传接口中指的是**快照版本号**（初始 0），与档案元数据的
`revision` 相互独立。上传时服务端先写临时文件再原子 rename 到 `blobs/<profile-id>.bin`，
并更新 sha256、大小与版本号。

## 零知识边界

- 服务端不接收、不推导、不存储 Team Vault Key。
- `encryptedMetadata` 与快照 body 是客户端密文，服务端仅作为不透明数据落库/落盘。
- 密码使用 Argon2id 加盐哈希；会话只存 `sha256(token)`，不存原始 token。
- 日志、审计 detail 与错误响应中不包含密文、密码或会话 token。

## Docker

```bash
cd apps/team-server
docker build -t xiya-team-server .
docker run -d --name xiya-team \
  -p 18900:18900 \
  -v xiya-team-data:/data \
  xiya-team-server
```

镜像以非 root 用户 `xiya` 运行，数据卷挂载在 `/data`。

## 测试

```bash
cargo test
```

集成测试会为每个用例创建独立的 `TempDir` 与 SQLite 数据库，在
`127.0.0.1:0` 上启动真实 Axum 服务并通过 `reqwest` 走真实 HTTP。
覆盖 bootstrap/登录/RBAC/独占锁与 TTL/乐观锁/密文快照往返/审计日志等场景。
