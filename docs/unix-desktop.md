# Linux 与 macOS 桌面端

这两个版本使用独立的桌面安装包，保留 v0.3.5 的团队协议。已有 Team Server v0.7.1 不需要升级。

## Linux x64

面向 Ubuntu 24.04 桌面版。在下载目录中运行以下命令。安装后从应用菜单启动 Xiya Browser，使用普通用户运行。安装包将应用及内核安装到 `/opt/xiya-browser`，并通过 AppArmor 为固定路径下的 Chromium 启用其沙箱需要的用户命名空间。文件选择器使用 Zenity。

```sh
sudo apt install ./Xiya-Browser-0.3.5-linux-x64.deb
```

## macOS Apple Silicon

只面向 ARM64。内置的 Chromium 148 不支持 Intel Mac。打开 DMG，将 Xiya Browser 拖进“应用程序”。当前打包使用本地临时签名，没有 Apple Developer ID 签名或公证，macOS 可能阻止启动。首次打开被拦截时，在“应用程序”里右键 Xiya Browser → 打开；若仍不行，执行 `xattr -cr "/Applications/Xiya Browser.app"` 后再启动。每次重新下载安装包后都需要这样放行，直到换成 Developer ID 签名并公证的版本。

### 团队会话与登录态

macOS 上 Chromium 默认把 Cookie 和保存密码的 os_crypt 密钥放在系统 Keychain（`Chromium Safe Storage`）里，每台 Mac 各自独立生成，无法随团队快照带走，所以成员换一台 Mac 打开共享环境时会被要求重新登录。为此 macOS 版启动内核时固定附加 `--use-mock-keychain`，Linux 固定附加 `--password-store=basic`，让 Chromium 用内置的固定口令派生确定性密钥。

快照打包时还会把能解开的 Cookie 与 `Login Data` 行转换成带 `xiya-portable-v1:` 前缀的明文标记（标记只在端到端加密的快照内部出现），解包时再按接收端系统（Windows 的 DPAPI 主密钥、macOS 的 mock keychain、Linux 的 basic store）重新加密。因此 Windows、macOS、Linux 之间都可以迁移登录态。解不开的旧行会保持原样。

代价是这个确定性密钥不算机密，macOS 与 Linux 本地浏览器环境的 Cookie/密码库静态加密因此弱于系统 Keychain 保护；请依赖磁盘加密与系统账户权限。升级到带此改动的版本后，之前用系统 Keychain / keyring 密钥加密的旧 Cookie 无法解密，需要重新登录一次。

## 配置和备份

第一次使用时，Linux 将配置保存在 `$XDG_DATA_HOME/xiya-browser/data`，没有设置时使用 `~/.local/share/xiya-browser/data`。macOS 使用 `~/Library/Application Support/XiyaBrowser/data`。如果已有 `~/.xiya-browser/data` 下的旧配置，会继续使用原目录。

关闭应用后备份整个数据目录。配置文件 `state.json` 使用 AES-256-GCM 加密，解密依赖同一目录的 `state.key`。密钥文件仅限当前用户读取，恢复时需保留权限。两份文件同时泄露会暴露配置。配置加密不涵盖浏览器用户目录。Windows DPAPI 配置不能直接复制到这些系统。

升级时请使用对应平台的新包。Windows 版提供应用内一键更新，macOS 版可在应用内下载并校验 DMG 后自动替换应用，Linux 版请重新下载安装包。
