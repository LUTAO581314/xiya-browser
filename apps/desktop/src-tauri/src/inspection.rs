use reqwest::Url;
use serde::Serialize;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Status {
    Unknown,
    Online,
    NeedsLogin,
    Checkpoint,
    Restricted,
}

impl Status {
    pub(crate) fn needs_human(self) -> bool {
        self >= Self::NeedsLogin
    }

    pub(crate) fn reason(self) -> &'static str {
        match self {
            Self::Unknown => "未找到足以确认登录状态的页面信息",
            Self::Online => "匹配了配置的已登录页面标题",
            Self::NeedsLogin => "页面要求人工登录",
            Self::Checkpoint => "页面要求安全验证",
            Self::Restricted => "页面显示账号限制",
        }
    }
}

pub(crate) fn check_success_title(input: &str) -> Result<&str, String> {
    let trimmed = input.trim();
    if trimmed.chars().count() > 160 || trimmed.chars().any(char::is_control) {
        return Err("已登录页面标题最多 160 个字符，且不能包含控制字符".into());
    }
    Ok(trimmed)
}

pub(crate) fn classify(
    url: &Url,
    title: &str,
    expected: &Url,
    success_title: &str,
    custom_challenges: &[String],
) -> Status {
    if !matches!(url.scheme(), "http" | "https") || url.origin() != expected.origin() {
        return Status::Unknown;
    }
    let title = title.trim().to_lowercase();
    let path = url.path().to_ascii_lowercase();
    let segments = path.split('/');
    if ["account suspended", "account disabled", "账号已封禁", "账号已停用"]
        .iter()
        .any(|marker| title.contains(marker))
    {
        return Status::Restricted;
    }
    if segments.clone().any(|part| matches!(part, "checkpoint" | "captcha" | "verify" | "challenge"))
        || ["captcha", "security check", "安全验证", "验证码"].iter().any(|marker| title.contains(marker))
    {
        return Status::Checkpoint;
    }
    if segments.clone().any(|part| matches!(part, "login" | "signin" | "sign-in" | "log-in"))
        || ["login", "log in", "sign in", "登录", "请登录"].contains(&title.as_str())
    {
        return Status::NeedsLogin;
    }
    if custom_challenges.iter().any(|marker| title.contains(marker) || path.contains(marker)) {
        return Status::Checkpoint;
    }
    if !success_title.is_empty() && title == success_title.to_lowercase() {
        return Status::Online;
    }
    Status::Unknown
}

/// 跨域名/重定向场景下的实时页面异常检测（用于 AI 控号风控熔断，不改变原有 `classify` 语义）。
pub(crate) fn classify_live_anomaly(
    url: &str,
    title: &str,
    text_sample: &str,
) -> Option<(Status, String)> {
    let url_lower = url.trim().to_ascii_lowercase();
    let title_lower = title.trim().to_ascii_lowercase();
    let body_lower = text_sample.trim().to_ascii_lowercase();
    let combined = format!("{title_lower}\n{body_lower}");

    // 1. 封号 / 限制状态
    for marker in [
        "account suspended",
        "account disabled",
        "account banned",
        "account has been disabled",
        "permanently suspended",
        "账号已封禁",
        "账号已停用",
        "账号已被封",
        "违规封禁",
    ] {
        if combined.contains(marker) {
            return Some((
                Status::Restricted,
                format!("检测到账号受限/封禁提示（{marker}）"),
            ));
        }
    }

    // 2. 人机验证 / Turnstile / 滑块 / 2FA / 短信 / 频控弹窗
    //    高精确度指纹短语允许命中正文；常见词汇（captcha/two-factor/rate limit/安全验证）
    //    仅匹配标题与挑战路由，避免普通科普/账号设置正文误触 NEEDS_HUMAN_TAKEOVER。
    for (marker, label) in [
        ("cf-turnstile", "Cloudflare Turnstile 人机验证"),
        ("verify you are human", "人机身份校验"),
        ("checking your browser", "浏览器风控质检页"),
        ("challenges.cloudflare.com", "Cloudflare Challenge"),
        ("arkoselabs", "Arkose Labs 挑战"),
        ("funcaptcha", "FunCaptcha 挑战"),
        ("slide to verify", "滑块验证"),
        ("滑块验证", "滑块安全验证"),
        ("拖动滑块", "滑块安全验证"),
        ("请完成安全验证", "安全验证挑战"),
        ("authenticator code", "身份验证器动态码"),
        ("enter the code sent to", "手机/邮箱验证码"),
        ("too many requests", "请求频次超限提示"),
        ("unusual traffic", "异常流量验证"),
        ("temporarily blocked", "临时访问受限"),
        ("请求过于频繁", "请求频次超限提示"),
        ("操作太频繁", "操作频次超限提示"),
    ] {
        if combined.contains(marker) || url_lower.contains(marker) {
            return Some((Status::Checkpoint, format!("检测到{label}")));
        }
    }

    for (marker, label) in [
        ("recaptcha", "reCAPTCHA 验证码"),
        ("hcaptcha", "hCaptcha 验证码"),
        ("captcha", "图形/交互验证码"),
        ("two-factor", "两步验证 (2FA)"),
        ("sms verification", "短信验证码"),
        ("rate limit", "平台频控限制弹窗"),
        ("人机验证", "人机安全验证"),
        ("安全验证", "安全验证挑战"),
        ("两步验证", "两步验证 (2FA)"),
        ("短信验证码", "短信验证码"),
        ("请稍后再试", "平台频控提示"),
    ] {
        if title_lower.contains(marker) || url_lower.contains(marker) {
            return Some((Status::Checkpoint, format!("检测到{label}")));
        }
    }

    if url_lower.contains("/checkpoint")
        || url_lower.contains("/challenge")
        || url_lower.contains("/captcha")
        || url_lower.contains("/verify")
    {
        return Some((
            Status::Checkpoint,
            "页面跳转至安全验证/Checkpoint 路由".to_string(),
        ));
    }

    // 3. 登录态掉线 / 被强制登出
    if url_lower.contains("/login")
        || url_lower.contains("/signin")
        || url_lower.contains("/sign-in")
        || url_lower.contains("/log-in")
        || url_lower.contains("/accounts/login")
        || url_lower.contains("/auth/login")
    {
        return Some((Status::NeedsLogin, "页面已跳转至登录页，登录态可能失效".to_string()));
    }

    for marker in [
        "session expired",
        "please log in",
        "login required",
        "登录已过期",
        "请重新登录",
    ] {
        if combined.contains(marker) {
            return Some((
                Status::NeedsLogin,
                format!("检测到登录态失效提示（{marker}）"),
            ));
        }
    }
    for title_marker in ["请先登录", "扫码登录"] {
        if title_lower.contains(title_marker) {
            return Some((
                Status::NeedsLogin,
                format!("检测到登录态失效提示（{title_marker}）"),
            ));
        }
    }
    if ["login", "log in", "sign in", "登录", "请登录"].contains(&title_lower.as_str()) {
        return Some((Status::NeedsLogin, "页面标题要求重新登录".to_string()));
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_only_confirmed_states_without_query_parameters() {
        let site = Url::parse("https://service.example/").unwrap();
        let cases = [
            ("https://service.example/home", "Dashboard", Status::Online),
            ("https://service.example/login", "Welcome", Status::NeedsLogin),
            ("https://service.example/checkpoint", "Dashboard", Status::Checkpoint),
            ("https://service.example/home", "Account suspended", Status::Restricted),
            ("https://service.example/help?next=/login#captcha", "Help", Status::Unknown),
            ("https://other.example/home", "Dashboard", Status::Unknown),
            ("chrome-error://chromewebdata/", "Dashboard", Status::Unknown),
        ];
        for (url, title, status) in cases {
            assert_eq!(classify(&Url::parse(url).unwrap(), title, &site, "Dashboard", &[]), status);
        }
        assert_eq!(classify(&site, "Dashboard", &site, "", &[]), Status::Unknown);
    }

    #[test]
    fn classify_live_anomaly_detects_cross_domain_challenges_and_bans() {
        assert_eq!(
            classify_live_anomaly("https://challenges.cloudflare.com/turnstile", "Just a moment...", "Verify you are human")
                .map(|(s, _)| s),
            Some(Status::Checkpoint)
        );
        assert_eq!(
            classify_live_anomaly("https://accounts.example.com/auth/login", "Welcome", "")
                .map(|(s, _)| s),
            Some(Status::NeedsLogin)
        );
        assert_eq!(
            classify_live_anomaly("https://example.com/notice", "Notice", "Your account has been disabled for policy violations")
                .map(|(s, _)| s),
            Some(Status::Restricted)
        );
        // Normal article/settings body mentioning 2FA or rate limits must not falsely lock out agent.
        assert_eq!(
            classify_live_anomaly(
                "https://example.com/settings/security",
                "Security Settings",
                "Enable two-factor authentication or learn about API rate limit documentation"
            ),
            None
        );
        assert_eq!(
            classify_live_anomaly("https://example.com/feed", "Home Feed", "Welcome back!"),
            None
        );
    }
}
