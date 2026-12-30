use std::{
    collections::HashMap,
    ffi::{CStr, OsStr},
    fs::{File, Metadata},
    marker::PhantomData,
    os::{
        fd::AsRawFd,
        macos::fs::MetadataExt as MacMetadata,
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
    path::{Component, Path, PathBuf},
};

pub(super) const UNAVAILABLE: &str = "目录或文件不可访问、已移动或尚未下载到本机";
const INVALID: &str = "仅支持本地磁盘中的有效目录";

// Darwin sys/resource.h. Suppress materialization for the duration of the
// operation on this thread, without changing other threads or system settings.
unsafe extern "C" {
    fn getiopolicy_np(kind: i32, scope: i32) -> i32;
    fn setiopolicy_np(kind: i32, scope: i32, value: i32) -> i32;
}
const MATERIALIZE_DATALESS_FILES: i32 = 3;
const THREAD: i32 = 1;
const OFF: i32 = 1;

pub(super) struct NoDownload(i32, PhantomData<*mut ()>);
impl NoDownload {
    pub(super) fn enter() -> Option<Self> {
        // SAFETY: these calls take only integers. A failed policy change
        // prevents any scan or preview. The guard cannot leave this thread.
        unsafe {
            let old = getiopolicy_np(MATERIALIZE_DATALESS_FILES, THREAD);
            if old < 0 || setiopolicy_np(MATERIALIZE_DATALESS_FILES, THREAD, OFF) != 0 {
                return None;
            }
            Some(Self(old, PhantomData))
        }
    }
}
impl Drop for NoDownload {
    fn drop(&mut self) {
        // SAFETY: restore the policy copied from the same thread.
        unsafe { setiopolicy_np(MATERIALIZE_DATALESS_FILES, THREAD, self.0) };
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Identity {
    pub(super) device: i64,
    inode: u64,
    birth: (i64, i64),
}
impl Identity {
    pub(super) fn read(file: &File) -> Option<Self> {
        let meta = file.metadata().ok()?;
        Some(Self {
            device: MacMetadata::st_dev(&meta) as i64,
            inode: meta.ino(),
            birth: (meta.st_birthtime(), meta.st_birthtime_nsec()),
        })
    }
    #[cfg(test)]
    pub(crate) fn fixture(index: u128) -> Self {
        Self {
            device: 1,
            inode: index as u64,
            birth: (1, 0),
        }
    }
    pub fn stamp(self) -> String {
        format!(
            "{:x}-{:x}-{:x}-{:x}",
            self.device, self.inode, self.birth.0, self.birth.1
        )
    }
}

pub(super) fn resident(flags: u32) -> bool {
    // Darwin sys/stat.h. Avoid unavailable file-provider placeholders.
    const SF_DATALESS: u32 = 0x40000000;
    flags & SF_DATALESS == 0
}

pub(super) fn readable(meta: &Metadata) -> bool {
    resident(meta.st_flags())
}

// FSEvents can spell a firmlink using its backing Data path. Compare both
// views when applying exclusions, without following any filesystem links.
pub(super) fn visible_path(path: &Path) -> &Path {
    const DATA: &[u8] = b"/System/Volumes/Data";
    let bytes = path.as_os_str().as_bytes();
    if bytes
        .get(..DATA.len())
        .is_some_and(|s| s.eq_ignore_ascii_case(DATA))
    {
        match &bytes[DATA.len()..] {
            [] => return Path::new("/"),
            tail @ [b'/', ..] => return Path::new(OsStr::from_bytes(tail)),
            _ => (),
        }
    }
    path
}

pub fn excluded(path: &Path, blocked: &[PathBuf]) -> bool {
    let path = visible_path(path);
    blocked.iter().any(|root| {
        let root = visible_path(root);
        let mut parts = path.components();
        root.components().all(|p| {
            parts.next().is_some_and(|q| {
                let (a, b) = (p.as_os_str(), q.as_os_str());
                a.eq_ignore_ascii_case(b)
                    || (!a.is_ascii()
                        && a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase())
            })
        })
    })
}

fn valid(path: &Path) -> bool {
    path.is_absolute()
        && path.parent().is_some()
        && path
            .to_str()
            .is_some_and(|p| !p.chars().any(char::is_control))
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_) | Component::RootDir))
}

// O_NOFOLLOW_ANY blocks symlinks in every component. F_GETPATH returns the
// actual casing of the opened object after a case-only rename.
pub(super) fn open(path: &Path, dir: bool) -> Option<(PathBuf, File)> {
    if !valid(path) {
        return None;
    }
    let flags = libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK | if dir { libc::O_DIRECTORY } else { 0 };
    let file = File::options()
        .read(true)
        .custom_flags(flags)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !readable(&meta) || !(if dir { meta.is_dir() } else { meta.is_file() }) {
        return None;
    }
    let mut fs = std::mem::MaybeUninit::<libc::statfs>::uninit();
    let mut name = [0i8; libc::PATH_MAX as usize];
    // SAFETY: fstatfs initializes the structure on success and F_GETPATH
    // accepts a MAXPATHLEN buffer for this open file descriptor.
    unsafe {
        if libc::fstatfs(file.as_raw_fd(), fs.as_mut_ptr()) != 0
            || fs.assume_init().f_flags & libc::MNT_LOCAL as u32 == 0
            || libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, name.as_mut_ptr()) != 0
        {
            return None;
        }
    }
    // SAFETY: F_GETPATH succeeded and the system path is NUL terminated.
    let bytes = unsafe { CStr::from_ptr(name.as_ptr()) }.to_bytes();
    let real = PathBuf::from(OsStr::from_bytes(bytes));
    valid(&real).then_some((real, file))
}

pub fn normalize(path: &Path) -> Result<PathBuf, String> {
    let _policy = NoDownload::enter().ok_or(UNAVAILABLE)?;
    let (mut real, guard) = open(path, true).ok_or(UNAVAILABLE)?;
    let visible = visible_path(&real);
    // The backing volume itself cannot represent a user-selected directory.
    // In particular it must not become an exclusion matching every mount.
    if visible == Path::new("/") {
        return Err(INVALID.into());
    }
    if visible != real
        && let Some((alias, other)) = open(visible, true)
        && let Some(id) = Identity::read(&guard)
        && Identity::read(&other) == Some(id)
    {
        real = alias;
    }
    if excluded(&real, &crate::storage::private_dirs()) || super::shell::bundle(&real) {
        return Err(INVALID.into());
    }
    Ok(real)
}

// An independently mounted disk may sit below another search root. A walk
// stops at device boundaries, so a lexical prefix alone cannot deduplicate it.
pub fn covers(root: &Path, candidate: &Path) -> bool {
    if root == candidate {
        return true;
    }
    let Ok(relative) = candidate.strip_prefix(root) else {
        return false;
    };
    if candidate.starts_with("/System/Volumes") && !root.starts_with("/System/Volumes") {
        return false;
    }
    // An explicitly selected tree below e.g. ~/.rustup needs its own walk
    // and watcher even when /Users is enabled. Package boundaries still win.
    if relative
        .components()
        .any(|part| part.as_os_str().as_encoded_bytes().starts_with(b"."))
        && !relative.ancestors().any(super::shell::bundle)
    {
        return false;
    }
    let Some(_policy) = NoDownload::enter() else {
        return false;
    };
    let device = |path: &Path| open(path, true)?.1.metadata().ok().map(|meta| meta.dev());
    matches!((device(root), device(candidate)), (Some(a), Some(b)) if a == b)
}

pub struct Checks {
    roots: Vec<PathBuf>,
    private: Vec<PathBuf>,
    parents: HashMap<PathBuf, File>,
}

impl Checks {
    pub fn new(roots: &[PathBuf]) -> Self {
        Self {
            roots: roots.to_vec(),
            private: crate::storage::private_dirs(),
            parents: HashMap::new(),
        }
    }

    fn check(&mut self, path: &Path, dir: bool) -> Option<(PathBuf, File)> {
        let root = self
            .roots
            .iter()
            .filter(|root| path.starts_with(root) && path != root.as_path())
            .max_by_key(|root| root.as_os_str().len())?;
        let relative = path.strip_prefix(root).ok()?;
        // Worker keeps unresolved roots in the list so F5 can retry them.
        // A cache cannot turn an invalid root into an authorized target.
        if !valid(root) || super::shell::bundle(root) || relative.components().any(
            |p| !matches!(p, Component::Normal(name) if !name.as_encoded_bytes().starts_with(b".")),
        ) || relative.parent()?.ancestors().any(super::shell::bundle)
            || excluded(path, &self.private)
        {
            return None;
        }
        // A file's POSIX read permission alone does not imply permission to
        // list its parent. Hold the validated chain for this result batch.
        let mut pending = Vec::new();
        for parent in path.parent()?.ancestors() {
            if self.parents.contains_key(parent) {
                break;
            }
            pending.push(parent);
            if parent == root {
                break;
            }
        }
        for parent in pending.into_iter().rev() {
            let (actual, guard) = open(parent, true)?;
            if !actual.starts_with(root) {
                return None;
            }
            self.parents.insert(parent.to_owned(), guard);
        }
        let (real, file) = open(path, dir)?;
        let root_device = self.parents.get(root)?.metadata().ok()?.dev();
        if file.metadata().ok()?.dev() != root_device
            || !real.starts_with(root)
            || &real == root
            || excluded(&real, &self.private)
        {
            return None;
        }
        Some((real, file))
    }
    pub fn resolve(&mut self, path: &Path, dir: bool) -> Option<(PathBuf, Identity)> {
        self.resolve_result(path, dir)
            .map(|(path, id, _)| (path, id))
    }
    pub fn resolve_result(
        &mut self,
        path: &Path,
        dir: bool,
    ) -> Option<(PathBuf, Identity, Option<std::time::SystemTime>)> {
        let _policy = NoDownload::enter()?;
        let (real, file) = self.check(path, dir)?;
        Some((
            real,
            Identity::read(&file)?,
            file.metadata().ok().and_then(|m| m.modified().ok()),
        ))
    }
    pub(super) fn verified(
        &mut self,
        path: &Path,
        dir: bool,
        expected: Identity,
    ) -> Option<(PathBuf, File)> {
        let (real, file) = self.check(path, dir)?;
        (Identity::read(&file)? == expected).then_some((real, file))
    }
    pub fn with_verified_path<T>(
        &mut self,
        path: &Path,
        is_dir: bool,
        expected: Identity,
        consume: impl FnOnce(&str) -> T,
    ) -> Option<T> {
        let _policy = NoDownload::enter()?;
        let (real, _file) = self.verified(path, is_dir, expected)?;
        Some(consume(real.to_str()?))
    }
}
