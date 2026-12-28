//! Hand an explicitly requested search to the default browser. Neither raw
//! input nor a saved preference can provide a scheme, host or command line.
use crate::storage::Engine;
use std::fmt::Write;

fn address(engine: Engine, query: &str) -> Result<String, String> {
    let query = query.trim();
    if query.is_empty() {
        return Err("请输入搜索内容".into());
    }
    let mut url = String::from(match engine {
        Engine::Google => "https://www.google.com/search?q=",
        Engine::Bing => "https://www.bing.com/search?q=",
        Engine::Baidu => "https://www.baidu.com/s?wd=",
        Engine::DuckDuckGo => "https://duckduckgo.com/?q=",
    });
    for byte in query.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            url.push(char::from(byte));
        } else {
            write!(url, "%{byte:02X}").expect("writing to String");
        }
    }
    Ok(url)
}

pub fn search(engine: Engine, query: &str) -> Result<(), String> {
    let url = address(engine, query)?;
    #[cfg(test)]
    {
        TEST_URL.set(Some(url));
        Ok(())
    }
    #[cfg(not(test))]
    open(&url)
}

// Synthetic desktop input must never send a query outside the test process.
#[cfg(test)]
thread_local! {
    static TEST_URL: std::cell::Cell<Option<String>> = const { std::cell::Cell::new(None) };
}
#[cfg(test)]
pub fn take_test_url() -> Option<String> {
    TEST_URL.take()
}

#[cfg(target_os = "macos")]
#[cfg_attr(test, allow(dead_code))]
fn open(url: &str) -> Result<(), String> {
    use objc2::rc::autoreleasepool;
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSString, NSURL};

    autoreleasepool(|_| {
        let url = NSURL::URLWithString(&NSString::from_str(url)).ok_or("无法生成搜索网址")?;
        NSWorkspace::sharedWorkspace()
            .openURL(&url)
            .then_some(())
            .ok_or_else(|| "未能打开默认浏览器".into())
    })
}

#[cfg(windows)]
#[cfg_attr(test, allow(dead_code))]
fn open(url: &str) -> Result<(), String> {
    use windows::{
        Win32::{
            Foundation::RPC_E_CHANGED_MODE,
            System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
            UI::{
                Shell::{
                    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
                },
                WindowsAndMessaging::SW_SHOWNORMAL,
            },
        },
        core::{HSTRING, PCWSTR, w},
    };
    let text = HSTRING::from(url);
    let mut request = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("open"),
        lpFile: PCWSTR(text.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: text owns the NUL-terminated address until ShellExecuteExW
    // returns. Balance only an apartment acquired on this thread.
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if init != RPC_E_CHANGED_MODE {
            init.ok().map_err(|_| "无法初始化 Windows Shell")?;
        }
        let result = ShellExecuteExW(&mut request);
        if init.is_ok() {
            CoUninitialize();
        }
        result.map_err(|_| "未能打开默认浏览器".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_encoded_query_can_vary_and_no_browser_is_opened() {
        assert_eq!(Engine::default(), Engine::Google);
        for (engine, label, base) in [
            (Engine::Google, "Google", "https://www.google.com/search?q="),
            (Engine::Bing, "必应", "https://www.bing.com/search?q="),
            (Engine::Baidu, "百度", "https://www.baidu.com/s?wd="),
            (
                Engine::DuckDuckGo,
                "DuckDuckGo",
                "https://duckduckgo.com/?q=",
            ),
        ] {
            assert_eq!(engine.label(), label);
            search(engine, "  星 A+B&#?/%~_-.\n📝 \t").unwrap();
            assert_eq!(
                take_test_url().unwrap(),
                format!("{base}%E6%98%9F%20A%2BB%26%23%3F%2F%25~_-.%0A%F0%9F%93%9D")
            );
            assert!(search(engine, " \t\u{3000}\n").is_err());
            assert!(take_test_url().is_none());
        }
    }
}
