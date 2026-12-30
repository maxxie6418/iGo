//! Optional services. Call only after an explicit action on the worker thread.
//! Errors crossing the UI boundary never contain input, remote response or credentials.
mod baidu;
mod credentials;
pub mod google_cloud;
mod http;
pub(super) use http::{release_asset, release_feed};
mod response;
#[cfg(test)]
mod tests;
pub mod web_translate;

pub use baidu::{baidu, has_baidu_key, save_baidu_key, validate_baidu};

use serde_json::{Value, json};
use std::{
    net::IpAddr,
    sync::atomic::{AtomicBool, Ordering},
};

type Result<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "请填写有效的服务地址，不含凭据、查询参数或片段";
const STOPPED: &str = "已停止";
const FAILED: &str = "服务未返回有效结果，请检查地址和接口类型";

struct Endpoint {
    secure: bool,
    local: bool,
    host: String,
    port: u16,
    path: String,
}

impl Endpoint {
    fn parse(endpoint: &str) -> Result<Self> {
        if endpoint.is_empty() {
            return Err("请先在设置中填写服务地址");
        }
        if endpoint.len() > 2048 || endpoint.contains(['@', '\\', '#', '?', '%']) {
            return Err(INVALID);
        }
        let (scheme, rest) = endpoint.split_once("://").ok_or(INVALID)?;
        let secure = match scheme.to_ascii_lowercase().as_str() {
            "https" => true,
            "http" => false,
            _ => return Err(INVALID),
        };
        let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let (host, port) = match authority.rsplit_once(':') {
            Some((h, p)) if !authority.ends_with(']') => {
                if !p.bytes().all(|c| c.is_ascii_digit()) {
                    return Err(INVALID);
                }
                (h, p.parse::<u16>().map_err(|_| INVALID)?)
            }
            _ => (authority, if secure { 443 } else { 80 }),
        };
        if port == 0
            || host.len() > 253
            || path.contains("//")
            || path.split('/').any(|s| matches!(s, "." | ".."))
            || !path
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"/-_.~:".contains(&c))
        {
            return Err(INVALID);
        }
        let host = host.to_ascii_lowercase();
        let local = if let Some(ip) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
            ip.parse::<std::net::Ipv6Addr>()
                .map_err(|_| INVALID)?
                .is_loopback()
        } else if let Ok(ip) = host.parse::<IpAddr>() {
            if ip.is_ipv6() {
                return Err(INVALID);
            }
            ip.is_loopback()
        } else {
            if host.split('.').any(|part| {
                part.is_empty()
                    || part.len() > 63
                    || part.starts_with('-')
                    || part.ends_with('-')
                    || !part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            }) {
                return Err(INVALID);
            }
            host == "localhost"
        };
        if !secure && !local {
            return Err("远程服务必须使用 HTTPS，HTTP 仅限本机回环地址");
        }
        Ok(Self {
            secure,
            local,
            host,
            port,
            path: if path.is_empty() { "/" } else { path }.into(),
        })
    }

    fn chat(endpoint: &str, model: &str) -> Result<Self> {
        let mut addr = Self::parse(endpoint)?;
        if model.trim().is_empty()
            || model != model.trim()
            || model.chars().any(char::is_control)
            || model.len() > 256
        {
            return Err("请先在设置中填写有效的模型名称");
        }
        addr.path.truncate(addr.path.trim_end_matches('/').len());
        if addr.path.is_empty() {
            addr.path.push_str("/v1");
        }
        if !addr.path.ends_with("/chat/completions") {
            addr.path.push_str("/chat/completions");
        }
        Ok(addr)
    }
}

pub fn validate(endpoint: &str, model: &str) -> Result<()> {
    Endpoint::chat(endpoint, model).map(|_| ())
}

pub fn validate_cloud(endpoint: &str) -> Result<()> {
    Endpoint::parse(endpoint).map(|_| ())
}

/// Empty means explicit deletion. An unchanged password field should skip this call.
pub fn save_key(endpoint: &str, model: &str, key: &str) -> Result<()> {
    credentials::save(&Endpoint::chat(endpoint, model)?, model, key)
}

pub fn has_key(endpoint: &str, model: &str) -> Result<bool> {
    Ok(!credentials::read(&Endpoint::chat(endpoint, model)?, model)?.is_empty())
}

fn active(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Acquire) {
        Err(STOPPED)
    } else {
        Ok(())
    }
}

pub fn stream(
    endpoint: &str,
    model: &str,
    messages: &[(&str, &str)],
    cancel: &AtomicBool,
    emit: impl FnMut(&str),
) -> Result<()> {
    active(cancel)?;
    let addr = Endpoint::chat(endpoint, model)?;
    let key = credentials::read(&addr, model)?;
    if !addr.local && key.is_empty() {
        return Err("请先为当前服务地址和模型保存密钥");
    }
    request_chat(&addr, model, messages, cancel, &key, emit)
}

fn request_chat(
    addr: &Endpoint,
    model: &str,
    messages: &[(&str, &str)],
    cancel: &AtomicBool,
    key: &str,
    mut emit: impl FnMut(&str),
) -> Result<()> {
    if messages.is_empty()
        || messages
            .iter()
            .any(|(role, _)| !matches!(*role, "user" | "assistant" | "system"))
    {
        return Err("请检查对话内容");
    }
    let messages: Vec<_> = messages
        .iter()
        .map(|(role, content)| json!({"role":role,"content":content}))
        .collect();
    let body = json!({"model":model, "messages":messages, "stream":true});
    let mut parser = response::Answer::default();
    // Several events can be buffered in one read when the first action is Stop.
    let mut deliver = |part: &str| {
        if !cancel.load(Ordering::Acquire) {
            emit(part);
        }
    };
    http::post(addr, key, body, cancel, |bytes| {
        parser.feed(bytes, &mut deliver)
    })?;
    active(cancel)?;
    parser.finish(&mut deliver)?;
    active(cancel)
}

pub fn translate(
    endpoint: &str,
    text: &str,
    source: &str,
    target: &str,
    cancel: &AtomicBool,
) -> Result<String> {
    active(cancel)?;
    let addr = Endpoint::parse(endpoint)?;
    if !matches!((source, target), ("en", "zh") | ("zh", "en")) || text.trim().is_empty() {
        return Err("仅支持中英互译，请检查原文和方向");
    }
    let body = json!({"q":text, "source":source, "target":target, "format":"text"});
    let mut data = Vec::new();
    http::post(&addr, "", body, cancel, |bytes| {
        data.extend_from_slice(bytes);
        Ok(false)
    })?;
    active(cancel)?;
    let reply: Value = serde_json::from_slice(&data).map_err(|_| FAILED)?;
    reply["translatedText"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .ok_or(FAILED)
}
