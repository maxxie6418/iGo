//! Explicit, keyless web translation. These are web endpoints with no
//! availability guarantee. Never switch hosts or retry on the user's behalf.
use super::{FAILED, Result, http};
use serde_json::{Value, json};
use std::{
    sync::{Mutex, atomic::AtomicBool},
    time::{Duration, Instant},
};

pub const GOOGLE_WEB: &str = "谷歌接口受限或需要验证。可在浏览器中翻译，原文会进入网址。";
static GOOGLE_PAUSE: Mutex<Option<Instant>> = Mutex::new(None);

const MICROSOFT: [&str; 2] = [
    "https://edge.microsoft.com/translate/translatetext?from=en&to=zh-Hans&isEnterpriseClient=false",
    "https://edge.microsoft.com/translate/translatetext?from=zh-Hans&to=en&isEnterpriseClient=false",
];
const GOOGLE: [&str; 2] = [
    "https://translate.googleapis.com/translate_a/single?client=gtx&sl=en&tl=zh-CN&dt=t",
    "https://translate.googleapis.com/translate_a/single?client=gtx&sl=zh-CN&tl=en&dt=t",
];

pub(super) fn valid_url(url: &str) -> bool {
    MICROSOFT.contains(&url) || GOOGLE.contains(&url)
}
fn encode(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
fn decode(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}
fn microsoft_text(bytes: &[u8]) -> Result<String> {
    let v: Value = serde_json::from_slice(bytes).map_err(|_| FAILED)?;
    let data = v.get("data").unwrap_or(&v);
    data[0]["translations"][0]["text"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(decode)
        .ok_or(FAILED)
}
fn google_text(bytes: &[u8]) -> Result<String> {
    let v: Value = serde_json::from_slice(bytes).map_err(|_| FAILED)?;
    let mut result = String::new();
    for part in v[0].as_array().ok_or(FAILED)? {
        if part[0].is_null() && part[1].is_null() {
            continue;
        }
        result.push_str(part[0].as_str().ok_or(FAILED)?);
    }
    if result.trim().is_empty() {
        Err(FAILED)
    } else {
        Ok(result)
    }
}
pub fn microsoft(text: &str, chinese: bool, cancel: &AtomicBool) -> Result<String> {
    if text.trim().is_empty() {
        return Err("请输入原文");
    }
    let bytes = http::post_json(MICROSOFT[chinese as usize], &json!([encode(text)]), cancel)?;
    microsoft_text(&bytes)
}
pub fn google(text: &str, chinese: bool, cancel: &AtomicBool) -> Result<String> {
    if text.trim().is_empty() {
        return Err("请输入原文");
    }
    if GOOGLE_PAUSE
        .lock()
        .is_ok_and(|until| until.is_some_and(|time| time > Instant::now()))
    {
        return Err(GOOGLE_WEB);
    }
    match http::post_form(GOOGLE[chinese as usize], &[("q", text)], cancel) {
        Err(http::LIMITED | http::REDIRECT) => {
            if let Ok(mut until) = GOOGLE_PAUSE.lock() {
                *until = Some(Instant::now() + Duration::from_secs(60));
            }
            Err(GOOGLE_WEB)
        }
        Err(err) => Err(err),
        Ok(bytes) => google_text(&bytes),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restrict_web_destinations() {
        for url in MICROSOFT.into_iter().chain(GOOGLE) {
            assert!(valid_url(url));
            assert!(!valid_url(&format!("{url}&q=test")));
        }
        assert!(!valid_url("https://example.org"));
    }
    #[test]
    fn web_results_are_literal_and_complete() {
        let original = "<hello> &amp; !";
        assert_eq!(decode(&encode(original)), original);
        let reply = json!([{"translations":[{"text":"&lt;你好&gt; &amp; bye"}]}]);
        assert_eq!(
            microsoft_text(&serde_json::to_vec(&reply).unwrap()).unwrap(),
            "<你好> & bye"
        );
        let segments = json!([[["你好，", "Hello, "], ["世界！", "world!"]]]);
        assert_eq!(
            google_text(&serde_json::to_vec(&segments).unwrap()).unwrap(),
            "你好，世界！"
        );
        for body in ["{}", "[]", "null", "<html>error</html>"] {
            assert!(google_text(body.as_bytes()).is_err());
            assert!(microsoft_text(body.as_bytes()).is_err());
        }
    }
    fn fixed_sentences(translate: fn(&str, bool, &AtomicBool) -> Result<String>) -> Result<()> {
        let cancel = AtomicBool::new(false);
        // Stop on any error (including rate limits). Do not print the response.
        let zh = translate(
            "Please bring the report to the meeting tomorrow.",
            false,
            &cancel,
        )?;
        assert!(
            zh.contains("报告")
                && zh.contains('会')
                && (zh.contains("明天") || zh.contains("明日"))
        );
        println!("EN → ZH: report, meeting and tomorrow present");
        let en = translate("请明天上午九点到会议室。", true, &cancel)?.to_lowercase();
        assert!(
            en.contains("room")
                && en.contains("tomorrow")
                && (en.contains('9') || en.contains("nine"))
        );
        println!("ZH → EN: room, nine and tomorrow present");
        Ok(())
    }

    #[test]
    #[ignore = "sends one fixed English and one fixed Chinese sentence to Microsoft"]
    fn microsoft_sentences() -> Result<()> {
        fixed_sentences(microsoft)
    }

    #[test]
    #[ignore = "sends one fixed English and one fixed Chinese sentence to Google"]
    fn google_sentences() -> Result<()> {
        fixed_sentences(google)
    }
}
