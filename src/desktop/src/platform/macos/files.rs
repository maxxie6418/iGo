//! Local-only macOS file access. Indexing, preview and shell actions all
//! recheck scope. Only the directory picker belongs to the UI thread.
#[path = "../files/preview.rs"]
pub mod preview;
#[path = "files/roots.rs"]
mod roots;
#[path = "files/scope.rs"]
mod scope;
#[path = "files/shell.rs"]
mod shell;
#[cfg(test)]
#[path = "files/tests.rs"]
mod tests;
#[path = "files/watch.rs"]
mod watch;

pub use roots::local_roots;
pub use scope::{Checks, Identity, covers, excluded as is_excluded, normalize};
pub use shell::{can_open, choose, defaults, open_checked};
pub use watch::Watcher;
pub(crate) use watch::{checkpoint, replay};

use scope::{NoDownload, UNAVAILABLE};
use std::{
    ffi::CStr,
    fs::File,
    os::fd::{AsRawFd, IntoRawFd},
    path::{Path, PathBuf},
};

pub fn reader_count(_root: &Path) -> usize {
    1
}
pub fn can_descend(root: &Path, dir: &Path) -> bool {
    let Some(_guard) = NoDownload::enter() else {
        return false;
    };
    let device = |path: &Path| {
        scope::open(path, true)
            .and_then(|(_, file)| Identity::read(&file))
            .map(|id| id.device)
    };
    !shell::bundle(dir) && device(root).is_some_and(|id| Some(id) == device(dir))
}
pub fn root_stamp(path: &Path) -> Option<String> {
    let _guard = NoDownload::enter()?;
    let (_, file) = scope::open(path, true)?;
    Some(Identity::read(&file)?.stamp())
}

// Read the verified directory descriptor, not its potentially replaced name.
struct Directory(*mut libc::DIR);

impl Directory {
    fn new(file: File) -> Option<Self> {
        // SAFETY: fdopendir takes ownership only on success. No clone or
        // subsequent read of the transferred descriptor is made.
        let raw = unsafe { libc::fdopendir(file.as_raw_fd()) };
        if raw.is_null() {
            return None;
        }
        let _ = file.into_raw_fd();
        Some(Self(raw))
    }

    fn next(&mut self) -> Result<Option<&CStr>, ()> {
        // SAFETY: the returned name is borrowed only until the next call,
        // and this thread is the sole reader of the directory.
        unsafe {
            *libc::__error() = 0;
            let entry = libc::readdir(self.0);
            if entry.is_null() {
                return if *libc::__error() == 0 {
                    Ok(None)
                } else {
                    Err(())
                };
            }
            Ok(Some(CStr::from_ptr(
                std::ptr::addr_of!((*entry).d_name).cast(),
            )))
        }
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        // SAFETY: this is the only owner of the stream.
        unsafe { libc::closedir(self.0) };
    }
}

#[cfg(test)]
pub fn scan(
    roots: &[PathBuf],
    visit: impl FnMut(&Path, &str, bool),
    cancel: impl Fn() -> bool,
) -> Result<usize, String> {
    scan_filtered(roots, &[], true, visit, cancel)
}

pub fn scan_filtered(
    roots: &[PathBuf],
    excluded: &[PathBuf],
    recursive: bool,
    mut visit: impl FnMut(&Path, &str, bool),
    cancel: impl Fn() -> bool,
) -> Result<usize, String> {
    let _policy = NoDownload::enter().ok_or(UNAVAILABLE)?;
    let mut skipped = 0;
    let mut paths = Vec::new();
    let mut blocked = crate::storage::private_dirs();
    blocked.extend_from_slice(excluded);
    for root in roots {
        if cancel() {
            return Err("扫描已取消".into());
        }
        if shell::bundle(root) || is_excluded(root, &blocked) {
            continue;
        }
        match normalize(root) {
            Ok(path) if !is_excluded(&path, &blocked) => paths.push(path),
            Ok(_) => (),
            Err(_) => skipped += 1,
        }
    }
    if paths.is_empty() && skipped != 0 {
        return Err(UNAVAILABLE.into());
    }
    paths.sort();
    paths.dedup();
    let mut covered: Vec<PathBuf> = vec![];
    for root in paths {
        if recursive && covered.iter().any(|p| covers(p, &root)) {
            continue;
        }
        let mut pending = vec![root.clone()];
        let mut root_device = None;
        while let Some(path) = pending.pop() {
            if cancel() {
                return Err("扫描已取消".into());
            }
            let file = scope::open(&path, true)
                .and_then(|(real, file)| (real == path && real.starts_with(&root)).then_some(file));
            let Some(file) = file else {
                if path == root {
                    return Err(UNAVAILABLE.into());
                }
                skipped += 1;
                continue;
            };
            let device = Identity::read(&file).ok_or(UNAVAILABLE)?.device;
            if *root_device.get_or_insert(device) != device {
                skipped += 1;
                continue;
            }
            let Some(mut dir) = Directory::new(file) else {
                if path == root {
                    return Err(UNAVAILABLE.into());
                }
                skipped += 1;
                continue;
            };
            // SAFETY: the fd is used only while its owning stream is live.
            let fd = unsafe { libc::dirfd(dir.0) };
            loop {
                if cancel() {
                    return Err("扫描已取消".into());
                }
                let name = match dir.next() {
                    Ok(Some(name)) => name,
                    Ok(None) => break,
                    Err(()) if path == root => return Err(UNAVAILABLE.into()),
                    Err(()) => {
                        skipped += 1;
                        break;
                    }
                };
                let Ok(text) = name.to_str() else {
                    skipped += 1;
                    continue;
                };
                if text.starts_with('.') || text.chars().any(char::is_control) {
                    continue;
                }
                let mut meta = std::mem::MaybeUninit::<libc::stat>::uninit();
                // SAFETY: readdir supplied a single terminated name relative
                // to this directory. Only inspect initialized metadata.
                if unsafe {
                    libc::fstatat(
                        fd,
                        name.as_ptr(),
                        meta.as_mut_ptr(),
                        libc::AT_SYMLINK_NOFOLLOW,
                    )
                } != 0
                {
                    skipped += 1;
                    continue;
                }
                // SAFETY: fstatat succeeded above.
                let meta = unsafe { meta.assume_init() };
                if i64::from(meta.st_dev) != device || !scope::resident(meta.st_flags) {
                    continue;
                }
                let folder = match meta.st_mode & libc::S_IFMT {
                    libc::S_IFREG => false,
                    libc::S_IFDIR => true,
                    _ => continue,
                };
                if folder || !excluded.is_empty() {
                    let child = path.join(text);
                    // The Data volume is already visible through the startup
                    // filesystem's firmlinks. Do not visit its second view.
                    if child == Path::new("/System/Volumes") || is_excluded(&child, &blocked) {
                        continue;
                    }
                    if folder && recursive && !shell::bundle(&child) {
                        pending.push(child);
                    }
                }
                visit(&path, text, folder);
            }
        }
        covered.push(root);
    }
    Ok(skipped)
}

#[derive(Default)]
pub(crate) struct IdleReader {
    _private: (),
}
impl IdleReader {
    pub fn release(&mut self) {}
    pub fn read(
        &mut self,
        path: &Path,
        excluded: &[PathBuf],
        visit: impl FnMut(&Path, &str, bool),
        cancel: impl Fn() -> bool,
    ) -> Result<usize, String> {
        scan_filtered(&[path.to_owned()], excluded, false, visit, cancel)
    }
}
