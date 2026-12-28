//! A per-session rendezvous independent of the Slint window's lifetime.
use std::{
    ffi::OsString,
    os::windows::{
        ffi::OsStringExt,
        io::{FromRawHandle, OwnedHandle},
    },
    ptr::{null, null_mut},
    thread,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HINSTANCE, HWND},
    System::{
        LibraryLoader::GetModuleHandleW,
        Threading::{
            CreateMutexW, GetCurrentProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
    },
    UI::WindowsAndMessaging::*,
};

pub(super) const SHOW: u32 = WM_APP + 1;

pub struct Endpoint {
    pub(super) hwnd: HWND,
    module: HINSTANCE,
    class: Vec<u16>,
    _lock: OwnedHandle,
    _profile: OwnedHandle,
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

// The tray endpoint is local to one desktop. Data and credentials belong to
// the Windows account, including simultaneous sign-ins and the uninstaller.
fn profile_name(instance: &str) -> Result<Vec<u16>, String> {
    use std::{fmt::Write, os::windows::io::AsRawHandle};
    use windows_sys::Win32::{
        Security::{
            GetLengthSid, GetTokenInformation, SECURITY_MAX_SID_SIZE, TOKEN_QUERY, TOKEN_USER,
            TokenUser,
        },
        System::Threading::OpenProcessToken,
    };
    const ERROR: &str = "无法核对当前账户的 iGo 数据访问状态";
    // SAFETY: TOKEN_USER and the variable-length SID use aligned, bounded
    // storage. The SID is copied into the name before the token is dropped.
    unsafe {
        let mut raw = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) == 0 {
            return Err(ERROR.into());
        }
        let token = OwnedHandle::from_raw_handle(raw);
        let mut data = [0usize;
            (size_of::<TOKEN_USER>() + SECURITY_MAX_SID_SIZE as usize).div_ceil(size_of::<usize>())];
        let mut used = 0;
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            data.as_mut_ptr().cast(),
            std::mem::size_of_val(&data) as u32,
            &mut used,
        ) == 0
        {
            return Err(ERROR.into());
        }
        let sid = (*data.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        if sid.is_null() {
            return Err(ERROR.into());
        }
        let len = GetLengthSid(sid);
        if len == 0 || len > SECURITY_MAX_SID_SIZE {
            return Err(ERROR.into());
        }
        let mut name = format!(r"Global\iSpace.Resident.{instance}.");
        for byte in std::slice::from_raw_parts(sid.cast::<u8>(), len as usize) {
            write!(name, "{byte:02X}").expect("write to string");
        }
        Ok(wide(&name))
    }
}

impl Endpoint {
    #[cfg(test)]
    #[allow(dead_code)]
    pub fn open(instance: &str) -> Result<Option<Self>, String> {
        Self::launch(instance, false)
    }

    pub fn launch(instance: &str, login: bool) -> Result<Option<Self>, String> {
        if instance.is_empty() || instance.contains(['\\', '\0']) {
            return Err("无效的实例名称".into());
        }
        let name = format!("iSpace.Resident.{instance}");
        let class = wide(&name);
        let mutex = wide(&format!("Local\\{name}"));
        unsafe {
            let handle = CreateMutexW(null(), 0, mutex.as_ptr());
            if handle.is_null() {
                return Err("无法检查 iGo 的运行状态".into());
            }
            let exists = GetLastError() == ERROR_ALREADY_EXISTS;
            let lock = OwnedHandle::from_raw_handle(handle);
            if exists {
                drop(lock);
                // An installer or another login launch can hold the same mutex.
                // Login never steals focus, including during a manual startup.
                return if login {
                    Ok(None)
                } else {
                    wake(&class).map(|()| None)
                };
            }

            let profile_name = profile_name(instance)?;
            let raw = CreateMutexW(null(), 0, profile_name.as_ptr());
            if raw.is_null() {
                return Err("无法锁定当前账户的 iGo 数据".into());
            }
            let another_session = GetLastError() == ERROR_ALREADY_EXISTS;
            let profile = OwnedHandle::from_raw_handle(raw);
            if another_session {
                return if login {
                    Ok(None)
                } else {
                    Err("当前账户已在其他 Windows 会话运行或更新 iGo，请先退出后重试".into())
                };
            }
            // A hidden top-level window receives TaskbarCreated broadcasts.
            // A message-only window wouldn't receive them.
            let module = GetModuleHandleW(null());
            let registration = WNDCLASSW {
                hInstance: module,
                lpszClassName: class.as_ptr(),
                lpfnWndProc: Some(DefWindowProcW),
                ..Default::default()
            };
            if module.is_null() || RegisterClassW(&registration) == 0 {
                return Err("无法注册 iGo 驻留窗口".into());
            }
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class.as_ptr(),
                null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                module,
                null(),
            );
            if hwnd.is_null() {
                UnregisterClassW(class.as_ptr(), module);
                return Err("无法创建 iGo 驻留窗口".into());
            }
            Ok(Some(Self {
                hwnd,
                module,
                class,
                _lock: lock,
                _profile: profile,
            }))
        }
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.hwnd);
            UnregisterClassW(self.class.as_ptr(), self.module);
        }
        // Release the named handle only after the window and its class are gone.
    }
}

fn image(process: HANDLE) -> Option<Vec<u16>> {
    let mut path = vec![0; 32_768];
    let mut len = path.len() as u32;
    if unsafe { QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut len) } == 0 {
        return None;
    }
    path.truncate(len as usize);
    Some(path)
}

fn same_binary(this: &[u16], other: &[u16]) -> bool {
    OsString::from_wide(this).eq_ignore_ascii_case(OsString::from_wide(other).as_os_str())
}

fn wake(class: &[u16]) -> Result<(), String> {
    // The other launch can be between CreateMutexW and attaching its callback.
    for _ in 0..40 {
        unsafe {
            let hwnd = FindWindowW(class.as_ptr(), null());
            let mut pid = 0;
            if !hwnd.is_null() && GetWindowThreadProcessId(hwnd, &mut pid) != 0 {
                // Never grant foreground rights based solely on a class name.
                let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                if process.is_null() {
                    return Err("无法确认正在运行的 iGo，请先退出后重试".into());
                }
                let _guard = OwnedHandle::from_raw_handle(process);
                let Some((ours, theirs)) = image(GetCurrentProcess()).zip(image(process)) else {
                    return Err("无法确认 iGo 所在目录，请先退出后重试".into());
                };
                if !same_binary(&ours, &theirs) {
                    return Err(
                        "另一个目录的 iGo 正在运行，请先用 Ctrl+Q 退出，再启动此版本".into(),
                    );
                }
                let mut current = 0;
                if GetWindowThreadProcessId(hwnd, &mut current) == 0 || current != pid {
                    break;
                }
                AllowSetForegroundWindow(pid);
                let mut accepted = 0;
                if SendMessageTimeoutW(
                    hwnd,
                    SHOW,
                    0,
                    0,
                    SMTO_ABORTIFHUNG | SMTO_BLOCK,
                    1500,
                    &mut accepted,
                ) == 0
                {
                    break;
                }
                if accepted == 1 {
                    return Ok(());
                }
            }
        }
        thread::sleep(Duration::from_millis(25));
    }
    Err("iGo 正在启动、安装或卸载，请稍后重试".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_same_executable_can_wake_the_running_window() {
        let current = wide(r"C:\工具\iGo.exe");
        assert!(same_binary(&current, &wide(r"c:\工具\IGO.EXE")));
        assert!(!same_binary(&current, &wide(r"C:\旧版\iGo.exe")));
        assert!(!same_binary(&current, &wide(r"C:\工具\other.exe")));
    }

    #[test]
    fn account_lock_excludes_a_second_session_before_creating_a_window() {
        let name = format!("profile-test-{}", std::process::id());
        let sid = profile_name(&name).unwrap();
        let raw = unsafe { CreateMutexW(null(), 0, sid.as_ptr()) };
        assert!(!raw.is_null());
        let _lock = unsafe { OwnedHandle::from_raw_handle(raw) };
        assert!(Endpoint::launch(&name, true).unwrap().is_none());
        assert!(Endpoint::launch(&name, false).is_err());
    }
    #[test]
    fn duplicate_login_does_not_require_a_window_or_steal_focus() {
        let name = format!("test-login-{}", std::process::id());
        let mutex = wide(&format!("Local\\iSpace.Resident.{name}"));
        let handle = unsafe { CreateMutexW(null(), 0, mutex.as_ptr()) };
        assert!(!handle.is_null());
        let _lock = unsafe { OwnedHandle::from_raw_handle(handle) };
        assert!(Endpoint::launch(&name, true).unwrap().is_none());
    }
}
