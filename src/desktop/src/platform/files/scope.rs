//! 路径只在当前用户的文件系统权限下使用。目录句柄禁止删除共享，
//! 校验后仍保持上级句柄到读取或提交 Shell 动作结束。
use std::{
    collections::HashMap,
    ffi::OsString,
    fs::File,
    os::windows::{
        ffi::OsStringExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
};
use windows_sys::Win32::{
    Globalization::{CSTR_EQUAL, CompareStringOrdinal},
    Storage::FileSystem::*,
    System::WindowsProgramming::DRIVE_FIXED,
};

/// In-memory identity for a *result*, never stored in a name index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    volume: u64,
    index: u128,
    created: u64,
}

impl Identity {
    #[cfg(test)]
    pub(crate) fn fixture(index: u128) -> Self {
        Self {
            volume: 1,
            index,
            created: 1,
        }
    }

    pub(super) fn read(file: &File) -> Option<Self> {
        let mut id = FILE_ID_INFO::default();
        let created = file.metadata().ok()?.creation_time();
        // SAFETY: both queries write a fixed-size structure for the open file.
        let extended = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileIdInfo,
                std::ptr::from_mut(&mut id).cast(),
                size_of::<FILE_ID_INFO>() as u32,
            )
        };
        let (volume, index) = if extended != 0 {
            (
                id.VolumeSerialNumber,
                u128::from_le_bytes(id.FileId.Identifier),
            )
        } else {
            // Some local file systems only expose the legacy 64-bit index.
            let mut basic = BY_HANDLE_FILE_INFORMATION::default();
            if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut basic) } == 0 {
                return None;
            }
            (
                u64::from(basic.dwVolumeSerialNumber),
                u128::from(basic.nFileIndexHigh) << 32 | u128::from(basic.nFileIndexLow),
            )
        };
        Some(Self {
            volume,
            index,
            created,
        })
    }

    pub fn stamp(self) -> String {
        format!("{:x}-{:x}-{:x}", self.volume, self.index, self.created)
    }
}

pub(super) const UNAVAILABLE: &str = "目录或文件不可访问、已移动或尚未下载到本机";
const INVALID: &str = "仅支持本地固定磁盘中的有效目录";
const RECALL: u32 =
    FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS | FILE_ATTRIBUTE_RECALL_ON_OPEN;
// winnt.h IO_REPARSE_TAG_CLOUD[_1.._F]。仅接受 Cloud Files 的非重定向类型。
const CLOUD: u32 = 0x9000001A;
const CLOUD_MASK: u32 = 0x0000F000;

pub(super) use igo_indexer::valid_name;

fn disk_path(path: &Path) -> Option<PathBuf> {
    // 禁止 UNC、设备、流、相对和可折叠片段。先检查原文，不用 components 丢弃 "."。
    let mut s = path.to_str()?.replace('/', r"\");
    let b = s.as_bytes();
    if b.len() < 3 || !b[0].is_ascii_alphabetic() || &b[1..3] != b":\\" {
        return None;
    }
    if s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    if s.len() > 3 && !s[3..].split('\\').all(valid_name) {
        return None;
    }
    s[..1].make_ascii_uppercase();
    Some(PathBuf::from(s))
}

pub(super) fn private_dirs() -> Vec<PathBuf> {
    crate::storage::private_dirs()
        .iter()
        .filter_map(|p| disk_path(p))
        .collect()
}

pub(super) fn under(path: &Path, root: &Path) -> bool {
    let (Some(p), Some(r)) = (path.to_str(), root.to_str()) else {
        return false;
    };
    if r.is_empty() {
        return false;
    }
    let prefix = p.get(..r.len());
    if prefix.is_some_and(|s| s.eq_ignore_ascii_case(r))
        && (p.len() == r.len() || r.ends_with('\\') || p.as_bytes()[r.len()] == b'\\')
    {
        return true;
    }
    if r.is_ascii() && prefix.is_some_and(str::is_ascii) && !r.contains('/') && !p.contains('/') {
        return false;
    }
    // Unicode case changes can change the UTF-8 length. Compare by component
    // with Windows' ordinal mapping and require a complete directory boundary.
    let mut components = path.components();
    root.components().all(|part| {
        let Some(name) = components.next() else {
            return false;
        };
        let (Some(a), Some(b)) = (name.as_os_str().to_str(), part.as_os_str().to_str()) else {
            return false;
        };
        if a.eq_ignore_ascii_case(b) {
            return true;
        }
        if a.is_ascii() && b.is_ascii() {
            return false;
        }
        let a: Vec<_> = a.encode_utf16().collect();
        let b: Vec<_> = b.encode_utf16().collect();
        // SAFETY: both buffers contain exactly the stated number of UTF-16 units.
        unsafe {
            CompareStringOrdinal(a.as_ptr(), a.len() as i32, b.as_ptr(), b.len() as i32, 1)
                == CSTR_EQUAL
        }
    })
}

pub fn excluded(path: &Path, dirs: &[PathBuf]) -> bool {
    dirs.iter().any(|dir| under(path, dir))
}

fn resident(attributes: u32, tag: u32) -> bool {
    attributes & RECALL == 0
        && (attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 || (tag & !CLOUD_MASK) == CLOUD)
}

pub(super) fn check_item(path: &Path, is_dir: bool) -> Option<File> {
    let access = if is_dir {
        FILE_LIST_DIRECTORY
    } else {
        FILE_READ_DATA
    };
    let f = File::options()
        .access_mode(access | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL,
        )
        .open(path)
        .ok()?;
    let meta = f.metadata().ok()?;
    let attrs = meta.file_attributes();
    if (attrs & FILE_ATTRIBUTE_DIRECTORY != 0) != is_dir || attrs & RECALL != 0 {
        return None;
    }
    if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
        // SAFETY: this query only returns metadata for the open reparse point itself.
        if unsafe {
            GetFileInformationByHandleEx(
                f.as_raw_handle(),
                FileAttributeTagInfo,
                std::ptr::from_mut(&mut info).cast(),
                size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
            )
        } == 0
            || !resident(info.FileAttributes, info.ReparseTag)
        {
            return None;
        }
    }
    Some(f)
}

pub(super) fn listable(attrs: u32) -> bool {
    attrs & RECALL == 0
}

pub(super) fn lock(path: &Path, is_dir: bool) -> Option<Vec<File>> {
    let name = path.to_str()?.as_bytes();
    let drive = [*name.first()? as u16, 58, 92, 0];
    if unsafe { GetDriveTypeW(drive.as_ptr()) } != DRIVE_FIXED {
        return None;
    }
    let mut chain: Vec<_> = path.ancestors().collect();
    chain.reverse();
    let mut locks = Vec::with_capacity(chain.len());
    for part in chain {
        locks.push(check_item(part, part != path || is_dir)?);
    }
    Some(locks)
}

// 展开 8.3 别名，保留可交给 UI 和 Shell 的 DOS 路径，拒绝映射到不同位置的卷。
pub(super) fn final_path(file: &File) -> Option<PathBuf> {
    let mut buf = vec![0u16; 512];
    loop {
        let n = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                buf.as_mut_ptr(),
                buf.len() as u32,
                FILE_NAME_NORMALIZED,
            )
        } as usize;
        if !(1..=32768).contains(&n) {
            return None;
        }
        if n < buf.len() {
            let name = OsString::from_wide(&buf[..n]);
            return disk_path(Path::new(name.to_str()?.strip_prefix(r"\\?\")?));
        }
        buf.resize(n + 1, 0);
    }
}

pub fn normalize(path: &Path) -> Result<PathBuf, String> {
    let path = disk_path(path).ok_or(INVALID)?;
    let guard = lock(&path, true).ok_or(UNAVAILABLE)?;
    let real = guard.last().and_then(final_path).ok_or(INVALID)?;
    if excluded(&real, &private_dirs())
        || real.as_os_str().as_encoded_bytes()[0] != path.as_os_str().as_encoded_bytes()[0]
    {
        return Err(INVALID.into());
    }
    Ok(real)
}

/// 只在同一批结果间复用已核验的上级目录句柄。打开、复制、定位另开一批。
pub struct Checks {
    roots: Vec<PathBuf>,
    parents: HashMap<PathBuf, File>,
    private: Vec<PathBuf>,
}

impl Checks {
    pub fn new(roots: &[PathBuf]) -> Self {
        Self {
            roots: roots.iter().filter_map(|path| disk_path(path)).collect(),
            parents: HashMap::new(),
            private: private_dirs(),
        }
    }
    pub fn resolve(&mut self, path: &Path, is_dir: bool) -> Option<(PathBuf, Identity)> {
        self.resolve_result(path, is_dir)
            .map(|(path, id, _)| (path, id))
    }
    pub fn resolve_result(
        &mut self,
        path: &Path,
        is_dir: bool,
    ) -> Option<(PathBuf, Identity, Option<std::time::SystemTime>)> {
        let (real, file) = self.check(path, is_dir)?;
        Some((
            real,
            Identity::read(&file)?,
            file.metadata().ok().and_then(|m| m.modified().ok()),
        ))
    }
    // Keep both the file and its parents pinned until the verified path
    // has been consumed. The cached spelling may predate a case-only rename.
    pub fn with_verified_path<T>(
        &mut self,
        path: &Path,
        is_dir: bool,
        expected: Identity,
        consume: impl FnOnce(&str) -> T,
    ) -> Option<T> {
        let (real, _guard) = self.verified(path, is_dir, expected)?;
        Some(consume(real.to_str()?))
    }
    #[cfg(test)]
    pub fn identity(&mut self, path: &Path, is_dir: bool) -> Option<Identity> {
        self.resolve(path, is_dir).map(|(_, id)| id)
    }
    #[cfg(test)]
    pub fn allowed(&mut self, path: &Path, is_dir: bool) -> bool {
        self.identity(path, is_dir).is_some()
    }
    pub(super) fn verified(
        &mut self,
        path: &Path,
        is_dir: bool,
        expected: Identity,
    ) -> Option<(PathBuf, File)> {
        let (real, file) = self.check(path, is_dir)?;
        (Identity::read(&file)? == expected).then_some((real, file))
    }
    pub(super) fn check(&mut self, path: &Path, is_dir: bool) -> Option<(PathBuf, File)> {
        let path = disk_path(path)?;
        let root = self.roots.iter().find(|r| under(&path, r) && *r != &path)?;
        let mut chain = Vec::new();
        for part in path.parent()?.ancestors() {
            if self.parents.contains_key(part) {
                break;
            }
            if part.parent().is_none() {
                let drive = [path.to_str()?.as_bytes()[0] as u16, 58, 92, 0];
                if unsafe { GetDriveTypeW(drive.as_ptr()) } != DRIVE_FIXED {
                    return None;
                }
            }
            chain.push(part);
        }
        for part in chain.into_iter().rev() {
            self.parents
                .insert(part.to_owned(), check_item(part, true)?);
        }
        let file = check_item(&path, is_dir)?;
        let real = final_path(&file)?;
        // 实际大小写也需匹配，以免混淆区分大小写的目录。
        if !real.starts_with(root) || &real == root || excluded(&real, &self.private) {
            return None;
        }
        Some((real, file))
    }
}

#[cfg(test)]
pub fn allowed(roots: &[PathBuf], path: &Path, is_dir: bool) -> bool {
    Checks::new(roots).allowed(path, is_dir)
}

#[test]
fn reject_devices_aliases_and_cloud_placeholders() {
    for s in [
        r"C:\x\..\f",
        r"C:\a\.\b",
        r"C:\x\abc:stream",
        r"C:\COM1.log",
        r"C:\nul",
        r"C:\LPT².txt",
        r"\\?\C:\x",
        r"\\server\x",
        "file:///x",
        "c:x",
        r"C:\foo.\bar",
    ] {
        assert!(disk_path(Path::new(s)).is_none());
    }
    assert!(resident(FILE_ATTRIBUTE_REPARSE_POINT, CLOUD | 0x2000));
    for bit in [
        FILE_ATTRIBUTE_OFFLINE,
        FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
        FILE_ATTRIBUTE_RECALL_ON_OPEN,
    ] {
        assert!(!resident(FILE_ATTRIBUTE_REPARSE_POINT | bit, CLOUD));
    }
    assert!(!resident(FILE_ATTRIBUTE_REPARSE_POINT, 0xa0000003));
    assert!(!resident(FILE_ATTRIBUTE_REPARSE_POINT, 0xa000000c));
}
