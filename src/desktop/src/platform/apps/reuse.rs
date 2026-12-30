//! Select the topmost usable window belonging to the exact launch target.
use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::Path};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND, LPARAM},
    Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
    Storage::Packaging::Appx::GetApplicationUserModelId,
    System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    },
    UI::WindowsAndMessaging::*,
};

struct Window(HWND);

#[derive(Clone, Copy)]
pub(super) enum Target<'a> {
    Executable(&'a Path),
    Package(&'a str),
}

impl Target<'_> {
    fn wechat(self) -> bool {
        matches!(self, Self::Executable(path) if path.file_name().is_some_and(|n|
            n.eq_ignore_ascii_case("Weixin.exe") || n.eq_ignore_ascii_case("WeChat.exe")))
    }

    pub(super) fn activate_existing(self) -> Option<Result<(), String>> {
        find(self).map(|window| window.activate(self))
    }
}

fn matches_process(hwnd: HWND, target: Target<'_>) -> bool {
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return false;
        }
        if let Target::Package(id) = target {
            let mut buf = [0; 256];
            let mut len = buf.len() as u32;
            let status = GetApplicationUserModelId(process, &mut len, buf.as_mut_ptr());
            CloseHandle(process);
            return status == 0
                && len > 0
                && buf[..len as usize - 1]
                    .iter()
                    .copied()
                    .eq(id.encode_utf16());
        }
        let Target::Executable(target) = target else {
            unreachable!()
        };
        let mut path = vec![0; 32768];
        let mut len = path.len() as u32;
        let ok = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut len);
        CloseHandle(process);
        ok != 0
            && OsString::from_wide(&path[..len as usize]).eq_ignore_ascii_case(target.as_os_str())
    }
}

fn main_class(class: &str) -> bool {
    class == "WeChatMainWndForPC" || (class.starts_with("Qt") && class.ends_with("QWindowIcon"))
}

struct Search<'a> {
    target: Target<'a>,
    wechat: bool,
    found: Option<Window>,
}

unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> i32 {
    // EnumWindows calls synchronously and only while Search is alive.
    let state = unsafe { &mut *(data as *mut Search<'_>) };
    unsafe {
        let visible = IsWindowVisible(hwnd) != 0;
        if (!visible && !state.wechat)
            || !GetWindow(hwnd, GW_OWNER).is_null()
            || GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) != 0
            || !matches_process(hwnd, state.target)
        {
            return 1;
        }
        if state.wechat {
            let mut buf = [0; 128];
            let len = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            if !main_class(&String::from_utf16_lossy(&buf[..len as usize])) {
                return 1;
            }
            let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            if !matches!(
                String::from_utf16_lossy(&buf[..len as usize]).as_str(),
                "微信" | "微信电脑版" | "WeChat" | "Weixin" | "微信電腦版"
            ) {
                return 1;
            }
        } else {
            let mut cloaked = 0u32;
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED as u32,
                (&mut cloaked as *mut u32).cast(),
                size_of::<u32>() as u32,
            );
            if cloaked != 0
                || (GetWindowTextLengthW(hwnd) == 0
                    && GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_APPWINDOW == 0)
            {
                return 1;
            }
        }
        // EnumWindows walks in Z order. Prefer visible windows over a tray fallback.
        if visible || state.found.is_none() {
            state.found = Some(Window(hwnd));
        }
        i32::from(!visible)
    }
}

fn find(target: Target<'_>) -> Option<Window> {
    let mut state = Search {
        target,
        wechat: target.wechat(),
        found: None,
    };
    unsafe {
        EnumWindows(Some(visit), (&mut state as *mut Search<'_>) as LPARAM);
    }
    state.found
}

impl Window {
    fn activate(self, target: Target<'_>) -> Result<(), String> {
        if !matches_process(self.0, target) {
            return Err("应用窗口已关闭，请重试".into());
        }
        unsafe {
            if IsIconic(self.0) != 0 {
                ShowWindowAsync(self.0, SW_RESTORE);
            } else if IsWindowVisible(self.0) == 0 {
                ShowWindowAsync(self.0, SW_SHOW);
            }
            // ShowWindowAsync only queues the restore. Give the target time to
            // process it before requesting focus, without blocking iGo's UI.
            for _ in 0..15 {
                if IsWindowVisible(self.0) != 0 && IsIconic(self.0) == 0 {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            if matches_process(self.0, target)
                && (GetForegroundWindow() == self.0 || SetForegroundWindow(self.0) != 0)
            {
                return Ok(());
            }
        }
        // Windows may restrict foreground activation. Never launch a second copy here.
        Err("应用已运行，请从任务栏切换到该窗口".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclude_helpers_and_other_launchers() {
        assert!(main_class("WeChatMainWndForPC"));
        assert!(main_class("Qt51514QWindowIcon"));
        assert!(!main_class("Qt51514WxTrayIconMessageWindowClass"));
        assert!(!main_class("ChatWnd"));
        for (file, expected) in [
            ("Weixin.exe", true),
            ("WECHAT.EXE", true),
            ("Uninstall.exe", false),
            ("WeChatAppEx.exe", false),
        ] {
            assert_eq!(Target::Executable(Path::new(file)).wechat(), expected);
        }
    }

    #[test]
    #[ignore = "requires a running WeChat instance and its Start Menu shortcut"]
    fn detect_running_wechat_without_activation() {
        let link = std::env::var_os("IGO_TEST_WECHAT_LINK").unwrap();
        let _com = super::super::Apartment::enter().unwrap();
        let (_guard, target) = super::super::shortcuts::verify_launch(Path::new(&link)).unwrap();
        let target = target.unwrap();
        assert!(find(Target::Executable(&target)).is_some());
        assert!(find(Target::Executable(&target.with_file_name("Uninstall.exe"))).is_none());
        assert!(find(Target::Package("Invalid.Package!App")).is_none());
    }
}
