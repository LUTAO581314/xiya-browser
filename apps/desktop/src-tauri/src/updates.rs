use std::process::Command;
use std::time::Duration;

use semver::Version;
use serde::{Deserialize, Serialize};
use tauri::AppHandle;

const RELEASE_PAGE: &str = "https://github.com/LUTAO581314/xiya-browser/releases";
const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/LUTAO581314/xiya-browser/releases/latest";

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
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AppUpdateStatus {
    current_version: String,
    latest_version: String,
    update_available: bool,
    has_windows_installer: bool,
}

fn stable_version(raw: &str) -> Result<Version, String> {
    Version::parse(raw)
        .ok()
        .filter(|version| version.pre.is_empty())
        .ok_or_else(|| "正式版本号格式无效".to_string())
}

fn release_status(current: &Version, release: Release) -> Result<AppUpdateStatus, String> {
    if release.draft || release.prerelease {
        return Err("官方发布页暂未返回正式版本".to_string());
    }
    let tag = release
        .tag_name
        .strip_prefix('v')
        .ok_or_else(|| "官方发布标签缺少版本号".to_string())?;
    let latest = stable_version(tag)?;
    let expected_msi = format!("Xiya-Browser-{latest}-windows-x64.msi");
    Ok(AppUpdateStatus {
        current_version: current.to_string(),
        latest_version: latest.to_string(),
        update_available: latest.cmp_precedence(current).is_gt(),
        has_windows_installer: release
            .assets
            .iter()
            .any(|asset| asset.name == expected_msi),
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
    let client = reqwest::Client::builder()
        .user_agent(format!("Xiya-Browser/{current}"))
        // GitHub 发布接口对仓库改名等场景会返回 301/302，跟随有限重定向。
        .redirect(reqwest::redirect::Policy::limited(3))
        .timeout(Duration::from_secs(8))
        .build()
        .map_err(|error| format!("无法初始化更新检查：{error}"))?;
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
    let release = response
        .json::<Release>()
        .await
        .map_err(|_| "无法读取 GitHub 发布信息".to_string())?;
    release_status(current, release)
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
            }]
        } else {
            vec![ReleaseAsset {
                name: "SHA256SUMS.txt".to_string(),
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
        assert_eq!(newer.latest_version, "0.1.10");
        let same = release_status(&current, release("v0.1.9", false)).unwrap();
        assert!(!same.update_available && !same.has_windows_installer);
        let older = release_status(&current, release("v0.1.8", true)).unwrap();
        assert!(!older.update_available);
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
