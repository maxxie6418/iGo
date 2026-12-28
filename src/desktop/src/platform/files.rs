//! TP02 Windows 本地文件访问，所有 I/O 由后台调用，目录选择器在 UI 线程使用。
pub mod preview;
mod scope;
mod shell;
#[cfg(test)]
mod tests;
#[cfg(test)]
use scope::allowed;
pub use scope::{Checks, Identity, normalize};
pub use shell::{can_open, choose, defaults, open_checked};
use std::{
    fs::File,
    os::windows::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
};
use windows_sys::Win32::{
    Foundation::{HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    Storage::FileSystem::*,
    System::Threading::WaitForSingleObject,
};

fn selected(roots: &[PathBuf]) -> (Vec<PathBuf>, usize) {
    let mut result = Vec::new();
    let mut skipped = 0;
    for root in roots {
        match normalize(root) {
            Ok(path) => result.push(path),
            Err(_) => skipped += 1,
        }
    }
    result.sort();
    result.dedup();
    let mut out: Vec<PathBuf> = Vec::new();
    for path in result {
        if !out.iter().any(|root| path.starts_with(root)) {
            out.push(path);
        }
    }
    (out, skipped)
}

pub fn scan(
    roots: &[PathBuf],
    mut visit: impl FnMut(&Path, &str, bool),
    cancel: impl Fn() -> bool,
) -> Result<usize, String> {
    let (selected, mut skipped) = selected(roots);
    let private = scope::private_dirs();
    if selected.is_empty() && !roots.is_empty() {
        return Err(scope::UNAVAILABLE.into());
    }
    struct Branch {
        path: PathBuf,
        children: Vec<PathBuf>,
        _guard: File,
    }
    for root in selected {
        let mut locks = scope::lock(&root, true).ok_or(scope::UNAVAILABLE)?;
        let mut stack = Vec::<Branch>::new();
        let mut next = Some((root, locks.pop().ok_or(scope::UNAVAILABLE)?));
        while let Some((path, guard)) = next.take() {
            if cancel() {
                return Err("扫描已取消".into());
            }
            let mut children = Vec::new();
            match std::fs::read_dir(&path) {
                Ok(items) => {
                    for entry in items {
                        if cancel() {
                            return Err("扫描已取消".into());
                        }
                        let Ok(entry) = entry else {
                            skipped += 1;
                            continue;
                        };
                        let Ok(name) = entry.file_name().into_string() else {
                            skipped += 1;
                            continue;
                        };
                        let Ok(meta) = entry.metadata() else {
                            skipped += 1;
                            continue;
                        };
                        let attrs = meta.file_attributes();
                        if !scope::valid_name(&name) || !scope::listable(attrs) {
                            skipped += 1;
                            continue;
                        }
                        let dir = attrs & FILE_ATTRIBUTE_DIRECTORY != 0;
                        if dir || attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                            let child = entry.path();
                            if scope::excluded(&child, &private)
                                || scope::check_item(&child, dir).is_none()
                            {
                                skipped += 1;
                                continue;
                            }
                            if dir {
                                children.push(child);
                            }
                        }
                        visit(&path, &name, dir);
                    }
                }
                Err(_) if !stack.is_empty() => skipped += 1,
                Err(_) => return Err(scope::UNAVAILABLE.into()),
            }
            stack.push(Branch {
                path,
                children,
                _guard: guard,
            });
            while let Some(branch) = stack.last_mut() {
                if cancel() {
                    return Err("扫描已取消".into());
                }
                if let Some(child) = branch.children.pop() {
                    debug_assert_eq!(child.parent(), Some(branch.path.as_path()));
                    if let Some(guard) = scope::check_item(&child, true) {
                        next = Some((child, guard));
                        break;
                    }
                    skipped += 1;
                } else {
                    stack.pop();
                }
            }
        }
    }
    Ok(skipped)
}

struct Signal {
    handle: isize,
    path: PathBuf,
    identity: Identity,
}
impl Drop for Signal {
    fn drop(&mut self) {
        unsafe {
            FindCloseChangeNotification(self.handle as HANDLE);
        }
    }
}
pub struct Watcher(Vec<Signal>);
impl Watcher {
    pub fn active(&self) -> bool {
        !self.0.is_empty()
    }
    // A notification handle can follow a *moved* directory. Check the name
    // and identity on refresh, not on every keystroke or notification poll.
    pub fn current(&self) -> bool {
        self.0.iter().all(|s| {
            let Some(guard) = scope::lock(&s.path, true) else {
                return false;
            };
            guard.last().is_some_and(|file| {
                Identity::read(file) == Some(s.identity)
                    && scope::final_path(file).as_ref() == Some(&s.path)
            })
        })
    }
    pub fn new(roots: &[PathBuf]) -> Result<Self, String> {
        let (paths, skipped) = selected(roots);
        if skipped != 0 {
            return Err(scope::UNAVAILABLE.into());
        }
        let mut signals = Vec::new();
        for p in paths {
            let guard = scope::lock(&p, true).ok_or(scope::UNAVAILABLE)?;
            let identity = guard
                .last()
                .and_then(Identity::read)
                .ok_or(scope::UNAVAILABLE)?;
            let wide: Vec<_> = p.as_os_str().encode_wide().chain([0]).collect();
            let flags = FILE_NOTIFY_CHANGE_FILE_NAME
                | FILE_NOTIFY_CHANGE_DIR_NAME
                | FILE_NOTIFY_CHANGE_ATTRIBUTES
                | FILE_NOTIFY_CHANGE_SECURITY;
            let handle = unsafe { FindFirstChangeNotificationW(wide.as_ptr(), 1, flags) };
            if handle == INVALID_HANDLE_VALUE || handle.is_null() {
                return Err("无法监听目录变化".into());
            }
            signals.push(Signal {
                handle: handle as isize,
                path: p,
                identity,
            });
        }
        Ok(Self(signals))
    }
    pub fn changed(&mut self) -> bool {
        let mut changed = false;
        self.0.retain(|signal| {
            let h = signal.handle as HANDLE;
            match unsafe { WaitForSingleObject(h, 0) } {
                WAIT_TIMEOUT => true,
                WAIT_OBJECT_0 => {
                    changed = true;
                    unsafe { FindNextChangeNotification(h) != 0 }
                }
                _ => {
                    changed = true;
                    false
                }
            }
        });
        changed
    }
}
