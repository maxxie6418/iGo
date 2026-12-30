//! An easy handle lives on the existing request worker. No shell, credential
//! arguments, cookie store or redirect. Shared endpoint parsing runs first.
use super::{CONNECTION, Endpoint, MAX_BYTES, Request, Result, TIMEOUT, active, status};
use curl::easy::{Easy, List};
use std::{cell::Cell, sync::atomic::AtomicBool, time::Duration};

fn network(e: curl::Error) -> &'static str {
    if e.is_operation_timedout() {
        TIMEOUT
    } else if e.is_ssl_connect_error() || e.is_peer_failed_verification() {
        "安全连接失败，请检查证书和服务地址"
    } else if e.is_couldnt_resolve_host() {
        "无法解析服务地址，请检查域名和网络"
    } else {
        CONNECTION
    }
}

pub(super) fn request_bytes(
    addr: &Endpoint,
    mut request: Request<'_>,
    cancel: &AtomicBool,
    mut consume: impl FnMut(&[u8]) -> Result<bool>,
) -> Result<()> {
    active(cancel)?;
    let (headers, body, timeout) = request.parts(addr);
    if body.as_ref().is_some_and(|data| data.len() > MAX_BYTES) {
        return Err("输入过长，请缩短内容或新建对话");
    }
    let scheme = if addr.secure { "https" } else { "http" };
    let host = if !addr.secure && addr.host == "localhost" {
        "127.0.0.1"
    } else {
        &addr.host
    };
    let mut client = Easy::new();
    client
        .url(&format!("{scheme}://{host}:{}{}", addr.port, addr.path))
        .map_err(network)?;
    if addr.local {
        client.proxy("").map_err(network)?;
    }
    client.follow_location(false).map_err(network)?;
    client
        .connect_timeout(Duration::from_secs(8))
        .map_err(network)?;
    client
        .timeout(Duration::from_secs(timeout))
        .map_err(network)?;
    client.low_speed_limit(1).map_err(network)?;
    client
        .low_speed_time(Duration::from_secs(45))
        .map_err(network)?;
    client.progress(true).map_err(network)?;
    client.useragent("iGo").map_err(network)?;
    if let Some(data) = body {
        client.post_fields_copy(&data).map_err(network)?;
    }
    let mut list = List::new();
    for header in headers.lines().chain(["Expect:"]) {
        list.append(header).map_err(network)?;
    }
    client.http_headers(list).map_err(network)?;

    let code = Cell::new(0);
    let mut location = String::new();
    let mut total = 0;
    let mut finished = None;
    let result = {
        let mut transfer = client.transfer();
        transfer
            .progress_function(|_, _, _, _| active(cancel).is_ok())
            .map_err(network)?;
        transfer
            .header_function(|line| {
                if line.starts_with(b"HTTP/") {
                    location.clear();
                    let n = std::str::from_utf8(line)
                        .ok()
                        .and_then(|s| s.split_ascii_whitespace().nth(1)?.parse::<u32>().ok());
                    code.set(n.unwrap_or(0));
                } else if (300..400).contains(&code.get())
                    && line.len() <= 16 * 1024
                    && let Ok(header) = std::str::from_utf8(line)
                    && let Some((key, value)) = header.split_once(':')
                    && key.eq_ignore_ascii_case("location")
                {
                    location = value.trim().to_owned();
                }
                true
            })
            .map_err(network)?;
        transfer
            .write_function(|part| {
                total += part.len();
                let outcome = active(cancel)
                    .and_then(|_| status(code.get()))
                    .and_then(|_| {
                        if total > request.limit() {
                            Err("服务响应过长，已停止接收")
                        } else {
                            consume(part)
                        }
                    });
                match outcome {
                    Ok(false) => Ok(part.len()),
                    // Stop immediately on a terminal event or error, even with a keepalive stream.
                    other => {
                        finished = Some(other.map(|_| ()));
                        Ok(0)
                    }
                }
            })
            .map_err(network)?;
        transfer.perform()
    };
    active(cancel)?;
    if (300..400).contains(&code.get()) {
        return request.redirect(code.get(), location);
    }
    if let Some(result) = finished {
        return result;
    }
    result.map_err(network)?;
    status(client.response_code().map_err(network)?)
}
