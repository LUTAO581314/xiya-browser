# Linux 与 macOS 桌面端

这两个版本使用独立的桌面安装包，保留 v0.3.3 的团队协议。已有 Team Server v0.7.1 不需要升级。

## Linux x64

面向 Ubuntu 24.04 桌面版。在下载目录中运行以下命令。安装后从应用菜单启动 Xiya Browser，使用普通用户运行。安装包将应用及内核安装到 `/opt/xiya-browser`，并通过 AppArmor 为固定路径下的 Chromium 启用其沙箱需要的用户命名空间。文件选择器使用 Zenity。

```sh
sudo apt install ./Xiya-Browser-0.3.3-linux-x64.deb
```

## macOS Apple Silicon

只面向 ARM64。内置的 Chromium 148 不支持 Intel Mac。打开 DMG，将 Xiya Browser 拖进“应用程序”。当前打包使用本地临时签名，没有 Apple Developer ID 签名或公证，macOS 可能阻止启动。

## 配置和备份

第一次使用时，Linux 将配置保存在 `$XDG_DATA_HOME/xiya-browser/data`，没有设置时使用 `~/.local/share/xiya-browser/data`。macOS 使用 `~/Library/Application Support/XiyaBrowser/data`。如果已有 `~/.xiya-browser/data` 下的旧配置，会继续使用原目录。

关闭应用后备份整个数据目录。配置文件 `state.json` 使用 AES-256-GCM 加密，解密依赖同一目录的 `state.key`。密钥文件仅限当前用户读取，恢复时需保留权限。两份文件同时泄露会暴露配置。配置加密不涵盖浏览器用户目录。Windows DPAPI 配置不能直接复制到这些系统。

升级时请使用对应平台的新包，程序内的 MSI 安装功能仅适用于 Windows。
