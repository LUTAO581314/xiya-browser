use std::time::Duration;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Bytes;
use hyper::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, HOST, ORIGIN, WWW_AUTHENTICATE};
use hyper::{HeaderMap, Method, Request, Response, StatusCode};
use serde_json::{json, Map, Value};
use subtle::ConstantTimeEq;
use tauri::{AppHandle, Emitter, Manager, State};
use crate::launcher::list_running_sessions;
use crate::models::{Profile, RunningSessionView};
use crate::AppContext;

use super::{
    Settings,
};

pub(super) fn new_token() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

pub(super) fn authorized(headers: &HeaderMap, token: &str) -> bool {
    if headers.get_all(AUTHORIZATION).iter().count() != 1 {
        return false;
    }
    let supplied = headers
        .get(AUTHORIZATION)
        .and_then(|header| header.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .unwrap_or_default();
    !token.is_empty() && bool::from(supplied.as_bytes().ct_eq(token.as_bytes()))
}

pub(super) fn loopback_authority(input: &str) -> Option<String> {
    let (host, port) = input.rsplit_once(':')?;
    let host = host.to_ascii_lowercase();
    if !matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]")
        || !port.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let port = port.parse::<u16>().ok().filter(|port| *port != 0)?;
    Some(format!("{host}:{port}"))
}

pub(super) fn loopback_origin(input: &str) -> Option<String> {
    let (scheme, authority) = input.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if !matches!(scheme.as_str(), "http" | "https") {
        return None;
    }
    Some(format!("{scheme}://{}", loopback_authority(authority)?))
}

pub(super) fn checked_allowlist(
    entries: Vec<String>,
    normalize: fn(&str) -> Option<String>,
) -> Result<Vec<String>, String> {
    if entries.len() > 16 {
        return Err("每个可信本机来源列表最多允许 16 项".into());
    }
    let mut allowed = Vec::new();
    for entry in entries {
        let value = normalize(entry.trim()).ok_or(
            "可信本机来源必须为 localhost、127.0.0.1 或 [::1] 加明确端口；Origin 还需 http:// 或 https://",
        )?;
        if !allowed.contains(&value) {
            allowed.push(value);
        }
    }
    Ok(allowed)
}

pub(super) fn trusted_authority(headers: &HeaderMap, authority: &str, config: &Settings) -> bool {
    if headers.get_all(HOST).iter().count() != 1 || headers.get_all(ORIGIN).iter().count() > 1 {
        return false;
    }
    if headers
        .get("sec-fetch-site")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("cross-site"))
    {
        return false;
    }
    let host_allowed = headers.get(HOST).and_then(|value| value.to_str().ok())
        .and_then(loopback_authority)
        .is_some_and(|host| host == authority || config.allow_proxy_hosts.contains(&host));
    let origin_allowed = headers.get(ORIGIN).is_none_or(|value| {
        value.to_str().ok().and_then(loopback_origin).is_some_and(|origin| {
            origin == format!("http://{authority}") || config.allow_proxy_origins.contains(&origin)
        })
    });
    host_allowed && origin_allowed
}
