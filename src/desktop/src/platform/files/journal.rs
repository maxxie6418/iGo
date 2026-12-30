//! Failed, incomplete and unsupported requests are always retried by the
//! ordinary scanner. A client never opens the privileged volume handle.
use super::{root_stamp, scope};
use crate::files::Cursor;
use igo_indexer::{invalid, stream};
use std::{
    io,
    path::{Path, PathBuf},
};

pub(crate) fn checkpoint(root: &Path) -> Option<Cursor> {
    if !service_preview() {
        return None;
    }
    let device = root_stamp(root)?;
    let (journal, next) = igo_indexer::checkpoint(root)?;
    Some(Cursor {
        device,
        journal,
        next,
    })
}
fn checked<'a>(root: &Path, s: &'a str) -> io::Result<&'a Path> {
    let p = Path::new(s);
    if !p.starts_with(root)
        || !s
            .get(3..)
            .is_some_and(|tail| tail.is_empty() || tail.split('\\').all(scope::valid_name))
    {
        return Err(invalid());
    }
    Ok(p)
}
pub(crate) fn replay(
    root: &Path,
    old: &Cursor,
    end: &Cursor,
    excluded: &[PathBuf],
) -> Option<Vec<PathBuf>> {
    if !old.continues(end) {
        return None;
    }
    let mut paths = Vec::new();
    let mut private = scope::private_dirs();
    private.extend_from_slice(excluded);
    stream(
        root,
        igo_indexer::DELTA,
        old.journal,
        old.next,
        end.next,
        &private,
        |kind, name| {
            let p = checked(root, name)?;
            if scope::excluded(p, &private) {
                return Ok(());
            }
            // A colon cannot occur in a real Windows leaf. This sentinel requests
            // a shallow refresh of the parent, never an open of an alternate stream.
            match kind {
                3 => paths.push(p.join("igo:shallow")),
                4 => paths.push(p.to_owned()),
                _ => return Err(invalid()),
            }
            Ok(())
        },
    )
    .ok()?;
    end.continues(&checkpoint(root)?).then_some(paths)
}

pub(crate) fn enumerate(
    root: &Path,
    anchor: &Cursor,
    excluded: &[PathBuf],
    mut visit: impl FnMut(&Path, &str, bool),
    cancel: impl Fn() -> bool,
) -> io::Result<()> {
    let mut private = scope::private_dirs();
    private.extend_from_slice(excluded);
    let mut parent = None;
    let mut root_seen = false;
    let mut links = Vec::new();
    stream(
        root,
        igo_indexer::ENUM,
        anchor.journal,
        anchor.next,
        anchor.next,
        &private,
        |kind, name| {
            if cancel() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            match kind {
                1 => {
                    let dir = checked(root, name)?;
                    if scope::excluded(dir, &private) {
                        parent = None;
                        return Ok(());
                    }
                    if dir != root {
                        visit(
                            dir.parent().ok_or_else(invalid)?,
                            dir.file_name()
                                .and_then(|s| s.to_str())
                                .ok_or_else(invalid)?,
                            true,
                        );
                    } else {
                        root_seen = true
                    }
                    parent = Some(dir.to_owned());
                }
                2 | 5 => {
                    if let Some(dir) = &parent
                        && scope::valid_name(name)
                    {
                        let path = dir.join(name);
                        if !scope::excluded(&path, &private) {
                            if kind == 2 {
                                visit(dir, name, false)
                            } else {
                                links.push(path)
                            }
                        }
                    }
                }
                _ => return Err(invalid()),
            }
            Ok(())
        },
    )?;
    // Only the ordinary user-side policy may opt a resident cloud link in.
    for path in links {
        if cancel() {
            return Err(invalid());
        }
        let Some(parent) = path.parent() else {
            continue;
        };
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if let Some(_chain) = scope::lock(&path, true) {
            visit(parent, name, true);
            super::scan_filtered(&[path], excluded, true, &mut visit, &cancel)
                .map_err(|_| invalid())?;
        } else if scope::lock(&path, false).is_some() {
            visit(parent, name, false)
        }
    }
    if !root_seen || !checkpoint(root).is_some_and(|end| anchor.continues(&end)) {
        return Err(invalid());
    }
    Ok(())
}

const HELPER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/igo-indexer.bin"));
pub(crate) fn service_preview() -> bool {
    !HELPER.is_empty()
}
pub(crate) fn manage_service(remove: bool) {
    use igo_indexer::wide;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    if HELPER.is_empty() {
        crate::platform::error("此构建不包含高速服务安装程序。标准索引仍可正常使用。");
        return;
    }
    let text = if remove {
        "卸载本机共享的 iGo 高速索引服务？所有用户将回到标准索引。"
    } else {
        "安装或更新 iGo 高速索引服务？它将使用系统账户读取 NTFS 目录记录和变更日志，随 Windows 启动。只有本机用户可请求索引，需要管理员确认。"
    };
    if unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            wide(text).as_ptr(),
            wide("iGo 文件索引").as_ptr(),
            MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION,
        )
    } != IDYES
    {
        return;
    }
    std::thread::spawn(move || {
        if let Err(e) = launch_helper(remove)
            && e.raw_os_error() != Some(1223)
        {
            crate::platform::error(&format!("无法启动服务管理程序，{e}"));
        }
    });
}
fn launch_helper(remove: bool) -> io::Result<()> {
    use std::{
        fs::File,
        os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    };
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{INFINITE, WaitForSingleObject},
        UI::Shell::*,
    };
    // Never elevate a program supplied alongside a portable installation.
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("igo-indexer.exe");
    {
        use io::Write;
        let mut f = File::create_new(&path)?;
        f.write_all(HELPER)?;
        f.sync_all()?;
    }
    let mut lock = File::options().read(true).share_mode(1).open(&path)?;
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut lock, &mut bytes)?;
    if bytes != HELPER {
        return Err(invalid());
    }
    let file: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let verb = igo_indexer::wide("runas");
    let args = igo_indexer::wide(if remove { "--remove" } else { "--install" });
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        lpParameters: args.as_ptr(),
        ..Default::default()
    };
    // SAFETY: inputs and the read-only lock survive until the helper exits.
    unsafe {
        if ShellExecuteExW(&mut info) == 0 {
            return Err(io::Error::last_os_error());
        }
        if info.hProcess.is_null() {
            return Err(invalid());
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        CloseHandle(info.hProcess);
    }
    Ok(())
}
