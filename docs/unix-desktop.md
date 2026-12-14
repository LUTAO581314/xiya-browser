# Linux 与 macOS 桌面端

这两个版本使用独立的桌面安装包，保留 v0.3.3 的团队协议。已有 Team Server v0.7.1 不需要升级。

## Linux x64

首个测试目标为 Ubuntu 24.04 桌面版。使用普通用户运行，保留整个解压目录，包括程序旁的 `kernel` 文件夹。文件选择器使用 Zenity，打开目录使用 xdg-open。

```sh
sudo apt install libwebkit2gtk-4.1-0 libayatana-appindicator3-1 libxdo3 libnss3 libgbm1 libasound2t64 zenity xdg-utils
tar -xzf Xiya-Browser-0.3.3-linux-x64.tar.gz
cd Xiya-Browser-0.3.3-linux-x64
./xiya-browser
```

## macOS Apple Silicon

只面向 ARM64。内置的 Chromium 148 不支持 Intel Mac。打开 DMG，将 Xiya Browser 拖进“应用程序”。当前打包使用本地临时签名，没有 Apple Developer ID 签名或公证，macOS 可能阻止启动。

## 配置和备份

第一次使用时，Linux 将配置保存在 `$XDG_DATA_HOME/xiya-browser/data`，没有设置时使用 `~/.local/share/xiya-browser/data`。macOS 使用 `~/Library/Application Support/XiyaBrowser/data`。如果已有 `~/.xiya-browser/data` 下的旧配置，会继续使用原目录。

关闭应用后备份整个数据目录。配置文件 `state.json` 使用 AES-256-GCM 加密，解密依赖同一目录的 `state.key`。密钥文件仅限当前用户读取，恢复时需保留权限。两份文件同时泄露会暴露配置。配置加密不涵盖浏览器用户目录。Windows DPAPI 配置不能直接复制到这些系统。

升级时请使用对应平台的新包，程序内的 MSI 安装功能仅适用于 Windows。
