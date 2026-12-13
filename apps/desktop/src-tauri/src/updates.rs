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
    has_windows_installer: bool,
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

fn windows_installer_supported() -> bool {
    cfg!(all(target_os = "windows", target_arch = "x86_64"))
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

fn installer_name(version: &Version) -> String {
    format!("Xiya-Browser-{version}-windows-x64.msi")
}

fn verified_installer(release: &Release, version: &Version) -> Option<Installer> {
    let file_name = installer_name(version);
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
    let expected_msi = installer_name(&latest);
    let update_available = latest.cmp_precedence(current).is_gt();
    Ok(AppUpdateStatus {
        current_version: current.to_string(),
        latest_version: latest.to_string(),
        update_available,
        has_windows_installer: release
            .assets
            .iter()
            .any(|asset| asset.name == expected_msi),
        can_install_update: update_available
            && windows_installer_supported()
            && verified_installer(&release, &latest).is_some(),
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
    release_status(current, fetch_latest_release(current).await?)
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

fn installer_command(package: &Path) -> Result<Command, String> {
    let windows = std::env::var_os("SystemRoot").ok_or("找不到 Windows 系统目录")?;
    let executable = PathBuf::from(windows).join("System32").join("msiexec.exe");
    let mut command = Command::new(executable);
    command.arg("/i").arg(package).arg("/norestart");
    Ok(command)
}

#[tauri::command]
pub(crate) async fn install_app_update(
    app: AppHandle,
    ctx: State<'_, AppContext>,
    version: String,
    progress: Channel<UpdateDownloadProgress>,
) -> Result<(), String> {
    if !windows_installer_supported() {
        return Err("一键更新适用于 Windows x64".into());
    }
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
    let installer = verified_installer(&release, &latest)
        .ok_or("当前版本的 Windows 安装包缺少有效校验信息，请打开官方发布页")?;
    let download = download_installer(current, &installer, |status| {
        let _ = progress.send(status);
    })
    .await?;
    let _lifecycle = ctx.profile_lifecycle.lock().await;
    ensure_no_running_profiles(&ctx).await?;
    let mut child = installer_command(&download.path)?
        .spawn()
        .map_err(|error| format!("无法打开 Windows 安装程序：{error}"))?;
    std::thread::spawn(move || {
        let _ = child.wait();
        drop(download);
        drop(in_progress);
    });
    Ok(())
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

    fn release(tag: &str, installer: bool) -> Release {
        let assets = if installer {
            vec![ReleaseAsset {
                name: format!("Xiya-Browser-{}-windows-x64.msi", &tag[1..]),
                state: "uploaded".into(),
                size: 128,
                digest: Some(format!("sha256:{}", "ab".repeat(32))),
                browser_download_url: Some(format!(
                    "{RELEASE_PAGE}/download/{tag}/Xiya-Browser-{}-windows-x64.msi",
                    &tag[1..]
                )),
            }]
        } else {
            vec![ReleaseAsset {
                name: "SHA256SUMS.txt".to_string(),
                state: String::new(),
                size: 0,
                digest: None,
                browser_download_url: None,
            }]
        };
        Release {
            tag_name: tag.to_string(),
            draft: false,
            prerelease: false,
            assets,
        }
    }

    #[test]
    fn compares_stable_versions_numerically_and_checks_msi() {
        let current = Version::parse("0.1.9").unwrap();
        let newer = release_status(&current, release("v0.1.10", true)).unwrap();
        assert!(newer.update_available && newer.has_windows_installer);
        assert_eq!(newer.can_install_update, windows_installer_supported());
        assert_eq!(newer.latest_version, "0.1.10");
        let same = release_status(&current, release("v0.1.9", false)).unwrap();
        assert!(!same.update_available && !same.has_windows_installer);
        let older = release_status(&current, release("v0.1.8", true)).unwrap();
        assert!(!older.update_available);
        assert!(!older.can_install_update);
    }

    #[test]
    fn installer_requires_the_exact_official_asset_and_a_valid_sha256() {
        let mut release = release("v1.2.3", true);
        let version = release_version(&release).unwrap();
        let installer = verified_installer(&release, &version).unwrap();
        assert!(verify_download(&installer, 128, &[0xab; 32]).is_ok());
        assert!(verify_download(&installer, 127, &[0xab; 32]).is_err());
        assert!(verify_download(&installer, 128, &[0xaa; 32]).is_err());
        release.assets[0].digest = None;
        assert!(verified_installer(&release, &version).is_none());
        release.assets[0].digest = Some(format!("sha256:{}", "ab".repeat(32)));
        release.assets[0].browser_download_url =
            Some("https://github.com/another/project/file.msi".into());
        assert!(verified_installer(&release, &version).is_none());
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
    #[ignore = "downloads the current official Windows MSI from GitHub"]
    async fn downloads_and_verifies_the_official_msi() {
        let current = Version::new(0, 0, 0);
        let release = fetch_latest_release(&current).await.unwrap();
        let version = release_version(&release).unwrap();
        let installer = verified_installer(&release, &version).unwrap();
        let downloaded = download_installer(&current, &installer, |_| {})
            .await
            .unwrap();
        assert_eq!(
            std::fs::metadata(&downloaded.path).unwrap().len(),
            installer.size
        );
        let mut header = [0_u8; 8];
        std::io::Read::read_exact(
            &mut std::fs::File::open(&downloaded.path).unwrap(),
            &mut header,
        )
        .unwrap();
        assert_eq!(header, [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1]);
    }

    #[test]
    fn rejects_nonstable_release_and_nonversion_url_input() {
        let current = Version::parse("1.0.0").unwrap();
        let mut draft = release("v2.0.0", true);
        draft.draft = true;
        assert!(release_status(&current, draft).is_err());
        assert!(release_status(&current, release("v2.0.0-beta.1", false)).is_err());
        assert!(release_url(Some("../other")).is_err());
        assert_eq!(
            release_url(Some("1.2.3")).unwrap(),
            format!("{RELEASE_PAGE}/tag/v1.2.3")
        );
        assert_eq!(release_url(None).unwrap(), format!("{RELEASE_PAGE}/latest"));
    }
}
