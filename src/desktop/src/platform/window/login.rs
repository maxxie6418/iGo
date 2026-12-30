//! Installation-only preference. Neither portable profiles nor settings backups
//! can register an arbitrary executable in the user's Run key.
use std::{os::windows::fs::MetadataExt, path::Path, ptr::null_mut};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
        Storage::FileSystem::{
            FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW,
        },
        System::{Registry::*, WindowsProgramming::DRIVE_FIXED},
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
            RRF_RT_REG_SZ | RRF_NOEXPAND,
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

fn install_drive(location: &str) -> Option<[u16; 4]> {
    let bytes = location.as_bytes();
    if bytes.len() <= 3
        || !bytes[0].is_ascii_alphabetic()
        || &bytes[1..3] != b":\\"
        || location[3..]
            .chars()
            .any(|c| c.is_control() || r#"/:*?"<>|"#.contains(c))
        || location[3..]
            .split('\\')
            .any(|s| s.is_empty() || s.ends_with([' ', '.']))
    {
        return None;
    }
    Some([bytes[0] as u16, 58, 92, 0])
}

fn intact(path: &Path, directory: bool) -> bool {
    path.symlink_metadata().is_ok_and(|meta| {
        meta.file_attributes() & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_OFFLINE) == 0
            && if directory {
                meta.is_dir()
            } else {
                meta.is_file()
            }
    })
}

fn command_for(current: &Path, location: &str, uninstall: &str) -> Option<String> {
    // Match the running program before touching any path from the registry.
    let drive = install_drive(location)?;
    let dir = Path::new(location);
    let exe = dir.join("iGo.exe");
    let remove = dir.join("Uninstall.exe");
    if !current.as_os_str().eq_ignore_ascii_case(exe.as_os_str())
        || uninstall != format!("\"{}\"", remove.display())
        // SAFETY: drive is a NUL-terminated drive root.
        || unsafe { GetDriveTypeW(drive.as_ptr()) } != DRIVE_FIXED
    {
        return None;
    }
    // Match the installer's top-down checks. A junction could point off disk.
    for parent in dir
        .ancestors()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .skip(1)
    {
        if !intact(parent, true) {
            return None;
        }
    }
    (intact(&exe, false) && intact(&remove, false))
        .then(|| format!("\"{}\" --login", exe.display()))
}

pub(crate) fn installed_command() -> Result<Option<String>, String> {
    let Some(location) = read(INSTALL, w!("InstallLocation"))? else {
        return Ok(None);
    };
    let Some(uninstall) = read(INSTALL, w!("UninstallString"))? else {
        return Ok(None);
    };
    let current = std::env::current_exe().map_err(|_| READ)?;
    Ok(command_for(&current, &location, &uninstall))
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
    use super::{command_for, install_drive, registered};
    use std::fs;

    #[test]
    fn install_location_requires_a_literal_absolute_drive_path() {
        for path in [
            r"%LOCALAPPDATA%\Programs\iGo-Rewrite",
            r"C:Programs\iGo",
            r"\\server\share\iGo",
            r"\\?\C:\iGo",
            r"C:\",
            r"C:\Apps\..\iGo",
            r"C:\Apps\iGo.",
            r"C:\Apps\iGo:stream",
        ] {
            assert_eq!(install_drive(path), None, "{path}");
        }
    }

    #[test]
    fn login_requires_matching_install_and_uninstaller_in_both_layouts() {
        let root = std::env::temp_dir().join(format!("igo-login-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        for name in [r"Programs\iGo-Rewrite", r"自选路径 100%\iGo"] {
            let dir = root.join(name);
            fs::create_dir_all(&dir).unwrap();
            let location = dir.to_str().unwrap();
            let exe = dir.join("iGo.exe");
            let remove = dir.join("Uninstall.exe");
            let uninstall = format!("\"{}\"", remove.display());
            fs::write(&exe, []).unwrap();
            assert_eq!(command_for(&exe, location, &uninstall), None);
            fs::write(&remove, []).unwrap();
            assert_eq!(
                command_for(&exe, location, &uninstall),
                Some(format!("\"{}\" --login", exe.display()))
            );
            assert_eq!(
                command_for(&root.join("iGo.exe"), location, &uninstall),
                None
            );
            assert_eq!(command_for(&exe, location, &format!("{uninstall} x")), None);
            fs::remove_file(&remove).unwrap();
            fs::remove_file(&exe).unwrap();
            fs::remove_dir(&dir).unwrap();
            fs::remove_dir(dir.parent().unwrap()).unwrap();
        }
        fs::remove_dir(root).unwrap();
    }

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
