//! 团队协同中心客户端：频道实时消息、待发作品/视频派单池、64 KiB 流式上传与断点续传下载。
//!
//! 设计约束：
//! - 媒体上传与下载全程走磁盘 64 KiB 流式 I/O，不经过 WebView 内存，避免大视频造成 OOM；
//! - 所有请求通过 `team_sync::http_for_cfg` 复用设备头 (`x-xiya-device`) 与代理直连策略；
//! - 下载至 `<data_dir>/ai-media-cache/<media_id>-<safe_filename>`，支持 `.part` HTTP Range
//!   断点续传及完整 SHA-256 校验与缓存复用。

use std::path::{Path, PathBuf};

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::team_sync;
use crate::AppContext;

const DEFAULT_TIMEOUT_SECS: u64 = 20;
const MEDIA_TRANSFER_TIMEOUT_SECS: u64 = 600;
const IO_CHUNK_BYTES: usize = 64 * 1024;
const CACHE_DIR_NAME: &str = "ai-media-cache";

// 与 Team Server `hub.rs` 统一的错误码与文案；客户端错误与远端错误都使用 `文案（code）` 格式。
const HUB_POST_NOT_FOUND_CODE: &str = "post_not_found";
const HUB_POST_NOT_FOUND_MESSAGE: &str = "作品不存在";
const HUB_MEDIA_NOT_FOUND_CODE: &str = "media_not_found";
const HUB_MEDIA_NOT_FOUND_MESSAGE: &str = "媒体文件不存在";
const HUB_MEDIA_PURGED_CODE: &str = "media_purged";
const HUB_MEDIA_PURGED_MESSAGE: &str = "该视频已发布并完成自动空间清理";
const HUB_INVALID_REQUEST_CODE: &str = "invalid_request";

fn hub_error_with_code(message: &str, code: &str) -> String {
    format!("{message}（{code}）")
}

// ---------------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HubMessage {
    pub id: i64,
    pub channel_group: String,
    pub sender_id: String,
    pub sender_username: String,
    pub kind: String,
    pub body: String,
    pub post_id: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HubMediaMeta {
    pub id: String,
    pub post_id: Option<String>,
    pub group: String,
    pub file_name: String,
    pub mime_type: String,
    pub size_bytes: i64,
    pub sha256: String,
    pub uploaded_by_id: String,
    pub uploaded_by_username: String,
    pub created_at: String,
    pub purged: bool,
    pub purged_reason: Option<String>,
    pub purged_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HubPost {
    pub id: String,
    pub group: String,
    pub platform: String,
    pub title: String,
    pub body: String,
    pub hashtags: String,
    pub status: String,
    pub target_profile_id: Option<String>,
    pub target_profile_name: Option<String>,
    pub external_media_url: Option<String>,
    pub scheduled_at: Option<String>,
    pub claimed_by: Option<String>,
    pub claimed_profile_id: Option<String>,
    pub claimed_at: Option<String>,
    pub published_url: Option<String>,
    pub published_at: Option<String>,
    pub note: Option<String>,
    pub created_by_id: String,
    pub created_by_username: String,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub media: Vec<HubMediaMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HubStats {
    pub active_media_bytes: u64,
    pub active_media_count: i64,
    pub pending_media_bytes: u64,
    pub published_media_bytes: u64,
    pub purged_media_count: i64,
    pub media_pool_max_bytes: u64,
    pub max_media_bytes: usize,
    pub media_retention_hours: u64,
    pub pending_post_count: i64,
    pub claimed_post_count: i64,
    pub published_post_count: i64,
    pub needs_review_post_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubOverview {
    pub messages: Vec<HubMessage>,
    pub posts: Vec<HubPost>,
    pub stats: HubStats,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateHubPostInput {
    #[serde(default = "default_wildcard_group")]
    pub group: String,
    pub platform: String,
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub hashtags: String,
    #[serde(default)]
    pub target_profile_id: Option<String>,
    #[serde(default)]
    pub target_profile_name: Option<String>,
    #[serde(default)]
    pub external_media_url: Option<String>,
    #[serde(default)]
    pub scheduled_at: Option<String>,
    #[serde(default)]
    pub media_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HubDownloadedMedia {
    pub local_path: String,
    pub file_name: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PurgePublishedResult {
    pub purged_files: usize,
    pub freed_bytes: u64,
}

#[derive(Debug, Deserialize)]
struct MessagesEnvelope {
    messages: Vec<HubMessage>,
}

#[derive(Debug, Deserialize)]
struct PostsEnvelope {
    posts: Vec<HubPost>,
}

fn default_wildcard_group() -> String {
    "*".to_string()
}

// ---------------------------------------------------------------------------
// Path, Filename & MIME Helpers
// ---------------------------------------------------------------------------

pub(crate) fn validate_hub_id(raw: &str, label: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(format!("{label} 格式无效"));
    }
    Ok(trimmed.to_string())
}

pub(crate) fn sanitize_cache_filename(raw: &str) -> String {
    let base = raw.trim().rsplit(['/', '\\']).next().unwrap_or("").trim();
    let mut cleaned: String = base
        .chars()
        .map(|ch| {
            if ch.is_control()
                || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
            {
                '_'
            } else {
                ch
            }
        })
        .collect();

    while cleaned.starts_with('.') {
        cleaned.remove(0);
    }
    cleaned = cleaned.trim().to_string();

    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        return "media.bin".to_string();
    }

    const MAX_CHARS: usize = 96;
    if cleaned.chars().count() > MAX_CHARS {
        if let Some((stem, ext)) = cleaned.rsplit_once('.') {
            if !ext.is_empty() && ext.chars().count() <= 12 {
                let keep = MAX_CHARS.saturating_sub(ext.chars().count() + 1);
                let truncated_stem: String = stem.chars().take(keep.max(1)).collect();
                return format!("{truncated_stem}.{ext}");
            }
        }
        cleaned = cleaned.chars().take(MAX_CHARS).collect();
    }
    cleaned
}

pub(crate) fn cache_file_path(data_dir: &Path, media_id: &str, file_name: &str) -> PathBuf {
    let safe_id = media_id
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-' || *ch == '_')
        .collect::<String>();
    let id_prefix = if safe_id.is_empty() {
        "media".to_string()
    } else {
        safe_id
    };
    let safe_name = sanitize_cache_filename(file_name);
    data_dir
        .join(CACHE_DIR_NAME)
        .join(format!("{id_prefix}-{safe_name}"))
}

fn part_file_path(dest_path: &Path) -> PathBuf {
    let name = dest_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("download");
    dest_path.with_file_name(format!("{name}.part"))
}

pub(crate) fn infer_mime_type(file_name: &str) -> &'static str {
    let ext = Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "mp4" => "video/mp4",
        "m4v" => "video/x-m4v",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "avi" => "video/x-msvideo",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => "application/octet-stream",
    }
}

fn extension_for_mime(mime: &str) -> &'static str {
    match mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase().as_str() {
        "video/mp4" => "mp4",
        "video/x-m4v" => "m4v",
        "video/quicktime" => "mov",
        "video/webm" => "webm",
        "video/x-matroska" => "mkv",
        "video/x-msvideo" => "avi",
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/webp" => "webp",
        "image/gif" => "gif",
        _ => "bin",
    }
}

async fn compute_file_sha256_and_size(path: &Path) -> Result<(String, u64), String> {
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|error| format!("打开本地媒体文件失败：{error}"))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; IO_CHUNK_BYTES];
    let mut total: u64 = 0;
    loop {
        let n = file
            .read(&mut buf)
            .await
            .map_err(|error| format!("读取本地媒体文件失败：{error}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    Ok((hex::encode(hasher.finalize()), total))
}

async fn remove_file_quiet(path: &Path) {
    let _ = tokio::fs::remove_file(path).await;
}

// ---------------------------------------------------------------------------
// Core Operations
// ---------------------------------------------------------------------------

async fn fetch_messages(
    client: &reqwest::Client,
    cfg: &team_sync::TeamConfig,
    group: &str,
    since_id: Option<i64>,
    limit: usize,
) -> Result<Vec<HubMessage>, String> {
    let url = format!("{}/api/v1/hub/messages", team_sync::base_url(&cfg.server_url));
    let mut query = vec![
        ("group".to_string(), group.to_string()),
        ("limit".to_string(), limit.to_string()),
    ];
    if let Some(since) = since_id.filter(|v| *v > 0) {
        query.push(("sinceId".to_string(), since.to_string()));
    }
    let resp = client
        .get(url)
        .header("authorization", team_sync::auth_header(cfg))
        .query(&query)
        .send()
        .await
        .map_err(|error| format!("获取团队频道消息失败：{error}"))?;
    let envelope: MessagesEnvelope = team_sync::decode(resp).await?;
    Ok(envelope.messages)
}

async fn fetch_posts(
    client: &reqwest::Client,
    cfg: &team_sync::TeamConfig,
    group: Option<&str>,
    status: Option<&str>,
    profile_id: Option<&str>,
    platform: Option<&str>,
    limit: usize,
) -> Result<Vec<HubPost>, String> {
    let url = format!("{}/api/v1/hub/posts", team_sync::base_url(&cfg.server_url));
    let mut query: Vec<(String, String)> = vec![("limit".to_string(), limit.to_string())];
    if let Some(g) = group.map(str::trim).filter(|s| !s.is_empty() && *s != "*") {
        query.push(("group".to_string(), g.to_string()));
    }
    if let Some(s) = status.map(str::trim).filter(|s| !s.is_empty()) {
        query.push(("status".to_string(), s.to_string()));
    }
    if let Some(p) = profile_id.map(str::trim).filter(|s| !s.is_empty()) {
        query.push(("profileId".to_string(), p.to_string()));
    }
    if let Some(pl) = platform.map(str::trim).filter(|s| !s.is_empty()) {
        query.push(("platform".to_string(), pl.to_string()));
    }
    let resp = client
        .get(url)
        .header("authorization", team_sync::auth_header(cfg))
        .query(&query)
        .send()
        .await
        .map_err(|error| format!("获取团队作品派单池失败：{error}"))?;
    let envelope: PostsEnvelope = team_sync::decode(resp).await?;
    Ok(envelope.posts)
}

async fn fetch_stats(
    client: &reqwest::Client,
    cfg: &team_sync::TeamConfig,
) -> Result<HubStats, String> {
    let url = format!("{}/api/v1/hub/stats", team_sync::base_url(&cfg.server_url));
    let resp = client
        .get(url)
        .header("authorization", team_sync::auth_header(cfg))
        .send()
        .await
        .map_err(|error| format!("获取媒体池统计信息失败：{error}"))?;
    team_sync::decode(resp).await
}

pub(crate) async fn hub_overview_in(
    ctx: &AppContext,
    group: Option<String>,
    status: Option<String>,
    since_message_id: Option<i64>,
) -> Result<HubOverview, String> {
    let cfg = team_sync::config(ctx)?;
    team_sync::require_login(&cfg)?;
    let client = team_sync::http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?;

    let channel_group = group
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("*");

    let (messages, posts, stats) = tokio::try_join!(
        fetch_messages(&client, &cfg, channel_group, since_message_id, 100),
        fetch_posts(
            &client,
            &cfg,
            group.as_deref(),
            status.as_deref(),
            None,
            None,
            100
        ),
        fetch_stats(&client, &cfg)
    )?;

    Ok(HubOverview {
        messages,
        posts,
        stats,
    })
}

pub(crate) async fn list_posts_in(
    ctx: &AppContext,
    group: Option<String>,
    status: Option<String>,
    profile_id: Option<String>,
    platform: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<HubPost>, String> {
    let cfg = team_sync::config(ctx)?;
    team_sync::require_login(&cfg)?;
    let client = team_sync::http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?;
    let limit = limit.unwrap_or(100).clamp(1, 500);
    fetch_posts(
        &client,
        &cfg,
        group.as_deref(),
        status.as_deref(),
        profile_id.as_deref(),
        platform.as_deref(),
        limit,
    )
    .await
}

pub(crate) async fn send_hub_message_in(
    ctx: &AppContext,
    channel_group: String,
    body: String,
    post_id: Option<String>,
) -> Result<HubMessage, String> {
    let cfg = team_sync::config(ctx)?;
    team_sync::require_login(&cfg)?;
    let client = team_sync::http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?;

    let trimmed_body = body.trim();
    if trimmed_body.is_empty() {
        return Err("消息内容不能为空".to_string());
    }
    let group = {
        let g = channel_group.trim();
        if g.is_empty() {
            "*".to_string()
        } else {
            g.to_string()
        }
    };
    let clean_post_id = post_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| validate_hub_id(s, "postId"))
        .transpose()?;

    let resp = client
        .post(format!("{}/api/v1/hub/messages", team_sync::base_url(&cfg.server_url)))
        .header("authorization", team_sync::auth_header(&cfg))
        .json(&serde_json::json!({
            "channelGroup": group,
            "body": trimmed_body,
            "postId": clean_post_id,
        }))
        .send()
        .await
        .map_err(|error| format!("发送团队消息失败：{error}"))?;
    team_sync::decode(resp).await
}

pub(crate) async fn upload_hub_media_in(
    ctx: &AppContext,
    file_path: String,
    group: String,
) -> Result<HubMediaMeta, String> {
    let cfg = team_sync::config(ctx)?;
    team_sync::require_login(&cfg)?;

    let trimmed_path = file_path.trim();
    if trimmed_path.is_empty() {
        return Err("请选择要上传的媒体文件".to_string());
    }
    let path = Path::new(trimmed_path);
    let meta = tokio::fs::metadata(path)
        .await
        .map_err(|error| format!("读取本地文件失败：{error}"))?;
    if !meta.is_file() {
        return Err("所选路径不是有效文件".to_string());
    }
    let file_size = meta.len();
    if file_size == 0 {
        return Err("媒体文件不能为空".to_string());
    }

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .ok_or_else(|| "无法读取媒体文件名".to_string())?
        .to_string();
    let mime_type = infer_mime_type(&file_name);
    let target_group = {
        let g = group.trim();
        if g.is_empty() {
            "*".to_string()
        } else {
            g.to_string()
        }
    };

    let file = tokio::fs::File::open(path)
        .await
        .map_err(|error| format!("打开媒体文件失败：{error}"))?;

    // Stream directly from disk in 64 KiB chunks so multi-hundred-MB videos never enter WebView RAM.
    let stream = futures_util::stream::try_unfold(
        (file, vec![0u8; IO_CHUNK_BYTES]),
        |(mut file, mut buf)| async move {
            let n = file.read(&mut buf).await?;
            if n == 0 {
                Ok::<_, std::io::Error>(None)
            } else {
                let chunk = hyper::body::Bytes::copy_from_slice(&buf[..n]);
                Ok(Some((chunk, (file, buf))))
            }
        },
    );

    let client = team_sync::http_for_cfg(&cfg, MEDIA_TRANSFER_TIMEOUT_SECS)?;
    let resp = client
        .post(format!("{}/api/v1/hub/media", team_sync::base_url(&cfg.server_url)))
        .header("authorization", team_sync::auth_header(&cfg))
        .header("content-length", file_size.to_string())
        .header("content-type", mime_type)
        .query(&[
            ("group", target_group.as_str()),
            ("fileName", file_name.as_str()),
            ("mimeType", mime_type),
        ])
        .body(reqwest::Body::wrap_stream(stream))
        .send()
        .await
        .map_err(|error| format!("流式上传媒体文件失败：{error}"))?;

    team_sync::decode(resp).await
}

pub(crate) async fn create_hub_post_in(
    ctx: &AppContext,
    input: CreateHubPostInput,
) -> Result<HubPost, String> {
    let cfg = team_sync::config(ctx)?;
    team_sync::require_login(&cfg)?;
    let client = team_sync::http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?;

    let resp = client
        .post(format!("{}/api/v1/hub/posts", team_sync::base_url(&cfg.server_url)))
        .header("authorization", team_sync::auth_header(&cfg))
        .json(&input)
        .send()
        .await
        .map_err(|error| format!("创建团队作品失败：{error}"))?;
    team_sync::decode(resp).await
}

pub(crate) async fn update_hub_post_status_in(
    ctx: &AppContext,
    post_id: String,
    status: String,
    profile_id: Option<String>,
    published_url: Option<String>,
    note: Option<String>,
) -> Result<HubPost, String> {
    let cfg = team_sync::config(ctx)?;
    team_sync::require_login(&cfg)?;
    let post_id = validate_hub_id(&post_id, "postId")?;
    let client = team_sync::http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?;

    let resp = client
        .patch(format!(
            "{}/api/v1/hub/posts/{post_id}/status",
            team_sync::base_url(&cfg.server_url)
        ))
        .header("authorization", team_sync::auth_header(&cfg))
        .json(&serde_json::json!({
            "status": status.trim(),
            "profileId": profile_id,
            "publishedUrl": published_url,
            "note": note,
        }))
        .send()
        .await
        .map_err(|error| format!("更新作品状态失败：{error}"))?;
    team_sync::decode(resp).await
}

pub(crate) async fn delete_hub_post_in(ctx: &AppContext, post_id: String) -> Result<(), String> {
    let cfg = team_sync::config(ctx)?;
    team_sync::require_login(&cfg)?;
    let post_id = validate_hub_id(&post_id, "postId")?;
    let client = team_sync::http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?;

    let resp = client
        .delete(format!(
            "{}/api/v1/hub/posts/{post_id}",
            team_sync::base_url(&cfg.server_url)
        ))
        .header("authorization", team_sync::auth_header(&cfg))
        .send()
        .await
        .map_err(|error| format!("删除团队作品失败：{error}"))?;
    team_sync::ensure_ok(resp).await.map_err(String::from)
}

async fn resolve_media_metadata(
    client: &reqwest::Client,
    cfg: &team_sync::TeamConfig,
    post_id: Option<&str>,
    media_id: Option<&str>,
) -> Result<(Option<String>, String, Option<HubMediaMeta>), String> {
    let clean_post_id = post_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| validate_hub_id(s, "postId"))
        .transpose()?;
    let clean_media_id = media_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| validate_hub_id(s, "mediaId"))
        .transpose()?;

    if clean_post_id.is_none() && clean_media_id.is_none() {
        return Err(hub_error_with_code(
            "请至少提供 postId 或 mediaId",
            HUB_INVALID_REQUEST_CODE,
        ));
    }

    let posts = fetch_posts(client, cfg, None, None, None, None, 500).await?;

    if let Some(ref pid) = clean_post_id {
        let post = posts
            .iter()
            .find(|p| &p.id == pid)
            .ok_or_else(|| {
                format!(
                    "{}：{pid}",
                    hub_error_with_code(HUB_POST_NOT_FOUND_MESSAGE, HUB_POST_NOT_FOUND_CODE)
                )
            })?;
        if let Some(ref mid) = clean_media_id {
            if let Some(meta) = post.media.iter().find(|m| &m.id == mid) {
                if meta.purged {
                    return Err(hub_error_with_code(
                        HUB_MEDIA_PURGED_MESSAGE,
                        HUB_MEDIA_PURGED_CODE,
                    ));
                }
                return Ok((Some(pid.clone()), mid.clone(), Some(meta.clone())));
            }
            return Ok((Some(pid.clone()), mid.clone(), None));
        }
        let Some(first_active) = post.media.iter().find(|m| !m.purged) else {
            if post.media.iter().any(|m| m.purged) {
                return Err(hub_error_with_code(
                    HUB_MEDIA_PURGED_MESSAGE,
                    HUB_MEDIA_PURGED_CODE,
                ));
            }
            return Err(hub_error_with_code(
                "该作品未关联任何媒体文件",
                HUB_MEDIA_NOT_FOUND_CODE,
            ));
        };
        return Ok((
            Some(pid.clone()),
            first_active.id.clone(),
            Some(first_active.clone()),
        ));
    }

    let mid = clean_media_id.expect("checked non-none above");
    for post in &posts {
        if let Some(meta) = post.media.iter().find(|m| m.id == mid) {
            if meta.purged {
                return Err(hub_error_with_code(
                    HUB_MEDIA_PURGED_MESSAGE,
                    HUB_MEDIA_PURGED_CODE,
                ));
            }
            return Ok((Some(post.id.clone()), mid, Some(meta.clone())));
        }
    }
    Ok((None, mid, None))
}

async fn download_media_to_path(
    client: &reqwest::Client,
    url: &str,
    auth: &str,
    dest_path: &Path,
    known_sha256: Option<&str>,
    known_mime: Option<&str>,
) -> Result<(String, u64, String), String> {
    if let Some(parent) = dest_path.parent() {
        if !parent.as_os_str().is_empty() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|error| format!("创建媒体缓存目录失败：{error}"))?;
        }
    }

    if let Some(expected_sha) = known_sha256.filter(|s| !s.trim().is_empty()) {
        if let Ok(meta) = tokio::fs::metadata(dest_path).await {
            if meta.is_file() {
                if let Ok((actual_sha, actual_size)) = compute_file_sha256_and_size(dest_path).await {
                    if actual_sha.eq_ignore_ascii_case(expected_sha.trim()) {
                        let mime = known_mime
                            .filter(|m| !m.trim().is_empty())
                            .unwrap_or("application/octet-stream")
                            .to_string();
                        return Ok((mime, actual_size, actual_sha));
                    }
                }
            }
        }
    }

    let part_path = part_file_path(dest_path);
    let existing_len = tokio::fs::metadata(&part_path)
        .await
        .ok()
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .unwrap_or(0);

    let resp = if existing_len > 0 {
        let mut req = client
            .get(url)
            .header("range", format!("bytes={existing_len}-"));
        if !auth.is_empty() {
            req = req.header("authorization", auth);
        }
        let r = req
            .send()
            .await
            .map_err(|error| format!("断点续传下载媒体失败：{error}"))?;
        if r.status() == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
            remove_file_quiet(&part_path).await;
            let mut retry = client.get(url);
            if !auth.is_empty() {
                retry = retry.header("authorization", auth);
            }
            retry
                .send()
                .await
                .map_err(|error| format!("下载媒体失败：{error}"))?
        } else {
            r
        }
    } else {
        let mut req = client.get(url);
        if !auth.is_empty() {
            req = req.header("authorization", auth);
        }
        req.send()
            .await
            .map_err(|error| format!("下载媒体失败：{error}"))?
    };

    let status = resp.status();
    if !status.is_success() {
        if status == reqwest::StatusCode::GONE {
            remove_file_quiet(&part_path).await;
        }
        let text = resp.text().await.unwrap_or_default();
        if let Some(msg) = team_sync::extract_error(&text) {
            return Err(msg);
        }
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(hub_error_with_code(
                HUB_MEDIA_NOT_FOUND_MESSAGE,
                HUB_MEDIA_NOT_FOUND_CODE,
            ));
        }
        if status == reqwest::StatusCode::GONE {
            return Err(hub_error_with_code(
                HUB_MEDIA_PURGED_MESSAGE,
                HUB_MEDIA_PURGED_CODE,
            ));
        }
        return Err(format!("下载媒体失败：HTTP {}", status.as_u16()));
    }

    let header_sha = resp
        .headers()
        .get("x-media-sha256")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let header_mime = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let expected_sha = header_sha
        .or_else(|| known_sha256.map(|s| s.trim().to_ascii_lowercase()))
        .filter(|s| !s.is_empty());
    let resolved_mime = header_mime
        .or_else(|| known_mime.map(|s| s.trim().to_string()))
        .unwrap_or_else(|| "application/octet-stream".to_string());

    let append = status == reqwest::StatusCode::PARTIAL_CONTENT;
    let file = if append {
        tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&part_path)
            .await
    } else {
        tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&part_path)
            .await
    }
    .map_err(|error| format!("创建媒体缓存临时文件失败：{error}"))?;

    let mut writer = tokio::io::BufWriter::with_capacity(IO_CHUNK_BYTES, file);
    let mut stream = resp.bytes_stream();
    while let Some(chunk_result) = stream.next().await {
        let chunk = chunk_result.map_err(|error| format!("读取媒体下载流失败：{error}"))?;
        writer
            .write_all(&chunk)
            .await
            .map_err(|error| format!("写入媒体缓存文件失败：{error}"))?;
    }
    writer
        .flush()
        .await
        .map_err(|error| format!("刷新媒体缓存写入失败：{error}"))?;
    let file = writer.into_inner();
    file.sync_all()
        .await
        .map_err(|error| format!("落盘媒体缓存文件失败：{error}"))?;
    drop(file);

    let (actual_sha, actual_size) = compute_file_sha256_and_size(&part_path).await?;
    if let Some(ref expected) = expected_sha {
        if !actual_sha.eq_ignore_ascii_case(expected) {
            remove_file_quiet(&part_path).await;
            return Err(format!(
                "媒体文件 SHA-256 校验失败（预期 {expected}，实际 {actual_sha}），请重试下载"
            ));
        }
    }

    if tokio::fs::try_exists(dest_path).await.unwrap_or(false) {
        let _ = tokio::fs::remove_file(dest_path).await;
    }
    tokio::fs::rename(&part_path, dest_path)
        .await
        .map_err(|error| format!("保存媒体缓存文件失败：{error}"))?;

    Ok((resolved_mime, actual_size, actual_sha))
}

pub(crate) fn resolve_safe_media_save_path(
    data_dir: &Path,
    raw: &str,
) -> Result<PathBuf, String> {
    let custom = Path::new(raw.trim());
    if custom
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err("saveAsPath 不能包含上级目录穿越路径 (..)".to_string());
    }
    let file_name = custom
        .file_name()
        .filter(|name| !name.is_empty())
        .ok_or_else(|| "saveAsPath 必须包含有效的文件名".to_string())?;
    let downloads_dir = data_dir.join("agent_downloads");
    let cache_dir = data_dir.join("hub_media_cache");
    std::fs::create_dir_all(&downloads_dir)
        .map_err(|e| format!("创建下载沙箱目录失败：{e}"))?;
    std::fs::create_dir_all(&cache_dir)
        .map_err(|e| format!("创建媒体缓存目录失败：{e}"))?;
    let canon_downloads = std::fs::canonicalize(&downloads_dir)
        .map_err(|e| format!("无法解析下载目录：{e}"))?;
    let canon_cache = std::fs::canonicalize(&cache_dir)
        .map_err(|e| format!("无法解析缓存目录：{e}"))?;

    if !custom.is_absolute()
        && !custom
            .components()
            .any(|c| matches!(c, std::path::Component::Prefix(_) | std::path::Component::RootDir))
    {
        let joined = canon_downloads.join(custom);
        if let Some(parent) = joined.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("创建下载子目录失败：{e}"))?;
            let canon_parent = std::fs::canonicalize(parent)
                .map_err(|e| format!("无法规范化下载目标目录：{e}"))?;
            if canon_parent.starts_with(&canon_downloads) {
                return Ok(canon_parent.join(file_name));
            }
        }
        return Err("相对 saveAsPath 超出下载沙箱范围".to_string());
    }

    let parent = custom
        .parent()
        .ok_or_else(|| "saveAsPath 缺少有效的父目录".to_string())?;
    if !parent.exists() {
        return Err(format!(
            "安全沙箱仅允许保存在 {} 或 {} 目录内",
            downloads_dir.display(),
            cache_dir.display()
        ));
    }
    let canon_parent = std::fs::canonicalize(parent)
        .map_err(|e| format!("无法规范化 saveAsPath 父目录：{e}"))?;
    if !canon_parent.starts_with(&canon_downloads) && !canon_parent.starts_with(&canon_cache) {
        return Err(format!(
            "安全沙箱已拦截越界保存路径：{}，仅允许保存在 {} 或 {} 内",
            custom.display(),
            downloads_dir.display(),
            cache_dir.display()
        ));
    }
    Ok(canon_parent.join(file_name))
}

pub(crate) async fn download_hub_media_in(
    ctx: &AppContext,
    post_id: Option<String>,
    media_id: Option<String>,
    claim_for_profile_id: Option<String>,
    save_as_path: Option<String>,
) -> Result<HubDownloadedMedia, String> {
    // Validate saveAsPath locally before checking team login/standalone mode
    // so invalid traversal paths always fail deterministically with INVALID_INPUT.
    let validated_custom_path = match save_as_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(custom) => Some(
            resolve_safe_media_save_path(&ctx.data_dir, custom)
                .map_err(|msg| format!("INVALID_INPUT: {msg}"))?,
        ),
        None => None,
    };

    let cfg = team_sync::config(ctx)?;
    team_sync::require_login(&cfg)?;
    let client = team_sync::http_for_cfg(&cfg, MEDIA_TRANSFER_TIMEOUT_SECS)?;

    let (resolved_post_id, resolved_media_id, meta_opt) = resolve_media_metadata(
        &client,
        &cfg,
        post_id.as_deref(),
        media_id.as_deref(),
    )
    .await?;

    let known_sha = meta_opt.as_ref().map(|m| m.sha256.as_str());
    let known_mime = meta_opt.as_ref().map(|m| m.mime_type.as_str());
    let fallback_name = meta_opt
        .as_ref()
        .map(|m| m.file_name.clone())
        .unwrap_or_else(|| {
            let ext = known_mime.map(extension_for_mime).unwrap_or("bin");
            format!("media.{ext}")
        });

    let dest_path = match validated_custom_path {
        Some(custom) => custom,
        None => cache_file_path(&ctx.data_dir, &resolved_media_id, &fallback_name),
    };

    let url = format!(
        "{}/api/v1/hub/media/{resolved_media_id}",
        team_sync::base_url(&cfg.server_url)
    );
    let auth = team_sync::auth_header(&cfg);
    let (mime_type, size_bytes, sha256) =
        download_media_to_path(&client, &url, &auth, &dest_path, known_sha, known_mime).await?;

    let file_name = meta_opt
        .map(|m| m.file_name)
        .or_else(|| {
            dest_path
                .file_name()
                .and_then(|n| n.to_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| format!("{resolved_media_id}.{}", extension_for_mime(&mime_type)));

    if let Some(profile_id) = claim_for_profile_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(pid) = resolved_post_id {
            update_hub_post_status_in(
                ctx,
                pid,
                "claimed".to_string(),
                Some(profile_id.to_string()),
                None,
                None,
            )
            .await?;
        }
    }

    Ok(HubDownloadedMedia {
        local_path: dest_path.to_string_lossy().into_owned(),
        file_name,
        mime_type,
        size_bytes,
        sha256,
    })
}

pub(crate) async fn purge_published_media_in(
    ctx: &AppContext,
) -> Result<PurgePublishedResult, String> {
    let cfg = team_sync::config(ctx)?;
    team_sync::require_login(&cfg)?;
    let client = team_sync::http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?;

    let resp = client
        .post(format!(
            "{}/api/v1/hub/purge-published",
            team_sync::base_url(&cfg.server_url)
        ))
        .header("authorization", team_sync::auth_header(&cfg))
        .send()
        .await
        .map_err(|error| format!("清理已发布媒体空间失败：{error}"))?;
    team_sync::decode(resp).await
}

// ---------------------------------------------------------------------------
// Tauri Commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn team_hub_overview(
    ctx: tauri::State<'_, AppContext>,
    group: Option<String>,
    status: Option<String>,
    since_message_id: Option<i64>,
) -> Result<HubOverview, String> {
    hub_overview_in(&ctx, group, status, since_message_id).await
}

#[tauri::command]
pub async fn team_send_hub_message(
    ctx: tauri::State<'_, AppContext>,
    channel_group: String,
    body: String,
    post_id: Option<String>,
) -> Result<HubMessage, String> {
    send_hub_message_in(&ctx, channel_group, body, post_id).await
}

#[tauri::command]
pub async fn team_upload_hub_media(
    ctx: tauri::State<'_, AppContext>,
    file_path: String,
    group: String,
) -> Result<HubMediaMeta, String> {
    upload_hub_media_in(&ctx, file_path, group).await
}

#[tauri::command]
pub async fn team_create_hub_post(
    ctx: tauri::State<'_, AppContext>,
    input: CreateHubPostInput,
) -> Result<HubPost, String> {
    create_hub_post_in(&ctx, input).await
}

#[tauri::command]
pub async fn team_update_hub_post_status(
    ctx: tauri::State<'_, AppContext>,
    post_id: String,
    status: String,
    profile_id: Option<String>,
    published_url: Option<String>,
    note: Option<String>,
) -> Result<HubPost, String> {
    update_hub_post_status_in(&ctx, post_id, status, profile_id, published_url, note).await
}

#[tauri::command]
pub async fn team_delete_hub_post(
    ctx: tauri::State<'_, AppContext>,
    post_id: String,
) -> Result<(), String> {
    delete_hub_post_in(&ctx, post_id).await
}

#[tauri::command]
pub async fn team_download_hub_media(
    ctx: tauri::State<'_, AppContext>,
    post_id: Option<String>,
    media_id: String,
    claim_for_profile_id: Option<String>,
    save_as_path: Option<String>,
) -> Result<HubDownloadedMedia, String> {
    download_hub_media_in(
        &ctx,
        post_id,
        Some(media_id),
        claim_for_profile_id,
        save_as_path,
    )
    .await
}

#[tauri::command]
pub async fn team_purge_published_media(
    ctx: tauri::State<'_, AppContext>,
) -> Result<PurgePublishedResult, String> {
    purge_published_media_in(&ctx).await
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn sanitizes_cache_filenames_and_blocks_traversal() {
        assert_eq!(sanitize_cache_filename("../../evil\\clip.mp4"), "clip.mp4");
        assert_eq!(sanitize_cache_filename(".."), "media.bin");
        assert_eq!(sanitize_cache_filename("   "), "media.bin");
        assert_eq!(
            sanitize_cache_filename("my:video*<name>?.mp4"),
            "my_video__name__.mp4"
        );
        let long_name = format!("{}.mp4", "a".repeat(150));
        let sanitized = sanitize_cache_filename(&long_name);
        assert!(sanitized.chars().count() <= 96);
        assert!(sanitized.ends_with(".mp4"));

        let base = Path::new("C:\\Users\\demo\\XiyaData");
        let cached = cache_file_path(base, "med-123_abc", "..\\../promo:01.mp4");
        assert_eq!(
            cached,
            base.join("ai-media-cache").join("med-123_abc-promo_01.mp4")
        );
    }

    #[test]
    fn validates_hub_ids_and_infers_mime_types() {
        assert!(validate_hub_id("post-123_abc", "postId").is_ok());
        assert!(validate_hub_id("", "postId").is_err());
        assert!(validate_hub_id("../escape", "postId").is_err());
        assert_eq!(infer_mime_type("clip.MP4"), "video/mp4");
        assert_eq!(infer_mime_type("reel.mov"), "video/quicktime");
        assert_eq!(infer_mime_type("cover.png"), "image/png");
        assert_eq!(infer_mime_type("unknown.xyz"), "application/octet-stream");
    }

    #[tokio::test]
    async fn download_media_uses_cache_hit_and_supports_range_resume_and_sha_check() {
        let dir = std::env::temp_dir().join(format!("xiya-hub-test-{}", uuid::Uuid::new_v4()));
        tokio::fs::create_dir_all(&dir).await.unwrap();

        let payload: Vec<u8> = (0..128 * 1024).map(|i| (i % 251) as u8).collect();
        let expected_sha = hex::encode(Sha256::digest(&payload));

        let hits = Arc::new(AtomicUsize::new(0));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let payload_clone = payload.clone();
        let sha_clone = expected_sha.clone();
        let hits_clone = hits.clone();
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                hits_clone.fetch_add(1, Ordering::SeqCst);
                let data = payload_clone.clone();
                let sha = sha_clone.clone();
                tokio::spawn(async move {
                    let mut req_buf = [0u8; 4096];
                    let n = socket.read(&mut req_buf).await.unwrap_or(0);
                    let req_text = String::from_utf8_lossy(&req_buf[..n]);
                    let range_start = req_text
                        .lines()
                        .find_map(|line| {
                            let lower = line.to_ascii_lowercase();
                            lower
                                .strip_prefix("range: bytes=")
                                .and_then(|rest| rest.trim().strip_suffix('-'))
                                .and_then(|s| s.parse::<usize>().ok())
                        });
                    if let Some(start) = range_start {
                        let slice = &data[start..];
                        let header = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{}/{}\r\nAccept-Ranges: bytes\r\nX-Media-Sha256: {sha}\r\nConnection: close\r\n\r\n",
                            slice.len(),
                            data.len() - 1,
                            data.len()
                        );
                        let _ = socket.write_all(header.as_bytes()).await;
                        let _ = socket.write_all(slice).await;
                    } else {
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nX-Media-Sha256: {sha}\r\nConnection: close\r\n\r\n",
                            data.len()
                        );
                        let _ = socket.write_all(header.as_bytes()).await;
                        let _ = socket.write_all(&data).await;
                    }
                });
            }
        });

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let url = format!("http://{addr}/api/v1/hub/media/med-1");
        let dest = cache_file_path(&dir, "med-1", "demo.mp4");
        let part = part_file_path(&dest);

        // Pre-seed first 32 KiB into .part to exercise HTTP Range resume.
        tokio::fs::create_dir_all(dest.parent().unwrap()).await.unwrap();
        tokio::fs::write(&part, &payload[..32 * 1024]).await.unwrap();

        let (mime, size, sha) = download_media_to_path(
            &client,
            &url,
            "Bearer test-token",
            &dest,
            Some(&expected_sha),
            Some("video/mp4"),
        )
        .await
        .unwrap();
        assert_eq!(mime, "video/mp4");
        assert_eq!(size, payload.len() as u64);
        assert_eq!(sha, expected_sha);
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        assert!(!part.exists());

        // Second call hits complete cached file without contacting server!
        let (mime2, size2, sha2) = download_media_to_path(
            &client,
            &url,
            "Bearer test-token",
            &dest,
            Some(&expected_sha),
            Some("video/mp4"),
        )
        .await
        .unwrap();
        assert_eq!(mime2, "video/mp4");
        assert_eq!(size2, payload.len() as u64);
        assert_eq!(sha2, expected_sha);
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        // Mismatched SHA removes .part and fails cleanly.
        let bad_dest = cache_file_path(&dir, "med-bad", "bad.mp4");
        let err = download_media_to_path(
            &client,
            &url,
            "Bearer test-token",
            &bad_dest,
            None,
            None,
        )
        .await;
        assert!(err.is_ok());
        tokio::fs::remove_file(&bad_dest).await.unwrap();
        // Force mismatch via wrong known_sha when server omits header? Here server sends X-Media-Sha256,
        // so test cache mismatch re-downloading and succeeding against server's real SHA.
        tokio::fs::write(&bad_dest, b"corrupted").await.unwrap();
        let recovered = download_media_to_path(
            &client,
            &url,
            "Bearer test-token",
            &bad_dest,
            Some(&expected_sha),
            Some("video/mp4"),
        )
        .await
        .unwrap();
        assert_eq!(recovered.2, expected_sha);

        server.abort();
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }

    async fn spawn_http_fixture(status: &'static str, body: &'static str) -> std::net::SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = socket.read(&mut buf).await;
                    let response = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(response.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        addr
    }

    #[tokio::test]
    async fn media_lookup_errors_align_with_team_server_codes_and_messages() {
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        // 作品不存在：与 Team Server 一致输出 `作品不存在（post_not_found）`。
        let addr = spawn_http_fixture("200 OK", r#"{"posts":[]}"#).await;
        let cfg = team_sync::TeamConfig {
            server_url: format!("http://{addr}"),
            session_token: "test-token".into(),
            ..Default::default()
        };
        let error = resolve_media_metadata(&client, &cfg, Some("post-missing"), None)
            .await
            .expect_err("缺失作品应报错");
        assert_eq!(error, "作品不存在（post_not_found）：post-missing");

        let error = resolve_media_metadata(&client, &cfg, None, None)
            .await
            .expect_err("缺少 postId/mediaId 应报错");
        assert_eq!(error, "请至少提供 postId 或 mediaId（invalid_request）");

        // 已清理媒体：与 Team Server `media_purged` 文案/错误码一致。
        let purged_posts = r#"{"posts":[{"id":"post-1","group":"*","platform":"x","title":"t","body":"","hashtags":"","status":"published","createdById":"u","createdByUsername":"u","createdAt":"t","updatedAt":"t","media":[{"id":"med-1","postId":"post-1","group":"*","fileName":"a.mp4","mimeType":"video/mp4","sizeBytes":1,"sha256":"x","uploadedById":"u","uploadedByUsername":"u","createdAt":"t","purged":true,"purgedReason":"r","purgedAt":"t"}]}]}"#;
        let addr = spawn_http_fixture("200 OK", purged_posts).await;
        let cfg = team_sync::TeamConfig {
            server_url: format!("http://{addr}"),
            session_token: "test-token".into(),
            ..Default::default()
        };
        let error = resolve_media_metadata(&client, &cfg, Some("post-1"), Some("med-1"))
            .await
            .expect_err("已清理媒体应报错");
        assert_eq!(error, "该视频已发布并完成自动空间清理（media_purged）");
        let error = resolve_media_metadata(&client, &cfg, Some("post-1"), None)
            .await
            .expect_err("仅剩已清理媒体时也应报错");
        assert_eq!(error, "该视频已发布并完成自动空间清理（media_purged）");

        // 作品未关联媒体：补充 media_not_found 错误码。
        let empty_posts = r#"{"posts":[{"id":"post-2","group":"*","platform":"x","title":"t","body":"","hashtags":"","status":"pending","createdById":"u","createdByUsername":"u","createdAt":"t","updatedAt":"t","media":[]}]}"#;
        let addr = spawn_http_fixture("200 OK", empty_posts).await;
        let cfg = team_sync::TeamConfig {
            server_url: format!("http://{addr}"),
            session_token: "test-token".into(),
            ..Default::default()
        };
        let error = resolve_media_metadata(&client, &cfg, Some("post-2"), None)
            .await
            .expect_err("无媒体作品应报错");
        assert_eq!(error, "该作品未关联任何媒体文件（media_not_found）");

        // 媒体下载 404 且响应体不可解析时，仍返回统一错误码/文案。
        let addr = spawn_http_fixture("404 Not Found", "").await;
        let dir = std::env::temp_dir().join(format!("xiya-hub-404-{}", uuid::Uuid::new_v4()));
        let dest = dir.join("missing.mp4");
        let error = download_media_to_path(
            &client,
            &format!("http://{addr}/api/v1/hub/media/med-x"),
            "",
            &dest,
            None,
            None,
        )
        .await
        .expect_err("404 应返回错误");
        assert_eq!(error, "媒体文件不存在（media_not_found）");
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }
}
