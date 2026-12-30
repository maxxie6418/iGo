//! Only explicit installer invocations run elevated. The application profile
//! and its install directory are never used as service image locations.
use igo_indexer::{NAME, invalid, wide};
use std::{
    fs::{self, File},
    io,
    os::windows::{ffi::OsStringExt, fs::MetadataExt},
    path::PathBuf,
    ptr::{null, null_mut},
    time::Duration,
};
use windows_sys::Win32::{
    System::{Com::CoTaskMemFree, Services::*},
    UI::{Shell::*, WindowsAndMessaging::*},
};
pub fn show(msg: &str) {
    unsafe {
        MessageBoxW(
            null_mut(),
            wide(msg).as_ptr(),
            wide("iGo 文件索引").as_ptr(),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}
fn target() -> io::Result<PathBuf> {
    let mut ptr = null_mut();
    // SAFETY: known folder returns a CoTaskMem-owned terminated string.
    unsafe {
        if SHGetKnownFolderPath(&FOLDERID_ProgramFiles, 0, null_mut(), &mut ptr) < 0 {
            return Err(invalid());
        }
        let mut n = 0;
        while *ptr.add(n) != 0 {
            n += 1
        }
        let p = PathBuf::from(std::ffi::OsString::from_wide(std::slice::from_raw_parts(
            ptr, n,
        )));
        CoTaskMemFree(ptr.cast());
        if !p.is_absolute()
            || p.ancestors().any(|a| {
                !a.symlink_metadata()
                    .is_ok_and(|m| m.is_dir() && m.file_attributes() & 0x400 == 0)
            })
        {
            return Err(invalid());
        }
        Ok(p.join("iGoFileIndex.exe"))
    }
}
struct Handle(SC_HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            CloseServiceHandle(self.0);
        }
    }
}
fn manager() -> io::Result<Handle> {
    let h = unsafe {
        OpenSCManagerW(
            null(),
            null(),
            SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE,
        )
    };
    if h.is_null() {
        Err(io::Error::last_os_error())
    } else {
        Ok(Handle(h))
    }
}
fn image() -> io::Result<Vec<u16>> {
    Ok(wide(&format!(
        "\"{}\" --service",
        target()?.to_str().ok_or_else(invalid)?
    )))
}
fn current(mgr: &Handle) -> io::Result<Option<Handle>> {
    let h = unsafe {
        OpenServiceW(
            mgr.0,
            wide(NAME).as_ptr(),
            SERVICE_QUERY_CONFIG | SERVICE_START | SERVICE_STOP | SERVICE_QUERY_STATUS | 0x10000,
        )
    };
    if h.is_null() {
        let e = io::Error::last_os_error();
        return if e.raw_os_error() == Some(1060) {
            Ok(None)
        } else {
            Err(e)
        };
    }
    let handle = Handle(h);
    let mut buf = [0usize; 2048];
    let config = buf.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>();
    let mut n = 0;
    let expected = image()?;
    // SAFETY: aligned storage covers the configuration and all its strings.
    unsafe {
        if QueryServiceConfigW(h, config, size_of_val(&buf) as u32, &mut n) == 0 {
            return Err(io::Error::last_os_error());
        }
        let actual = (*config).lpBinaryPathName;
        let account = (*config).lpServiceStartName;
        let meta = target()?.symlink_metadata()?;
        if !meta.is_file()
            || meta.file_attributes() & 0x400 != 0
            || account.is_null()
            || wide("LocalSystem")
                .iter()
                .enumerate()
                .any(|(i, c)| *account.add(i) != *c)
            || actual.is_null()
            || (*config).dwServiceType != SERVICE_WIN32_OWN_PROCESS
            || expected
                .iter()
                .enumerate()
                .any(|(i, c)| *actual.add(i) != *c)
        {
            return Err(invalid());
        }
    }
    Ok(Some(handle))
}
fn stop(h: &Handle) -> io::Result<()> {
    let mut status = SERVICE_STATUS::default();
    unsafe {
        ControlService(h.0, SERVICE_CONTROL_STOP, &mut status);
    }
    for _ in 0..100 {
        if unsafe { QueryServiceStatus(h.0, &mut status) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if status.dwCurrentState == SERVICE_STOPPED {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100))
    }
    Err(io::ErrorKind::TimedOut.into())
}
fn start(h: &Handle) -> io::Result<()> {
    if unsafe { StartServiceW(h.0, 0, null()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    for _ in 0..100 {
        if igo_indexer::service_pid().is_some() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100))
    }
    Err(io::ErrorKind::TimedOut.into())
}
pub fn install() -> io::Result<()> {
    let mgr = manager()?;
    let existing = current(&mgr)?;
    let path = target()?;
    let source = std::env::current_exe()?;
    if path == source {
        return Err(invalid());
    }
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let backup = path.with_extension("previous");
    let mut from = File::open(source)?;
    let mut to = File::create_new(&temp)?;
    let result = (|| {
        io::copy(&mut from, &mut to)?;
        to.sync_all()?;
        drop(to);
        if let Some(h) = existing {
            if backup.try_exists()? {
                return Err(invalid());
            }
            stop(&h)?;
            if let Err(e) = fs::rename(&path, &backup) {
                let _ = start(&h);
                return Err(e);
            }
            if let Err(e) = fs::rename(&temp, &path).and_then(|_| start(&h)) {
                let _ = stop(&h);
                fs::rename(&backup, &path)?;
                start(&h)?;
                return Err(e);
            }
            fs::remove_file(backup)?;
        } else {
            if path.try_exists()? {
                return Err(invalid());
            }
            let command = image()?;
            fs::rename(&temp, &path)?;
            let h = unsafe {
                CreateServiceW(
                    mgr.0,
                    wide(NAME).as_ptr(),
                    wide("iGo File Index").as_ptr(),
                    SERVICE_ALL_ACCESS,
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_AUTO_START,
                    SERVICE_ERROR_NORMAL,
                    command.as_ptr(),
                    null(),
                    null_mut(),
                    null(),
                    null(),
                    null(),
                )
            };
            if h.is_null() {
                let e = io::Error::last_os_error();
                let _ = fs::remove_file(path);
                return Err(e);
            }
            let h = Handle(h);
            if let Err(e) = start(&h) {
                let _ = stop(&h);
                unsafe {
                    DeleteService(h.0);
                }
                let _ = fs::remove_file(path);
                return Err(e);
            }
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result?;
    show("高速索引服务已启动。请在文件搜索设置中重新扫描。");
    Ok(())
}
pub fn remove() -> io::Result<()> {
    let mgr = manager()?;
    let h = current(&mgr)?.ok_or_else(invalid)?;
    stop(&h)?;
    if unsafe { DeleteService(h.0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    fs::remove_file(target()?)?;
    show("高速索引服务已卸载，仍可使用标准索引。");
    Ok(())
}
