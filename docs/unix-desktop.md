# Linux 与 macOS 桌面端

这两个版本使用独立的桌面安装包（当前版本 Xiya Browser **v0.5.4**），强烈建议同步升级 Team Server 至 **v0.8.2**（启用中继网关强鉴权/RBAC、`ws_bin_v2` 有序无损流 `256 帧 / 8 MiB` + 慢消费者 `1013 ordered_stream_slow` 背压保护与 `owner/admin` 专属审计日志）；老服务端 v0.7.1 仅支持既有 PC 反向中继与团队协作；1 路 H.264 建议带宽 ≥2 Mbps，小带宽/慢消费者可一键降级低带宽截图操控；视频/触控使用 `ws_bin_v2` 有序无损通道，`viewer` 只读且 `touch` 返回 `403 REMOTE_ROLE_FORBIDDEN`，`operator` 持 90s TTL 独占锁。

## Linux x64

面向 Ubuntu 24.04 桌面版。在下载目录中运行以下命令。安装后从应用菜单启动 Xiya Browser，使用普通用户运行。安装包将应用及内核安装到 `/opt/xiya-browser`，并通过 AppArmor 为固定路径下的 Chromium 启用其沙箱需要的用户命名空间。文件选择器使用 Zenity。

```sh
sudo apt install ./Xiya-Browser-0.5.4-linux-x64.deb
```

## macOS Apple Silicon

只面向 ARM64。内置的 Chromium 148 不支持 Intel Mac。打开 DMG，将 Xiya Browser 拖进“应用程序”。当前打包使用本地临时签名，没有 Apple Developer ID 签名或公证，macOS 可能阻止启动。首次打开被拦截时，在“应用程序”里右键 Xiya Browser → 打开；若仍不行，执行 `xattr -cr "/Applications/Xiya Browser.app"` 后再启动。每次重新下载安装包后都需要这样放行，直到换成 Developer ID 签名并公证的版本。

### 团队会话与登录态

macOS 上 Chromium 默认把 Cookie 的 `os_crypt` 密钥放在系统 Keychain；本应用继续使用 `--use-mock-keychain` 以支持团队 Cookie 快照。Linux 使用 `--password-store=gnome-libsecret`，并在启动前确保 Chromium 的 Safe Storage 密钥已存入桌面 Secret Service。需要可用的 D-Bus 会话、Secret Service/keyring 与 `secret-tool`（通常由发行版的 `libsecret-tools` 包提供）；缺少服务、无法读取或无法持久化密钥时会明确拒绝启动，不回退到 basic 密码存储。

团队快照只同步运行登录态所需的 Cookies、历史记录、书签、站点存储及其他白名单会话数据；Chromium 的 `Login Data`（已保存密码）和 `Web Data` 不会上传或覆盖接收端本地文件。新快照不携带 Windows `os_crypt` 主密钥；旧快照中的密钥仅用于在内存中转换旧版 Windows Cookie，不会导入或覆盖接收端自己的 `Local State` 密钥。Cookie 数据库由 SQLite online backup 复制到内存后转换，任何未知格式、损坏数据、错误密钥或无法迁移的有效记录都会使整个快照失败，不会以部分成功上传。解包会在内存中重新加密 Cookie 后才写入原子暂存目录。旧 Linux basic-store `v10` Cookie 只用于读取兼容，仍使用固定 `peanuts` 派生密钥，因此不应视为本机安全加密；新 Linux Cookie 使用 Secret Service 的 Safe Storage 密钥（Chromium `v11`）。若 keyring 未解锁或浏览器内核不支持所请求的 libsecret 后端，应先修复系统 keyring，而不要手动改用 basic。

macOS 的 mock keychain 密钥是确定性的，不应视为本机秘密；请依赖磁盘加密与系统账户权限。Linux 不再使用固定口令。升级时，检测到的旧 basic-store `v10` Cookie 会在启动前经内存转换，并通过解包的原子暂存/回滚流程迁移到 Secret Service；未知格式、损坏数据或缺失密钥会中止启动并保留原始文件。迁移前请确保系统 keyring 已解锁且可用。

自 **v0.5.4** 起，团队会话快照写入改用 **`zstd`（level 3）** 压缩，解包自动识别魔数并向下兼容读取旧版 `gzip` 快照。由于旧版桌面端无法解压 `zstd`，在 Windows / macOS / Linux 之间共享快照的团队成员应统一升级至 **v0.5.4+**。

## 配置和备份

第一次使用时，Linux 将配置保存在 `$XDG_DATA_HOME/xiya-browser/data`，没有设置时使用 `~/.local/share/xiya-browser/data`。macOS 使用 `~/Library/Application Support/XiyaBrowser/data`。如果已有 `~/.xiya-browser/data` 下的旧配置，会继续使用原目录。

关闭应用后备份整个数据目录。配置文件 `state.json` 使用 AES-256-GCM 加密，解密依赖同一目录的 `state.key`。密钥文件仅限当前用户读取，恢复时需保留权限。两份文件同时泄露会暴露配置。配置加密不涵盖浏览器用户目录。Windows DPAPI 配置不能直接复制到这些系统。

升级时请使用对应平台的新包。Windows 版提供应用内一键更新，macOS 版可在应用内下载并校验 DMG 后自动替换应用，Linux 版请重新下载安装包。
