//! TP02 Windows 本地文件访问，所有 I/O 由后台调用，目录选择器在 UI 线程使用。
mod batch;
mod journal;
pub mod preview;
mod scope;
pub(crate) use journal::{checkpoint, enumerate, manage_service, replay, service_preview};
mod shell;
#[cfg(test)]
mod tests;
mod watch;
#[cfg(test)]
use scope::allowed;
pub use scope::{Checks, Identity, excluded as is_excluded, normalize};
pub use shell::{can_open, choose, defaults, open_checked};
use std::{
    fs::File,
    path::{Path, PathBuf},
};
pub use watch::Watcher;
use windows_sys::Win32::{
    Storage::FileSystem::*,
    System::WindowsProgramming::{DRIVE_FIXED, DRIVE_NO_ROOT_DIR, DRIVE_UNKNOWN},
};

// Use the current user's drive letters. No volume handles or elevated rights.
pub fn can_descend(_root: &Path, _dir: &Path) -> bool {
    // scan_filtered reopens and locks the full chain, including reparse checks.
    true
}
pub fn reader_count(root: &Path) -> usize {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::System::IO::DeviceIoControl;
    let Some(letter) = root
        .to_str()
        .and_then(|v| v.chars().next())
        .filter(char::is_ascii_alphabetic)
    else {
        return 1;
    };
    let Ok(volume) = File::options()
        .access_mode(0)
        .share_mode(7)
        .open(format!(r"\\.\{letter}:"))
    else {
        return 1;
    };
    let query = [7u32, 0, 0]; // StorageDeviceSeekPenaltyProperty, PropertyStandardQuery
    let mut answer = [0u8; 12];
    let mut len = 0;
    // SAFETY: synchronous IOCTL_STORAGE_QUERY_PROPERTY on the validated drive.
    let ok = unsafe {
        DeviceIoControl(
            volume.as_raw_handle(),
            0x002d1400,
            query.as_ptr().cast(),
            12,
            answer.as_mut_ptr().cast(),
            12,
            &mut len,
            std::ptr::null_mut(),
        )
    };
    if ok != 0 && len >= 9 && answer[8] == 0 {
        3
    } else {
        1
    }
}
pub fn root_stamp(path: &Path) -> Option<String> {
    let locks = scope::lock(path, true)?;
    Some(Identity::read(locks.last()?)?.stamp())
}
pub fn local_roots() -> (Vec<PathBuf>, bool) {
    // SAFETY: GetLogicalDrives takes no arguments.
    let mask = unsafe { GetLogicalDrives() };
    fixed_roots(
        mask,
        |letter| {
            let drive = [u16::from(letter), 58, 92, 0];
            // SAFETY: drive is a nul-terminated DOS root.
            unsafe { GetDriveTypeW(drive.as_ptr()) }
        },
        normalize,
    )
}

fn fixed_roots(
    mask: u32,
    drive_type: impl Fn(u8) -> u32,
    resolve: impl Fn(&Path) -> Result<PathBuf, String>,
) -> (Vec<PathBuf>, bool) {
    let mut failed = mask == 0;
    let mut paths = Vec::new();
    for letter in b'A'..=b'Z' {
        if mask & (1 << (letter - b'A')) == 0 {
            continue;
        }
        match drive_type(letter) {
            DRIVE_FIXED => match resolve(Path::new(&format!("{}:\\", char::from(letter)))) {
                Ok(path) => paths.push(path),
                Err(_) => failed = true,
            },
            DRIVE_NO_ROOT_DIR | DRIVE_UNKNOWN => failed = true,
            _ => {}
        }
    }
    (paths, failed)
}

fn selected(roots: &[PathBuf], recursive: bool) -> (Vec<PathBuf>, usize) {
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
    // A shallow refresh of a parent does not also refresh its children.
    if !recursive {
        return (result, skipped);
    }
    let mut out: Vec<PathBuf> = Vec::new();
    for path in result {
        if !out.iter().any(|root| path.starts_with(root)) {
            out.push(path);
        }
    }
    (out, skipped)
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
    let (selected, mut skipped) = selected(roots, recursive);
    let private = scope::private_dirs();
    if selected.is_empty() && !roots.is_empty() {
        return Err(scope::UNAVAILABLE.into());
    }
    struct Branch {
        path: PathBuf,
        children: Vec<PathBuf>,
        last_child: Option<File>,
        _guard: File,
    }
    let mut buffer = vec![0u64; 8192];
    for root in selected {
        if scope::excluded(&root, excluded) {
            continue;
        }
        let mut locks = scope::lock(&root, true).ok_or(scope::UNAVAILABLE)?;
        let mut stack = Vec::<Branch>::new();
        let mut next = Some((root, locks.pop().ok_or(scope::UNAVAILABLE)?));
        while let Some((path, guard)) = next.take() {
            if cancel() {
                return Err("扫描已取消".into());
            }
            let (children, last_child, result) = read_directory(
                &guard,
                &path,
                &mut buffer,
                &private,
                excluded,
                recursive,
                &mut skipped,
                &mut visit,
                &cancel,
            );
            if result.is_err() {
                if stack.is_empty() {
                    return Err(scope::UNAVAILABLE.into());
                }
                skipped += 1;
            }
            stack.push(Branch {
                path,
                children,
                last_child,
                _guard: guard,
            });
            while let Some(branch) = stack.last_mut() {
                if cancel() {
                    return Err("扫描已取消".into());
                }
                if let Some(child) = branch.children.pop() {
                    debug_assert_eq!(child.parent(), Some(branch.path.as_path()));
                    if let Some(guard) = branch
                        .last_child
                        .take()
                        .or_else(|| scope::check_item(&child, true))
                    {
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

#[allow(clippy::too_many_arguments)]
fn read_directory(
    guard: &File,
    path: &Path,
    buffer: &mut [u64],
    private: &[PathBuf],
    excluded: &[PathBuf],
    recursive: bool,
    skipped: &mut usize,
    mut visit: impl FnMut(&Path, &str, bool),
    cancel: impl Fn() -> bool,
) -> (Vec<PathBuf>, Option<File>, std::io::Result<()>) {
    let mut children = Vec::new();
    let mut last_child = None;
    let result = batch::enumerate(guard, path, buffer, |name, attrs| {
        if cancel() {
            return false;
        }
        let Some(name) = name.filter(|s| scope::valid_name(s) && scope::listable(attrs)) else {
            *skipped += 1;
            return true;
        };
        let dir = attrs & FILE_ATTRIBUTE_DIRECTORY != 0;
        let check = dir || attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0;
        if check || !excluded.is_empty() {
            let child = path.join(&name);
            if scope::excluded(&child, excluded) || scope::excluded(&child, private) {
                return true;
            }
            if check {
                let Some(item) = scope::check_item(&child, dir) else {
                    *skipped += 1;
                    return true;
                };
                if dir && recursive {
                    // The final verified child is always descended first.
                    // Do not keep its siblings locked while walking it.
                    last_child = Some(item);
                    children.push(child);
                }
            }
        }
        visit(path, &name, dir);
        true
    });

    (children, last_child, result)
}

// Reuse the locked common ancestor chain during a short idle slice only.
pub(crate) struct IdleReader {
    chain: Vec<(PathBuf, File)>,
    private: Vec<PathBuf>,
    buffer: Vec<u64>,
}
impl Default for IdleReader {
    fn default() -> Self {
        Self {
            chain: vec![],
            private: scope::private_dirs(),
            buffer: vec![0; 8192],
        }
    }
}
impl IdleReader {
    pub fn release(&mut self) {
        self.chain.clear()
    }
    pub fn read(
        &mut self,
        path: &Path,
        excluded: &[PathBuf],
        visit: impl FnMut(&Path, &str, bool),
        cancel: impl Fn() -> bool,
    ) -> Result<usize, String> {
        while self.chain.last().is_some_and(|(p, _)| !path.starts_with(p)) {
            self.chain.pop();
        }
        let mut missing = vec![];
        for part in path.ancestors() {
            if self.chain.last().is_some_and(|(p, _)| p == part) {
                break;
            }
            missing.push(part);
        }
        for part in missing.into_iter().rev() {
            self.chain.push((
                part.to_owned(),
                scope::check_item(part, true).ok_or(scope::UNAVAILABLE)?,
            ));
        }
        let mut skipped = 0;
        let guard = &self.chain.last().ok_or(scope::UNAVAILABLE)?.1;
        let (_, _, result) = read_directory(
            guard,
            path,
            &mut self.buffer,
            &self.private,
            excluded,
            false,
            &mut skipped,
            visit,
            cancel,
        );
        result.map_err(|_| scope::UNAVAILABLE)?;
        Ok(skipped)
    }
}
