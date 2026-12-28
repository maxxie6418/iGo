//! Baidu general text translation. A separate, fixed endpoint scopes both
//! the credential name and the signed POST. Never fall back to unsigned requests.
use super::{Endpoint, FAILED, Result, Value, active, credentials, http};
#[cfg(windows)]
use std::ptr;
use std::{fmt::Write, sync::atomic::AtomicBool};
#[cfg(windows)]
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_MD5_ALG_HANDLE, BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom, BCryptHash,
};

const API: &str = "https://fanyi-api.baidu.com/api/trans/vip/translate";
#[cfg(target_os = "macos")]
const SIGN_FAILED: &str = "macOS 无法生成百度翻译签名";
#[cfg(windows)]
const SIGN_FAILED: &str = "Windows 无法生成百度翻译签名，请检查系统策略";

pub fn validate_baidu(app_id: &str) -> Result<()> {
    if app_id.is_empty() || app_id.len() > 64 || !app_id.bytes().all(|c| c.is_ascii_digit()) {
        return Err("请填写百度翻译开放平台的数字 APP ID");
    }
    Ok(())
}

pub fn save_baidu_key(app_id: &str, key: &str) -> Result<()> {
    validate_baidu(app_id)?;
    credentials::save(&Endpoint::parse(API)?, app_id, key)
}

pub fn has_baidu_key(app_id: &str) -> Result<bool> {
    validate_baidu(app_id)?;
    Ok(!credentials::read(&Endpoint::parse(API)?, app_id)?.is_empty())
}

#[cfg(target_os = "macos")]
fn salt() -> Result<String> {
    // SAFETY: macOS supplies a cryptographically secure random word, with no arguments.
    Ok(unsafe { libc::arc4random() }.to_string())
}

#[cfg(windows)]
fn salt() -> Result<String> {
    let mut random = [0u8; 4];
    // SAFETY: The system provider writes the specified four bytes.
    let status = unsafe {
        BCryptGenRandom(
            ptr::null_mut(),
            random.as_mut_ptr(),
            random.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status < 0 {
        return Err(SIGN_FAILED);
    }
    Ok(u32::from_ne_bytes(random).to_string())
}

// The API requires the lower-case MD5 digest of the original UTF-8 fields,
// before form encoding. Do not reuse this protocol-specific digest elsewhere.
fn sign(app_id: &str, text: &str, salt: &str, key: &str) -> Result<String> {
    let bytes = [app_id, text, salt, key].concat();
    let mut digest = [0u8; 16];
    // SAFETY: BCryptHash is synchronous and the MD5 pseudo-handle requires
    // no secret parameter. Input and output live for the entire call.
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn CC_MD5(data: *const u8, len: u32, out: *mut u8) -> *mut u8;
        }
        let len = bytes.len().try_into().map_err(|_| SIGN_FAILED)?;
        // SAFETY: CommonCrypto reads len bytes and fills the 16-byte digest synchronously.
        if unsafe { CC_MD5(bytes.as_ptr(), len, digest.as_mut_ptr()) }.is_null() {
            return Err(SIGN_FAILED);
        }
    }
    #[cfg(windows)]
    let status = unsafe {
        BCryptHash(
            BCRYPT_MD5_ALG_HANDLE,
            ptr::null(),
            0,
            bytes.as_ptr(),
            bytes.len().try_into().map_err(|_| SIGN_FAILED)?,
            digest.as_mut_ptr(),
            digest.len() as u32,
        )
    };
    #[cfg(windows)]
    if status < 0 {
        return Err(SIGN_FAILED);
    }
    let mut signature = String::with_capacity(32);
    for byte in digest {
        let _ = write!(&mut signature, "{byte:02x}");
    }
    Ok(signature)
}

fn response(data: &[u8]) -> Result<String> {
    let result: Value = serde_json::from_slice(data).map_err(|_| FAILED)?;
    if let Some(code) = result.get("error_code") {
        let id = code.as_u64().or_else(|| code.as_str()?.parse().ok());
        return Err(match id {
            Some(52001) => "百度翻译请求超时，请稍后重试",
            Some(52002) => "百度翻译服务暂不可用",
            Some(52003) => "请确认百度 APP ID 和通用文本翻译服务开通状态",
            Some(54001) => "百度翻译签名未通过，请检查 APP ID 和密钥",
            Some(54003 | 54005) => "百度翻译请求过于频繁，请稍后重试",
            Some(54004 | 58002) => "百度翻译余额或额度不足，请查看服务控制台",
            Some(58000) => "当前 IP 未获百度翻译授权",
            Some(58001) => "百度翻译不支持当前语言方向",
            Some(54000) => "百度翻译拒绝请求，请检查原文长度及参数",
            _ => "百度翻译未成功，请检查账户和请求内容",
        });
    }
    let rows = result["trans_result"].as_array().ok_or(FAILED)?;
    let mut text = String::new();
    for (i, row) in rows.iter().enumerate() {
        if i > 0 {
            text.push('\n');
        }
        text.push_str(row["dst"].as_str().ok_or(FAILED)?);
    }
    if text.trim().is_empty() {
        Err(FAILED)
    } else {
        Ok(text)
    }
}

pub fn baidu(
    app_id: &str,
    text: &str,
    source: &str,
    target: &str,
    cancel: &AtomicBool,
) -> Result<String> {
    active(cancel)?;
    validate_baidu(app_id)?;
    if text.trim().is_empty() || !matches!((source, target), ("en", "zh") | ("zh", "en")) {
        return Err("仅支持中英互译，请检查原文和方向");
    }
    if text.chars().count() > 6000 {
        return Err("百度翻译单次最多 6000 字符，请缩短原文");
    }
    let key = credentials::read(&Endpoint::parse(API)?, app_id)?;
    if key.is_empty() {
        return Err("请先保存当前百度 APP ID 对应的密钥");
    }
    let salt = salt()?;
    let signature = sign(app_id, text, &salt, &key)?;
    let data = http::post_form(
        API,
        &[
            ("q", text),
            ("from", source),
            ("to", target),
            ("appid", app_id),
            ("salt", &salt),
            ("sign", &signature),
        ],
        cancel,
    )?;
    active(cancel)?;
    response(&data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn published_baidu_sign_example_and_separate_credential() {
        // Public API example, no account or token from the current user.
        let id = "2015063000000001";
        assert_eq!(
            sign(id, "apple", "1435660288", "12345678").unwrap(),
            "f89f9594663708c1605f3d736d01d2d4"
        );
        assert!(salt().unwrap().parse::<u32>().is_ok());
        let addr = Endpoint::parse(API).unwrap();
        assert_ne!(
            credentials::target(&addr, id),
            credentials::target(&addr, "2015063000000002")
        );
        assert_ne!(
            credentials::target(&addr, id),
            credentials::target(&Endpoint::chat(API, id).unwrap(), id)
        );
        assert!(validate_baidu("not-a-number").is_err());
        assert!(validate_baidu("").is_err());
    }

    #[test]
    fn baidu_maps_multiple_lines_and_never_returns_raw_errors() {
        let data = json_example();
        assert_eq!(response(data.as_bytes()).unwrap(), "第一行\n第二行");
        for data in [
            r#"{"trans_result":[]}"#,
            r#"{"trans_result":[{"dst":"ok"},{"src":"private"}]}"#,
            r#"{"error_code":"54001","error_msg":"private"}"#,
            r#"{"error_code":54003,"error_msg":"private"}"#,
        ] {
            assert!(!response(data.as_bytes()).unwrap_err().contains("private"));
        }
        assert_eq!(
            baidu("", "apple", "en", "zh", &AtomicBool::new(true)),
            Err(super::super::STOPPED)
        );
    }

    fn json_example() -> &'static str {
        r#"{"from":"en","to":"zh","trans_result":[{"dst":"第一行"},{"dst":"第二行"}]}"#
    }
}
