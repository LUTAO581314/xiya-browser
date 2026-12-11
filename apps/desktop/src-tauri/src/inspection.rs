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
}
