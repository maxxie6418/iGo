//! One request per action. The caller waits on its own worker, so an
//! in-flight DNS lookup, first byte or delayed next chunk can also be cancelled.
#[cfg(windows)]
use super::STOPPED;
use super::{Endpoint, FAILED, Result, Value, active};
#[cfg(target_os = "macos")]
#[path = "../macos/transfer.rs"]
mod transfer;
#[cfg(target_os = "macos")]
use std::sync::atomic::AtomicBool;
#[cfg(windows)]
use std::{
    cell::UnsafeCell,
    ffi::c_void,
    ptr::{null, null_mut},
    sync::{
        atomic::AtomicBool,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    time::{Duration, Instant},
};
#[cfg(target_os = "macos")]
use transfer::request_bytes;
#[cfg(windows)]
use windows_sys::Win32::{Foundation::GetLastError, Networking::WinHttp::*};

const MAX_BYTES: usize = 2 * 1024 * 1024;
#[cfg(windows)]
const CHUNK: usize = 8192;
const CONNECTION: &str = "无法连接服务，请检查网络和地址";
pub(super) const LIMITED: &str = "服务限流或额度不足，请稍后重试";
const TIMEOUT: &str = "等待服务超时，请稍后重试";

pub(super) const REDIRECT: &str = "服务请求重定向，请填写最终地址";

fn status(code: u32) -> Result<()> {
    match code {
        200..=299 => Ok(()),
        300..=399 => Err(REDIRECT),
        401 | 403 => Err("服务拒绝访问，请检查权限和密钥"),
        402 => Err("服务账户余额不足（HTTP 402），请充值或切换服务"),
        404 | 405 => Err("请检查服务地址、接口路径和模型名称"),
        408 | 504 => Err(TIMEOUT),
        429 => Err(LIMITED),
        500..=599 => Err("服务暂不可用，请稍后重试"),
        _ => Err("服务拒绝请求，请检查接口配置和输入长度"),
    }
}

#[cfg(windows)]
fn network(code: u32) -> &'static str {
    match code {
        ERROR_WINHTTP_OPERATION_CANCELLED => STOPPED,
        ERROR_WINHTTP_TIMEOUT => TIMEOUT,
        ERROR_WINHTTP_SECURE_FAILURE | ERROR_WINHTTP_SECURE_FAILURE_PROXY => {
            "安全连接失败，请检查证书和服务地址"
        }
        ERROR_WINHTTP_NAME_NOT_RESOLVED => "无法解析服务地址，请检查域名和网络",
        _ => CONNECTION,
    }
}

#[cfg(windows)]
fn checked(ok: i32) -> Result<()> {
    if ok != 0 {
        Ok(())
    } else {
        // SAFETY: caller just received failure on this thread.
        Err(network(unsafe { GetLastError() }))
    }
}

#[cfg(windows)]
struct Handle(*mut c_void);
#[cfg(windows)]
impl Handle {
    fn new(ptr: *mut c_void) -> Result<Self> {
        if ptr.is_null() {
            // SAFETY: just failed to open this handle.
            Err(network(unsafe { GetLastError() }))
        } else {
            Ok(Self(ptr))
        }
    }

    fn set<T>(&self, option: u32, data: T) -> Result<()> {
        // SAFETY: option types are DWORD or DWORD_PTR; the API copies the value.
        checked(unsafe {
            WinHttpSetOption(
                self.0,
                option,
                (&raw const data).cast(),
                size_of::<T>() as u32,
            )
        })
    }

    fn status_code(&self) -> Result<u32> {
        let mut code = 0u32;
        let mut size = size_of::<u32>() as u32;
        // SAFETY: HEADERS_AVAILABLE has fired; numeric query writes a DWORD.
        checked(unsafe {
            WinHttpQueryHeaders(
                self.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                null(),
                (&raw mut code).cast(),
                &mut size,
                null_mut(),
            )
        })?;
        Ok(code)
    }

    fn location(&self) -> Result<String> {
        let mut data = vec![0u16; 16 * 1024];
        let mut size = (data.len() * 2) as u32;
        // SAFETY: WinHTTP writes at most the supplied byte count, returning
        // the header length in bytes without the trailing NUL.
        checked(unsafe {
            WinHttpQueryHeaders(
                self.0,
                WINHTTP_QUERY_LOCATION,
                null(),
                data.as_mut_ptr().cast(),
                &mut size,
                null_mut(),
            )
        })?;
        String::from_utf16(&data[..size as usize / 2]).map_err(|_| REDIRECT)
    }
}

#[cfg(windows)]
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: unique ownership. Closing the asynchronous request cancels I/O.
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}

// The OS may still be using buffers after cancellation. HANDLE_CLOSING owns
// their final release. Only the worker initiates reads, one at a time.
#[cfg(windows)]
struct Pending {
    tx: Sender<Result<usize>>,
    headers: Vec<u16>,
    body: Vec<u8>,
    read: UnsafeCell<[u8; CHUNK]>,
}

#[cfg(windows)]
unsafe extern "system" fn notify(
    _: *mut c_void,
    context: usize,
    event: u32,
    info: *mut c_void,
    size: u32,
) {
    if context == 0 {
        return;
    }
    let ptr = context as *mut Pending;
    if event == WINHTTP_CALLBACK_STATUS_HANDLE_CLOSING {
        // SAFETY: this is the last notification for the single request handle.
        drop(unsafe { Box::from_raw(ptr) });
        return;
    }
    let result = match event {
        WINHTTP_CALLBACK_STATUS_SENDREQUEST_COMPLETE
        | WINHTTP_CALLBACK_STATUS_HEADERS_AVAILABLE => Ok(0),
        WINHTTP_CALLBACK_STATUS_READ_COMPLETE => Ok(size as usize),
        WINHTTP_CALLBACK_STATUS_DATA_AVAILABLE if !info.is_null() => {
            // SAFETY: DATA_AVAILABLE points to the DWORD count for this callback.
            Ok(unsafe { *info.cast::<u32>() } as usize)
        }
        WINHTTP_CALLBACK_STATUS_REQUEST_ERROR if !info.is_null() => {
            // SAFETY: WinHTTP supplies this structure for REQUEST_ERROR.
            Err(network(unsafe {
                (*info.cast::<WINHTTP_ASYNC_RESULT>()).dwError
            }))
        }
        _ => return,
    };
    // SAFETY: until HANDLE_CLOSING, only the thread-safe sender is touched here.
    let _ = unsafe { &(*ptr).tx }.send(result);
}

#[cfg(windows)]
fn wait(rx: &Receiver<Result<usize>>, cancel: &AtomicBool, deadline: Instant) -> Result<usize> {
    loop {
        active(cancel)?;
        if Instant::now() >= deadline {
            return Err(TIMEOUT);
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(event) => {
                active(cancel)?;
                return event;
            }
            Err(RecvTimeoutError::Disconnected) => return Err(CONNECTION),
            Err(RecvTimeoutError::Timeout) => continue,
        }
    }
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn form(fields: &[(&str, &str)]) -> Vec<u8> {
    fn append(out: &mut Vec<u8>, data: &str) {
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        for b in data.bytes() {
            match b {
                b' ' => out.push(b'+'),
                b'-' | b'.' | b'_' | b'~' => out.push(b),
                b if b.is_ascii_alphanumeric() => out.push(b),
                _ => out.extend_from_slice(&[b'%', HEX[(b >> 4) as usize], HEX[(b & 15) as usize]]),
            }
        }
    }
    let mut out = Vec::new();
    for &(key, value) in fields {
        if !out.is_empty() {
            out.push(b'&');
        }
        append(&mut out, key);
        out.push(b'=');
        append(&mut out, value);
    }
    out
}

pub(super) fn post_form(
    url: &str,
    fields: &[(&str, &str)],
    cancel: &AtomicBool,
) -> Result<Vec<u8>> {
    unsigned(
        url,
        "application/x-www-form-urlencoded",
        form(fields),
        cancel,
    )
}

pub(super) fn post_json(url: &str, value: &Value, cancel: &AtomicBool) -> Result<Vec<u8>> {
    unsigned(
        url,
        "application/json",
        serde_json::to_vec(value).map_err(|_| FAILED)?,
        cancel,
    )
}

// Keep query strings out of user-supplied URLs. The only ones allowed are
// exact constants in the public translation adapters, with a fixed language pair.
fn unsigned_endpoint(url: &str) -> Result<Endpoint> {
    if let Some((base, _)) = url.split_once('?')
        && super::web_translate::valid_url(url)
    {
        let mut addr = Endpoint::parse(base)?;
        addr.path.push_str(&url[base.len()..]);
        return Ok(addr);
    }
    Endpoint::parse(url)
}

fn unsigned(url: &str, mime: &str, body: Vec<u8>, cancel: &AtomicBool) -> Result<Vec<u8>> {
    let addr = unsigned_endpoint(url)?;
    collect(
        &addr,
        Request::Post {
            mime,
            key: "",
            body,
        },
        cancel,
    )
}

// The update check accepts no user URL, credentials, query or payload.
pub(in crate::platform) fn release_feed() -> Result<Vec<u8>> {
    let addr = Endpoint::parse("https://github.com/maxxie6418/iGo/releases.atom")?;
    collect(&addr, Request::ReleaseFeed, &AtomicBool::new(false))
}

// Only a credential-free release asset GET may follow a single signed CDN link.
// Keep this separate from parsing configurable model and translation endpoints.
fn asset_redirect(url: &str) -> Result<Endpoint> {
    let (host, path) = url
        .strip_prefix("https://")
        .and_then(|s| s.split_once('/'))
        .ok_or(REDIRECT)?;
    if !matches!(
        host,
        "release-assets.githubusercontent.com"
            | "objects.githubusercontent.com"
            | "github-releases.githubusercontent.com"
    ) || path.is_empty()
        || url.len() > 16 * 1024
        || path.contains(['#', '\\'])
        || !path.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err(REDIRECT);
    }
    Ok(Endpoint {
        secure: true,
        local: false,
        host: host.into(),
        port: 443,
        path: format!("/{path}"),
    })
}

pub(in crate::platform) fn release_asset(
    tag: &str,
    name: &str,
    limit: usize,
    cancel: &AtomicBool,
    consume: impl FnMut(&[u8]) -> Result<bool>,
) -> Result<()> {
    let addr = Endpoint::parse(&format!(
        "https://github.com/maxxie6418/iGo/releases/download/{tag}/{name}"
    ))?;
    fetch_asset(&addr, limit, cancel, consume)
}

fn fetch_asset(
    addr: &Endpoint,
    limit: usize,
    cancel: &AtomicBool,
    mut consume: impl FnMut(&[u8]) -> Result<bool>,
) -> Result<()> {
    let mut location = None;
    request_bytes(
        addr,
        Request::Asset {
            limit,
            redirect: Some(&mut location),
        },
        cancel,
        &mut consume,
    )?;
    if let Some(url) = location {
        request_bytes(
            &asset_redirect(&url)?,
            Request::Asset {
                limit,
                redirect: None,
            },
            cancel,
            consume,
        )?;
    }
    Ok(())
}

#[test]
#[ignore = "live GitHub CDN smoke test with a small public checksum file"]
fn live_github_release_asset_redirect() {
    let addr = Endpoint::parse(
        "https://github.com/cli/cli/releases/download/v2.74.0/gh_2.74.0_checksums.txt",
    )
    .unwrap();
    let mut data = Vec::new();
    fetch_asset(&addr, 8192, &AtomicBool::new(false), |chunk| {
        data.extend_from_slice(chunk);
        Ok(false)
    })
    .unwrap();
    assert!(
        std::str::from_utf8(&data)
            .unwrap()
            .contains("gh_2.74.0_windows_amd64.zip")
    );
}

enum Request<'a> {
    Post {
        mime: &'a str,
        key: &'a str,
        body: Vec<u8>,
    },
    ReleaseFeed,
    Asset {
        limit: usize,
        redirect: Option<&'a mut Option<String>>,
    },
}

impl Request<'_> {
    fn limit(&self) -> usize {
        match self {
            Self::Asset { limit, .. } => *limit,
            _ => MAX_BYTES,
        }
    }

    fn redirect(&mut self, status: u32, location: String) -> Result<()> {
        if let Self::Asset {
            redirect: Some(target),
            ..
        } = self
            && matches!(status, 301 | 302 | 303 | 307 | 308)
            && !location.is_empty()
        {
            **target = Some(location);
            Ok(())
        } else {
            Err(REDIRECT)
        }
    }

    fn parts(&mut self, addr: &Endpoint) -> (String, Option<Vec<u8>>, u64) {
        match self {
            Self::Post { mime, key, body } => {
                (headers(addr, mime, key), Some(std::mem::take(body)), 180)
            }
            Self::ReleaseFeed => ("Accept: application/atom+xml\r\n".into(), None, 15),
            Self::Asset { .. } => ("Accept: application/octet-stream\r\n".into(), None, 900),
        }
    }
}

fn collect(addr: &Endpoint, request: Request<'_>, cancel: &AtomicBool) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    request_bytes(addr, request, cancel, |bytes| {
        data.extend_from_slice(bytes);
        Ok(false)
    })?;
    Ok(data)
}

pub(super) fn post(
    addr: &Endpoint,
    key: &str,
    body: Value,
    cancel: &AtomicBool,
    consume: impl FnMut(&[u8]) -> Result<bool>,
) -> Result<()> {
    let body = serde_json::to_vec(&body).map_err(|_| FAILED)?;
    request_bytes(
        addr,
        Request::Post {
            mime: "application/json",
            key,
            body,
        },
        cancel,
        consume,
    )
}

fn headers(addr: &Endpoint, mime: &str, key: &str) -> String {
    let mut headers =
        format!("Content-Type: {mime}\r\nAccept: application/json, text/event-stream\r\n");
    if !key.is_empty() {
        headers.push_str(
            if addr.secure
                && addr.port == 443
                && addr.host == super::google_cloud::HOST
                && addr.path == "/language/translate/v2"
            {
                "X-Goog-Api-Key: "
            } else if addr.host == "api.xiaomimimo.com" {
                "api-key: "
            } else {
                "Authorization: Bearer "
            },
        );
        headers.push_str(key);
        headers.push_str("\r\n");
    }
    headers
}

#[cfg(windows)]
fn request_bytes(
    addr: &Endpoint,
    mut kind: Request<'_>,
    cancel: &AtomicBool,
    mut consume: impl FnMut(&[u8]) -> Result<bool>,
) -> Result<()> {
    active(cancel)?;
    let (headers, body, timeout) = kind.parts(addr);
    let deadline = Instant::now() + Duration::from_secs(timeout);
    let verb = if body.is_some() {
        windows_sys::w!("POST")
    } else {
        windows_sys::w!("GET")
    };
    let body = body.unwrap_or_default();
    if body.len() > MAX_BYTES {
        return Err("输入过长，请缩短内容或新建对话");
    }
    let mode = if addr.local {
        WINHTTP_ACCESS_TYPE_NO_PROXY
    } else {
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY
    };
    let host = if addr.host == "localhost" && !addr.secure {
        "127.0.0.1"
    } else {
        &addr.host
    };
    let flags = if addr.secure { WINHTTP_FLAG_SECURE } else { 0 };

    // SAFETY: all input strings are NUL-terminated, and handles drop in reverse
    // order. These setup operations copy their parameters synchronously.
    let session = Handle::new(unsafe {
        WinHttpOpen(
            windows_sys::w!("iGo"),
            mode,
            null(),
            null(),
            WINHTTP_FLAG_ASYNC,
        )
    })?;
    checked(unsafe { WinHttpSetTimeouts(session.0, 5000, 8000, 15000, 45000) })?;
    let connection =
        Handle::new(unsafe { WinHttpConnect(session.0, wide(host).as_ptr(), addr.port, 0) })?;
    let request = Handle::new(unsafe {
        WinHttpOpenRequest(
            connection.0,
            verb,
            wide(&addr.path).as_ptr(),
            null(),
            null(),
            null(),
            flags,
        )
    })?;
    request.set(
        WINHTTP_OPTION_DISABLE_FEATURE,
        WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION,
    )?;
    request.set(
        WINHTTP_OPTION_REDIRECT_POLICY,
        WINHTTP_OPTION_REDIRECT_POLICY_NEVER,
    )?;

    let events = WINHTTP_CALLBACK_STATUS_HANDLE_CREATED
        | WINHTTP_CALLBACK_STATUS_HANDLE_CLOSING
        | WINHTTP_CALLBACK_STATUS_REQUEST_ERROR
        | WINHTTP_CALLBACK_STATUS_SENDREQUEST_COMPLETE
        | WINHTTP_CALLBACK_STATUS_HEADERS_AVAILABLE
        | WINHTTP_CALLBACK_STATUS_DATA_AVAILABLE
        | WINHTTP_CALLBACK_STATUS_READ_COMPLETE;
    // SAFETY: notify has WinHTTP's callback ABI. No parent callback was installed.
    if unsafe { WinHttpSetStatusCallback(request.0, Some(notify), events, 0) }.is_some() {
        return Err(CONNECTION);
    }

    let (tx, rx) = mpsc::channel();
    let pending = Box::new(Pending {
        tx,
        body,
        headers: wide(&headers),
        read: UnsafeCell::new([0; CHUNK]),
    });
    let context = Box::into_raw(pending);
    if let Err(e) = request.set(WINHTTP_OPTION_CONTEXT_VALUE, context as usize) {
        // SAFETY: installation failed so the callback never owns this pointer.
        drop(unsafe { Box::from_raw(context) });
        return Err(e);
    }

    // SAFETY: the request handle outlives these accesses. Its terminal callback
    // releases the box after completion or cancellation. All async pOuts are NULL.
    let buffers = unsafe { &*context };
    let len = buffers.body.len() as u32;
    active(cancel)?;
    checked(unsafe {
        WinHttpSendRequest(
            request.0,
            buffers.headers.as_ptr(),
            u32::MAX,
            if len == 0 {
                null()
            } else {
                buffers.body.as_ptr().cast()
            },
            len,
            len,
            context as usize,
        )
    })?;
    wait(&rx, cancel, deadline)?;
    checked(unsafe { WinHttpReceiveResponse(request.0, null_mut()) })?;
    wait(&rx, cancel, deadline)?;
    let code = request.status_code()?;
    if (300..400).contains(&code)
        && matches!(
            kind,
            Request::Asset {
                redirect: Some(_),
                ..
            }
        )
    {
        return kind.redirect(code, request.location()?);
    }
    status(code)?;

    let mut total = 0;
    loop {
        active(cancel)?;
        // A blind 8 KiB read can wait for the entire model response. Request
        // just the available bytes so even a single event reaches the window.
        checked(unsafe { WinHttpQueryDataAvailable(request.0, null_mut()) })?;
        let available = wait(&rx, cancel, deadline)?.min(CHUNK);
        if available == 0 {
            break;
        }
        // SAFETY: only one read is outstanding. READ_COMPLETE hands back the
        // byte range, which is consumed before initiating the next read.
        checked(unsafe {
            WinHttpReadData(
                request.0,
                buffers.read.get().cast(),
                available as u32,
                null_mut(),
            )
        })?;
        let n = wait(&rx, cancel, deadline)?;
        if n == 0 {
            break;
        }
        total += n;
        if n > CHUNK || total > kind.limit() {
            return Err("服务响应过长，已停止接收");
        }
        let bytes = unsafe { &*buffers.read.get() };
        if consume(&bytes[..n])? {
            break;
        }
    }
    active(cancel)
}

#[test]
fn asset_redirects_are_limited_to_github_https_and_one_hop() {
    let url = "https://release-assets.githubusercontent.com/github-production-release-asset/1/x?sig=a%2Fb";
    assert!(asset_redirect(url).unwrap().path.ends_with("?sig=a%2Fb"));
    for invalid in [
        "http://release-assets.githubusercontent.com/a",
        "https://objects.githubusercontent.com.example.org/a",
        "https://release-assets.githubusercontent.com@localhost/a",
        "https://release-assets.githubusercontent.com/a\r\nOther: value",
        "https://127.0.0.1/a",
    ] {
        assert!(asset_redirect(invalid).is_err());
    }
    assert!(Request::ReleaseFeed.redirect(302, url.into()).is_err());
    assert!(
        Request::Asset {
            limit: 10,
            redirect: None
        }
        .redirect(302, url.into())
        .is_err()
    );
}

#[test]
fn signed_translation_text_uses_utf8_form_encoding_and_rejects_dynamic_query() {
    assert_eq!(
        form(&[("q", "中文 +&/\n"), ("from", "zh"), ("to", "en")]),
        b"q=%E4%B8%AD%E6%96%87+%2B%26%2F%0A&from=zh&to=en"
    );
    assert!(unsigned_endpoint("https://example.com/translate?from=en&to=zh").is_err());
    assert!(unsigned_endpoint("https://edge.microsoft.com/translate/translatetext?from=en&to=zh-Hans&isEnterpriseClient=false&extra=true").is_err());
}

#[test]
fn service_headers_match_the_exact_destination() {
    let addr = Endpoint::parse("https://translation.googleapis.com/language/translate/v2").unwrap();
    assert_eq!(
        headers(&addr, "application/json", "sample").lines().last(),
        Some("X-Goog-Api-Key: sample")
    );
    for (name, expect) in [
        (
            "https://translation.googleapis.com/language/translate/v2",
            "Authorization: Bearer sample",
        ),
        ("https://api.xiaomimimo.com/v1", "api-key: sample"),
        (
            "https://api.xiaomimimo.com.example.com/v1",
            "Authorization: Bearer sample",
        ),
        ("https://example.com/v1", "Authorization: Bearer sample"),
    ] {
        let addr = Endpoint::chat(name, "test").unwrap();
        let text = headers(&addr, "application/json", "sample");
        assert_eq!(text.lines().last(), Some(expect));
        assert_eq!(text.lines().count(), 3);
    }
}
