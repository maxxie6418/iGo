//! Cloud Translation Basic v2. Separate opt-in service and credential scope.
use super::{Endpoint, FAILED, Result, active, credentials, http};
use serde_json::{Value, json};
use std::sync::atomic::AtomicBool;
pub const HOST: &str = "translation.googleapis.com";
const API: &str = "https://translation.googleapis.com/language/translate/v2";
const ID: &str = "translation-basic-v2";
pub fn save(key: &str) -> Result<()> {
    credentials::save(&Endpoint::parse(API)?, ID, key)
}
pub fn configured() -> Result<bool> {
    Ok(!credentials::read(&Endpoint::parse(API)?, ID)?.is_empty())
}
fn request(text: &str, chinese: bool) -> Value {
    let (source, target) = if chinese {
        ("zh-CN", "en")
    } else {
        ("en", "zh-CN")
    };
    json!({"source":source,"target":target,"format":"text","q":[text]})
}
fn translation(bytes: &[u8]) -> Result<String> {
    let data: Value = serde_json::from_slice(bytes).map_err(|_| FAILED)?;
    data["data"]["translations"][0]["translatedText"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .ok_or(FAILED)
}
pub fn translate(text: &str, chinese: bool, cancel: &AtomicBool) -> Result<String> {
    active(cancel)?;
    let addr = Endpoint::parse(API)?;
    let key = credentials::read(&addr, ID)?;
    if key.is_empty() {
        return Err("请先在翻译服务中填写 Google Cloud API Key");
    }
    let mut bytes = Vec::new();
    http::post(&addr, &key, request(text, chinese), cancel, |chunk| {
        bytes.extend_from_slice(chunk);
        Ok(false)
    })?;
    translation(&bytes)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn directions_plain_text_and_isolated_key() {
        assert_eq!(request("你好", true)["target"], "en");
        assert_eq!(request("Hi", false)["target"], "zh-CN");
        assert_eq!(request("<b>", false)["q"][0], "<b>");
        assert!(translation(b"{}").is_err());
        assert_eq!(
            translation(br#"{"data":{"translations":[{"translatedText":"Good morning!"}]}}"#)
                .unwrap(),
            "Good morning!"
        );
        assert!(!configured().unwrap());
        save("test-only").unwrap();
        assert!(configured().unwrap());
        assert!(
            credentials::read(
                &Endpoint::parse("https://translate.googleapis.com").unwrap(),
                ID
            )
            .unwrap()
            .is_empty()
        );
        save("").unwrap();
        assert!(!configured().unwrap());
    }
}
