//! Installation-only preference. Neither portable profiles nor settings backups
//! can register an arbitrary executable in the user's Run key.
use std::{path::PathBuf, ptr::null_mut};
use windows::Win32::{
    System::Com::CoTaskMemFree,
    UI::Shell::{FOLDERID_LocalAppData, KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath},
};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
        System::Registry::*,
    },
    core::{PCWSTR, w},
};

const INSTALL: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\iGo-Rewrite");
const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const NAME: PCWSTR = w!("iGo-Rewrite");
const READ: &str = "无法核对当前用户的登录自启项";

fn read(key: PCWSTR, name: PCWSTR) -> Result<Option<String>, String> {
    let mut data = [0u16; 1024];
    let mut size = std::mem::size_of_val(&data) as u32;
    // SAFETY: the caller supplies static terminated names and the buffer is
    // bounded in bytes. RegGetValueW guarantees termination for REG_SZ.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            name,
            RRF_RT_REG_SZ,
            null_mut(),
            data.as_mut_ptr().cast(),
            &mut size,
        )
    };
    match status {
        ERROR_FILE_NOT_FOUND => Ok(None),
        ERROR_SUCCESS if size >= 2 && size.is_multiple_of(2) => {
            let raw = &data[..size as usize / 2 - 1];
            if raw.contains(&0) {
                return Err(READ.into());
            }
            Ok(Some(String::from_utf16(raw).map_err(|_| READ)?))
        }
        _ => Err(READ.into()),
    }
}

fn installed_command() -> Result<Option<String>, String> {
    // Resolve the same system known folder as the installer. An overridden
    // LOCALAPPDATA in a smoke test must never redirect the real Run value.
    let raw = unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DONT_VERIFY, None) }
        .map_err(|_| READ)?;
    let local = unsafe {
        let value = raw.to_string();
        CoTaskMemFree(Some(raw.0.cast()));
        value.map_err(|_| READ)?
    };
    let dir = PathBuf::from(local).join(r"Programs\iGo-Rewrite");
    let exe = dir.join("iGo.exe");
    let current = std::env::current_exe().map_err(|_| READ)?;
    if !current.as_os_str().eq_ignore_ascii_case(exe.as_os_str()) {
        return Ok(None);
    }
    let remove = dir.join("Uninstall.exe");
    let expected = format!("\"{}\"", remove.display());
    if !remove.is_file() || read(INSTALL, w!("UninstallString"))?.as_deref() != Some(&expected) {
        return Ok(None);
    }
    Ok(Some(format!("\"{}\" --login", exe.display())))
}

fn registered(command: &str, entry: Option<&str>) -> Result<bool, String> {
    match entry {
        None => Ok(false),
        Some(existing) if existing == command => Ok(true),
        Some(_) => Err("同名登录项指向其他程序，已保留原项".into()),
    }
}

pub fn login_enabled() -> Result<Option<bool>, String> {
    let Some(command) = installed_command()? else {
        return Ok(None);
    };
    registered(&command, read(RUN, NAME)?.as_deref()).map(Some)
}

pub fn set_login_enabled(enable: bool) -> Result<(), String> {
    let command = installed_command()?.ok_or("仅安装版可设置登录自启")?;
    if registered(&command, read(RUN, NAME)?.as_deref())? == enable {
        return Ok(());
    }
    let status = if enable {
        let data: Vec<_> = command.encode_utf16().chain([0]).collect();
        if data.len() > 260 {
            return Err("安装路径过长，无法登记登录自启".into());
        }
        // SAFETY: static key/value names and a terminated, borrowed command buffer.
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN,
                NAME,
                REG_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            )
        }
    } else {
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME) }
    };
    if status != ERROR_SUCCESS || login_enabled()? != Some(enable) {
        return Err("登录自启未保存，请检查系统权限后重试".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::registered;

    #[test]
    fn login_uses_exactly_the_registered_command_and_preserves_conflicts() {
        let command = r#""C:\My Apps\iGo.exe" --login"#;
        assert_eq!(registered(command, None), Ok(false));
        assert_eq!(registered(command, Some(command)), Ok(true));
        assert!(registered(command, Some("iGo.exe")).is_err());
        assert!(registered(command, Some(r#""C:\My Apps\iSpace.exe" --login"#)).is_err());
        assert!(registered(command, Some(&format!("{command} x"))).is_err());
    }
}
