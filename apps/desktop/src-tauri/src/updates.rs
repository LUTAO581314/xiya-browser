use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use reqwest::{Client, Url};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{ipc::Channel, AppHandle, State};
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex;

use crate::AppContext;

const RELEASE_PAGE: &str = "https://github.com/LUTAO581314/xiya-browser/releases";
const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/LUTAO581314/xiya-browser/releases/latest";
const MAX_INSTALLER_SIZE: u64 = 1024 * 1024 * 1024;
static INSTALL_IN_PROGRESS: Mutex<()> = Mutex::const_new(());

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<ReleaseAsset>,
}

#[derive(Deserialize)]
struct ReleaseAsset {
    name: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    size: u64,
    digest: Option<String>,
    browser_download_url: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AppUpdateStatus {
    current_version: String,
    latest_version: String,
    update_available: bool,
    has_platform_installer: bool,
    can_install_update: bool,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdateDownloadProgress {
    downloaded: u64,
    total: u64,
}

struct Installer {
    file_name: String,
    url: Url,
    size: u64,
    sha256: [u8; 32],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InstallerKind {
    WindowsMsi,
    MacosDmg,
}

fn host_installer_kind() -> Option<InstallerKind> {
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        Some(InstallerKind::WindowsMsi)
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        Some(InstallerKind::MacosDmg)
    }
    #[cfg(not(any(
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "macos", target_arch = "aarch64")
    )))]
    {
        None
    }
}

fn stable_version(raw: &str) -> Result<Version, String> {
    Version::parse(raw)
        .ok()
        .filter(|version| version.pre.is_empty())
        .ok_or_else(|| "正式版本号格式无效".to_string())
}

fn release_version(release: &Release) -> Result<Version, String> {
    if release.draft || release.prerelease {
        return Err("官方发布页暂未返回正式版本".to_string());
    }
    let tag = release
        .tag_name
        .strip_prefix('v')
        .ok_or_else(|| "官方发布标签缺少版本号".to_string())?;
    stable_version(tag)
}

fn installer_name_for(version: &Version, kind: InstallerKind) -> String {
    match kind {
        InstallerKind::WindowsMsi => format!("Xiya-Browser-{version}-windows-x64.msi"),
        InstallerKind::MacosDmg => format!("Xiya-Browser-{version}-macos-arm64.dmg"),
    }
}

fn verified_installer_for(
    release: &Release,
    version: &Version,
    kind: InstallerKind,
) -> Option<Installer> {
    let file_name = installer_name_for(version, kind);
    let asset = release
        .assets
        .iter()
        .find(|asset| asset.name == file_name)?;
    if asset.state != "uploaded" || !(1..=MAX_INSTALLER_SIZE).contains(&asset.size) {
        return None;
    }
    let url = Url::parse(&format!(
        "{RELEASE_PAGE}/download/{}/{file_name}",
        release.tag_name
    ))
    .ok()?;
    if Url::parse(asset.browser_download_url.as_deref()?).ok()? != url {
        return None;
    }
    let mut sha256 = [0; 32];
    hex::decode_to_slice(
        asset.digest.as_deref()?.strip_prefix("sha256:")?,
        &mut sha256,
    )
    .ok()?;
    Some(Installer {
        file_name,
        url,
        size: asset.size,
        sha256,
    })
}

fn release_status(current: &Version, release: Release) -> Result<AppUpdateStatus, String> {
    let latest = release_version(&release)?;
    let host_kind = host_installer_kind();
    let update_available = latest.cmp_precedence(current).is_gt();
    let has_platform_installer = host_kind.is_some_and(|kind| {
        let expected = installer_name_for(&latest, kind);
        release.assets.iter().any(|asset| asset.name == expected)
    });
    Ok(AppUpdateStatus {
        current_version: current.to_string(),
        latest_version: latest.to_string(),
        update_available,
        has_platform_installer,
        can_install_update: update_available
            && host_kind.is_some_and(|kind| verified_installer_for(&release, &latest, kind).is_some()),
    })
}

fn release_url(version: Option<&str>) -> Result<String, String> {
    match version {
        Some(version) => Ok(format!("{RELEASE_PAGE}/tag/v{}", stable_version(version)?)),
        None => Ok(format!("{RELEASE_PAGE}/latest")),
    }
}

#[tauri::command]
pub(crate) fn get_app_version(app: AppHandle) -> String {
    app.package_info().version.to_string()
}

#[tauri::command]
pub(crate) async fn check_app_update(app: AppHandle) -> Result<AppUpdateStatus, String> {
    let current = &app.package_info().version;
    let result = release_status(current, fetch_latest_release(current).await?);
    match &result {
        Ok(status) => crate::logging::info(
            "updates",
            "check_update",
            serde_json::json!({
                "current": status.current_version,
                "latest": status.latest_version,
                "updateAvailable": status.update_available,
            }),
        ),
        Err(error) => crate::logging::warn(
            "updates",
            "check_update_failed",
            serde_json::json!({"error": crate::logging::redact_text(error)}),
        ),
    }
    result
}

fn github_https(url: &Url, allowed_hosts: &[&str]) -> bool {
    url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && url.username().is_empty()
        && url.password().is_none()
        && url
            .host_str()
            .is_some_and(|host| allowed_hosts.contains(&host))
}

fn github_client(
    current: &Version,
    timeout: Duration,
    allowed_hosts: &'static [&'static str],
) -> Result<Client, String> {
    Client::builder()
        .user_agent(format!("Xiya-Browser/{current}"))
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() < 5 && github_https(attempt.url(), allowed_hosts) {
                attempt.follow()
            } else {
                attempt.error("更新地址重定向到了非官方站点或次数超限")
            }
        }))
        .connect_timeout(Duration::from_secs(8))
        .timeout(timeout)
        .build()
        .map_err(|error| format!("无法初始化更新请求：{error}"))
}

async fn fetch_latest_release(current: &Version) -> Result<Release, String> {
    let client = github_client(current, Duration::from_secs(8), &["api.github.com"])?;
    let response = client
        .get(LATEST_RELEASE_API)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .map_err(|error| format!("无法连接 GitHub 发布服务：{error}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "GitHub 未返回可用版本（HTTP {}），可打开官方发布页查看。",
            response.status().as_u16()
        ));
    }
    response
        .json::<Release>()
        .await
        .map_err(|_| "无法读取 GitHub 发布信息".to_string())
}

struct DownloadedInstaller {
    path: PathBuf,
    dir: PathBuf,
}

impl DownloadedInstaller {
    fn new(file_name: &str) -> Result<Self, String> {
        let dir = std::env::temp_dir().join(format!("xiya-update-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).map_err(|error| format!("无法创建更新目录：{error}"))?;
        Ok(Self {
            path: dir.join(file_name),
            dir,
        })
    }
}

impl Drop for DownloadedInstaller {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_dir(&self.dir);
    }
}

/// 清理上次更新中断或安装程序退出前遗留的临时目录（仅删除超过 2 小时的 `xiya-update-*`）。
pub(crate) fn cleanup_stale_temp_installers() {
    let temp_root = std::env::temp_dir();
    let Ok(entries) = std::fs::read_dir(&temp_root) else {
        return;
    };
    let now = std::time::SystemTime::now();
    let max_age = Duration::from_secs(2 * 60 * 60);
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with("xiya-update-") {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        let is_stale = meta
            .modified()
            .ok()
            .and_then(|mtime| now.duration_since(mtime).ok())
            .is_some_and(|age| age > max_age);
        if is_stale {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

fn verify_download(installer: &Installer, size: u64, sha256: &[u8]) -> Result<(), String> {
    if size != installer.size {
        return Err("更新安装包大小与 GitHub 发布信息不符".into());
    }
    if sha256 != installer.sha256.as_slice() {
        return Err("更新安装包的 SHA-256 校验失败".into());
    }
    Ok(())
}

async fn download_installer(
    current: &Version,
    installer: &Installer,
    progress: impl Fn(UpdateDownloadProgress),
) -> Result<DownloadedInstaller, String> {
    let client = github_client(
        current,
        Duration::from_secs(20 * 60),
        &[
            "github.com",
            "release-assets.githubusercontent.com",
            "objects.githubusercontent.com",
        ],
    )?;
    // A reqwest error can contain the CDN's temporary signed URL.
    let mut response = client
        .get(installer.url.clone())
        .send()
        .await
        .map_err(|_| "无法从 GitHub 下载更新，可重试或打开官方发布页")?;
    if !response.status().is_success() {
        return Err(format!(
            "GitHub 安装包下载失败（HTTP {}）",
            response.status().as_u16()
        ));
    }
    if response
        .content_length()
        .is_some_and(|length| length != installer.size)
    {
        return Err("GitHub 返回的安装包大小不符".into());
    }
    let download = DownloadedInstaller::new(&installer.file_name)?;
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&download.path)
        .await
        .map_err(|error| format!("无法创建更新安装包：{error}"))?;
    let mut downloaded = 0;
    let mut hash = Sha256::new();
    let mut percent = 0;
    progress(UpdateDownloadProgress {
        downloaded,
        total: installer.size,
    });
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "更新下载中断，可重新尝试")?
    {
        downloaded += chunk.len() as u64;
        if downloaded > installer.size {
            return Err("安装包下载内容超过预期大小".into());
        }
        hash.update(&chunk);
        file.write_all(&chunk)
            .await
            .map_err(|error| format!("无法保存更新安装包：{error}"))?;
        let next = downloaded * 100 / installer.size;
        if next > percent {
            percent = next;
            progress(UpdateDownloadProgress {
                downloaded,
                total: installer.size,
            });
        }
    }
    file.flush()
        .await
        .map_err(|error| format!("保存更新安装包失败：{error}"))?;
    verify_download(installer, downloaded, &hash.finalize())?;
    Ok(download)
}

async fn ensure_no_running_profiles(ctx: &AppContext) -> Result<(), String> {
    if crate::launcher::list_running_sessions(&ctx.sessions)
        .await
        .is_empty()
    {
        Ok(())
    } else {
        Err("请先关闭运行中的浏览器环境，再安装更新".into())
    }
}

#[cfg(target_os = "windows")]
fn installer_command(package: &Path) -> Result<Command, String> {
    let windows = std::env::var_os("SystemRoot").ok_or("找不到 Windows 系统目录")?;
    let executable = PathBuf::from(windows).join("System32").join("msiexec.exe");
    let mut command = Command::new(executable);
    command.arg("/i").arg(package).arg("/norestart");
    Ok(command)
}

#[cfg(target_os = "macos")]
fn current_app_bundle() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|error| format!("无法定位当前应用：{error}"))?;
    exe.ancestors()
        .find(|path| path.extension().is_some_and(|ext| ext == "app"))
        .map(Path::to_path_buf)
        .ok_or_else(|| "当前不是从 Xiya 浏览器应用包运行，请打开官方发布页手动安装".to_string())
}

#[cfg(target_os = "macos")]
fn install_macos_app(source_app: &Path) -> Result<(), String> {
    let target = current_app_bundle()?;
    if target.starts_with("/Volumes") {
        return Err("应用正在从只读安装镜像运行，请先将 Xiya 浏览器拖入“应用程序”再更新".into());
    }
    let parent = target
        .parent()
        .ok_or("找不到应用安装目录，无法替换应用")?;
    let stamp = uuid::Uuid::new_v4();
    let staged = parent.join(format!(".XiyaBrowser.update-{stamp}.app"));
    let backup = parent.join(format!(".XiyaBrowser.old-{stamp}.app"));
    let copy = Command::new("/usr/bin/ditto")
        .arg(source_app)
        .arg(&staged)
        .output()
        .map_err(|error| format!("无法复制新版本应用：{error}"))?;
    if !copy.status.success() {
        let _ = std::fs::remove_dir_all(&staged);
        return Err(format!(
            "无法复制新版本应用：{}",
            String::from_utf8_lossy(&copy.stderr).trim()
        ));
    }
    if let Err(error) = std::fs::rename(&target, &backup) {
        let _ = std::fs::remove_dir_all(&staged);
        return Err(format!("无法替换正在使用的应用：{error}"));
    }
    if let Err(error) = std::fs::rename(&staged, &target) {
        let _ = std::fs::rename(&backup, &target);
        let _ = std::fs::remove_dir_all(&staged);
        return Err(format!("无法安装新版本应用：{error}"));
    }
    let _ = std::fs::remove_dir_all(&backup);
    Ok(())
}

#[cfg(target_os = "macos")]
fn install_macos_dmg(dmg: &Path) -> Result<String, String> {
    let mount = std::env::temp_dir().join(format!("xiya-update-mount-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&mount).map_err(|error| format!("无法创建挂载目录：{error}"))?;
    let attach = Command::new("/usr/bin/hdiutil")
        .args(["attach", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint"])
        .arg(&mount)
        .arg(dmg)
        .output();
    let attached = match attach {
        Ok(output) if output.status.success() => true,
        Ok(output) => {
            let _ = std::fs::remove_dir(&mount);
            return Err(format!(
                "无法挂载 macOS 安装镜像：{}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Err(error) => {
            let _ = std::fs::remove_dir(&mount);
            return Err(format!("无法挂载 macOS 安装镜像：{error}"));
        }
    };
    let result = (|| -> Result<String, String> {
        let source_app = std::fs::read_dir(&mount)
            .map_err(|error| format!("无法读取安装镜像：{error}"))?
            .flatten()
            .map(|entry| entry.path())
            .find(|path| path.is_dir() && path.extension().is_some_and(|ext| ext == "app"))
            .ok_or("安装镜像内未找到 Xiya 浏览器应用")?;
        install_macos_app(&source_app)?;
        Ok("校验通过，新版本应用已写入，请退出并重新打开 Xiya 浏览器完成更新。".to_string())
    })();
    if attached {
        let _ = Command::new("/usr/bin/hdiutil")
            .args(["detach", "-quiet"])
            .arg(&mount)
            .output();
    }
    let _ = std::fs::remove_dir(&mount);
    result
}

#[tauri::command]
pub(crate) async fn install_app_update(
    app: AppHandle,
    ctx: State<'_, AppContext>,
    version: String,
    progress: Channel<UpdateDownloadProgress>,
) -> Result<String, String> {
    crate::logging::info(
        "updates",
        "install_update_started",
        serde_json::json!({"version": version.clone()}),
    );
    let kind = host_installer_kind().ok_or("一键更新仅支持 Windows x64 与 macOS Apple Silicon")?;
    let in_progress = INSTALL_IN_PROGRESS
        .try_lock()
        .map_err(|_| "更新正在进行中")?;
    ensure_no_running_profiles(&ctx).await?;
    let current = &app.package_info().version;
    let release = fetch_latest_release(current).await?;
    let latest = release_version(&release)?;
    if !latest.cmp_precedence(current).is_gt() || latest != stable_version(&version)? {
        return Err("可更新版本已变化，请重新检查更新".into());
    }
    let installer = verified_installer_for(&release, &latest, kind).ok_or_else(|| {
        if kind == InstallerKind::MacosDmg {
            "当前版本的 macOS 安装包缺少有效校验信息，请打开官方发布页"
        } else {
            "当前版本的 Windows 安装包缺少有效校验信息，请打开官方发布页"
        }
    })?;
    let download = download_installer(current, &installer, |status| {
        let _ = progress.send(status);
    })
    .await?;
    let _lifecycle = ctx.profile_lifecycle.lock().await;
    ensure_no_running_profiles(&ctx).await?;
    match kind {
        InstallerKind::WindowsMsi => {
            #[cfg(target_os = "windows")]
            {
                let mut child = installer_command(&download.path)?
                    .spawn()
                    .map_err(|error| format!("无法打开 Windows 安装程序：{error}"))?;
                std::thread::spawn(move || {
                    let _ = child.wait();
                    drop(download);
                    drop(in_progress);
                });
                Ok("校验通过，请在 Windows 安装窗口完成更新。".to_string())
            }
            #[cfg(not(target_os = "windows"))]
            {
                Err("Windows 更新只能在 Windows x64 上安装".to_string())
            }
        }
        InstallerKind::MacosDmg => {
            #[cfg(target_os = "macos")]
            {
                let dmg = download.path.clone();
                let message = tokio::task::spawn_blocking(move || install_macos_dmg(&dmg))
                    .await
                    .map_err(|error| format!("更新安装任务异常：{error}"))??;
                drop(download);
                drop(in_progress);
                Ok(message)
            }
            #[cfg(not(target_os = "macos"))]
            {
                Err("macOS 更新只能在 macOS 上安装".to_string())
            }
        }
    }
    .map(|message| {
        crate::logging::info(
            "updates",
            "install_update_ready",
            serde_json::json!({"version": version.clone()}),
        );
        message
    })
}

#[tauri::command]
pub(crate) fn open_app_release(version: Option<String>) -> Result<(), String> {
    let url = release_url(version.as_deref())?;
    let launcher = if cfg!(target_os = "windows") {
        "explorer.exe"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    Command::new(launcher)
        .arg(url)
        .spawn()
        .map_err(|error| format!("无法打开官方发布页：{error}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(tag: &str, kind: InstallerKind) -> ReleaseAsset {
        let version = &tag[1..];
        let name = installer_name_for(&Version::parse(version).unwrap(), kind);
        ReleaseAsset {
            name: name.clone(),
            state: "uploaded".into(),
            size: 128,
            digest: Some(format!("sha256:{}", "ab".repeat(32))),
            browser_download_url: Some(format!("{RELEASE_PAGE}/download/{tag}/{name}")),
        }
    }

    fn release_with(tag: &str, kinds: &[InstallerKind]) -> Release {
        let assets = if kinds.is_empty() {
            vec![ReleaseAsset {
                name: "SHA256SUMS.txt".to_string(),
                state: String::new(),
                size: 0,
                digest: None,
                browser_download_url: None,
            }]
        } else {
            kinds.iter().map(|kind| asset(tag, *kind)).collect()
        };
        Release {
            tag_name: tag.to_string(),
            draft: false,
            prerelease: false,
            assets,
        }
    }

    #[test]
    fn compares_stable_versions_numerically_and_checks_the_host_installer() {
        let current = Version::parse("0.1.9").unwrap();
        let both = release_with("v0.1.10", &[InstallerKind::WindowsMsi, InstallerKind::MacosDmg]);
        let newer = release_status(&current, both).unwrap();
        assert!(newer.update_available);
        assert_eq!(newer.has_platform_installer, host_installer_kind().is_some());
        assert_eq!(newer.can_install_update, host_installer_kind().is_some());
        assert_eq!(newer.latest_version, "0.1.10");
        let same = release_status(&current, release_with("v0.1.9", &[])).unwrap();
        assert!(!same.update_available && !same.has_platform_installer);
        let older = release_status(&current, release_with("v0.1.8", &[InstallerKind::WindowsMsi])).unwrap();
        assert!(!older.update_available);
        assert!(!older.can_install_update);
        let no_asset = release_status(&current, release_with("v0.1.10", &[])).unwrap();
        assert!(!no_asset.has_platform_installer && !no_asset.can_install_update);
    }

    #[test]
    fn installers_require_the_exact_official_asset_and_a_valid_sha256() {
        for kind in [InstallerKind::WindowsMsi, InstallerKind::MacosDmg] {
            let mut release = release_with("v1.2.3", &[kind]);
            let version = release_version(&release).unwrap();
            let installer = verified_installer_for(&release, &version, kind).unwrap();
            assert!(verify_download(&installer, 128, &[0xab; 32]).is_ok());
            assert!(verify_download(&installer, 127, &[0xab; 32]).is_err());
            assert!(verify_download(&installer, 128, &[0xaa; 32]).is_err());
            release.assets[0].digest = None;
            assert!(verified_installer_for(&release, &version, kind).is_none());
            release.assets[0].digest = Some(format!("sha256:{}", "ab".repeat(32)));
            release.assets[0].browser_download_url =
                Some("https://github.com/another/project/file".into());
            assert!(verified_installer_for(&release, &version, kind).is_none());
        }
        assert_eq!(
            installer_name_for(&Version::new(0, 3, 5), InstallerKind::MacosDmg),
            "Xiya-Browser-0.3.5-macos-arm64.dmg"
        );
        assert_eq!(
            installer_name_for(&Version::new(0, 3, 5), InstallerKind::WindowsMsi),
            "Xiya-Browser-0.3.5-windows-x64.msi"
        );
        assert!(!github_https(
            &Url::parse("http://github.com/test").unwrap(),
            &["github.com"]
        ));
        assert!(!github_https(
            &Url::parse("https://github.com.example.test/test").unwrap(),
            &["github.com"]
        ));
    }

    #[tokio::test]
    #[ignore = "downloads the current official installer from GitHub"]
    async fn downloads_and_verifies_the_official_installer() {
        let current = Version::new(0, 0, 0);
        let release = fetch_latest_release(&current).await.unwrap();
        let version = release_version(&release).unwrap();
        let kind = host_installer_kind().unwrap_or(InstallerKind::WindowsMsi);
        let installer = verified_installer_for(&release, &version, kind).unwrap();
        let downloaded = download_installer(&current, &installer, |_| {})
            .await
            .unwrap();
        assert_eq!(
            std::fs::metadata(&downloaded.path).unwrap().len(),
            installer.size
        );
        if kind == InstallerKind::WindowsMsi {
            let mut header = [0_u8; 8];
            std::io::Read::read_exact(
                &mut std::fs::File::open(&downloaded.path).unwrap(),
                &mut header,
            )
            .unwrap();
            assert_eq!(header, [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1]);
        }
    }

    #[test]
    fn rejects_nonstable_release_and_nonversion_url_input() {
        let current = Version::parse("1.0.0").unwrap();
        let mut draft = release_with("v2.0.0", &[InstallerKind::WindowsMsi]);
        draft.draft = true;
        assert!(release_status(&current, draft).is_err());
        assert!(release_status(&current, release_with("v2.0.0-beta.1", &[])).is_err());
        assert!(release_url(Some("../other")).is_err());
        assert_eq!(
            release_url(Some("1.2.3")).unwrap(),
            format!("{RELEASE_PAGE}/tag/v1.2.3")
        );
        assert_eq!(release_url(None).unwrap(), format!("{RELEASE_PAGE}/latest"));
    }
}
