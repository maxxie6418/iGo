//! 只枚举开始菜单。资源路径及 .lnk 字段解析沿用 V1 的本地读取边界。
use igo_core::{AppEntry, AppKind};
use std::{
    ffi::OsString,
    fs,
    io::Read,
    os::windows::{
        ffi::OsStringExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ},
        UI::Shell::{IShellLinkW, SLGP_RAWPATH, ShellLink},
    },
    core::{HSTRING, Interface},
};
use windows_sys::Win32::{
    Storage::FileSystem::*,
    System::{Environment::ExpandEnvironmentStringsW, WindowsProgramming::DRIVE_FIXED},
};

const MAX_LINK: u64 = 256 * 1024;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn expand(text: &str) -> Option<PathBuf> {
    if text.contains('\0') {
        return None;
    }
    let input = wide(text.trim().trim_matches('"'));
    let mut out = [0u16; 2048];
    let len =
        unsafe { ExpandEnvironmentStringsW(input.as_ptr(), out.as_mut_ptr(), out.len() as u32) }
            as usize;
    (len > 1 && len <= out.len()).then(|| PathBuf::from(OsString::from_wide(&out[..len - 1])))
}

fn drive(path: &Path) -> Option<[u16; 4]> {
    let text = path.to_str()?;
    let value = text.as_bytes();
    if value.len() <= 3
        || !value[0].is_ascii_alphabetic()
        || &value[1..3] != b":\\"
        || text[3..].contains([':', '/', '\0'])
        || text[3..]
            .split('\\')
            .any(|s| s.is_empty() || s.ends_with([' ', '.']))
    {
        return None;
    }
    Some([value[0] as u16, 58, 92, 0])
}

fn available(meta: &fs::Metadata) -> bool {
    meta.file_attributes() & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_OFFLINE) == 0
}

pub(super) fn local(path: &Path) -> Option<fs::Metadata> {
    checked_local(path).ok()
}

#[derive(Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(super) enum Unavailable {
    Unverified,
    NoFileTarget,
    Missing,
}

impl Unavailable {
    pub(super) fn message(&self) -> &'static str {
        match self {
            Self::Missing => "找不到快捷方式目标，请检查原入口",
            Self::NoFileTarget => "此快捷方式未提供本地目标，请从开始菜单打开",
            Self::Unverified => "快捷方式目标不可用或不在本地固定磁盘",
        }
    }
}

fn checked_local(path: &Path) -> Result<fs::Metadata, Unavailable> {
    if unsafe { GetDriveTypeW(drive(path).ok_or(Unavailable::Unverified)?.as_ptr()) } != DRIVE_FIXED
    {
        return Err(Unavailable::Unverified);
    }
    // 自上而下检查，避免通过目录联接或脱机占位查询其下的文件。
    for part in path
        .ancestors()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .skip(1)
    {
        let meta = fs::symlink_metadata(part).map_err(|err| match err.kind() {
            std::io::ErrorKind::NotFound => Unavailable::Missing,
            _ => Unavailable::Unverified,
        })?;
        if !available(&meta) {
            return Err(Unavailable::Unverified);
        }
        if part == path {
            return Ok(meta);
        }
    }
    Err(Unavailable::Unverified)
}

fn ext(path: &Path) -> Option<String> {
    Some(path.extension()?.to_str()?.to_ascii_lowercase())
}

// 仅读取经过来源核对、持有只读句柄的 .lnk。GetPath 不调用 Resolve，
// 不尝试补全缺失的目标，不将图标路径或解析出的字符串作为启动命令。
fn raw_target(path: &Path) -> Option<PathBuf> {
    let mut raw = vec![0u16; 32768];
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let persisted: IPersistFile = link.cast().ok()?;
        persisted
            .Load(&HSTRING::from(path.as_os_str()), STGM_READ)
            .ok()?;
        link.GetPath(&mut raw, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)
            .ok()?;
    }
    let target = String::from_utf16(&raw[..raw.iter().position(|&c| c == 0)?]).ok()?;
    expand(&target)
}

pub(super) fn verify_launch(path: &Path) -> Result<(fs::File, Option<PathBuf>), Unavailable> {
    let file = fs::File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| Unavailable::Unverified)?;
    let meta = file.metadata().map_err(|_| Unavailable::Unverified)?;
    if !meta.is_file() || !available(&meta) {
        return Err(Unavailable::Unverified);
    }
    match ext(path).ok_or(Unavailable::Unverified)?.as_str() {
        "exe" => Ok((file, Some(path.to_owned()))),
        "appref-ms" => Ok((file, None)),
        "lnk" if meta.len() <= MAX_LINK => {
            let target = raw_target(path).ok_or(Unavailable::NoFileTarget)?;
            if ext(&target).is_none_or(|x| x == "lnk") || !checked_local(&target)?.is_file() {
                return Err(Unavailable::Unverified);
            }
            let reusable = ext(&target).as_deref() == Some("exe")
                && link_bytes(path).is_some_and(|bytes| plain_link(&bytes));
            Ok((file, reusable.then_some(target)))
        }
        _ => Err(Unavailable::Unverified),
    }
}

pub(super) fn entry(scope: &str, root: &Path, path: &Path) -> Option<AppEntry> {
    if !matches!(ext(path)?.as_str(), "exe" | "lnk" | "appref-ms") {
        return None;
    }
    let relative = path.strip_prefix(root).ok()?.to_str()?;
    drive(path)?;
    let name = path.file_stem()?.to_str()?.trim();
    if name.is_empty() || relative.chars().any(char::is_control) {
        return None;
    }
    // 快捷方式是启动身份，不按 exe 或应用名合并带不同启动参数的入口。
    Some(AppEntry {
        id: format!("shortcut:{scope}:{relative}"),
        name: name.into(),
        source: path.to_str()?.into(),
        kind: AppKind::Shortcut,
    })
}

pub(super) fn collect(scope: &str, root: &Path, out: &mut Vec<AppEntry>) -> Result<(), String> {
    collect_with(scope, root, out, |p| fs::read_dir(p))
}

// Keep every readable sibling if another directory disappears or its ACL
// changes during enumeration. Mark the whole pass as incomplete for caching.
fn collect_with(
    scope: &str,
    root: &Path,
    out: &mut Vec<AppEntry>,
    read: impl Fn(&Path) -> std::io::Result<fs::ReadDir>,
) -> Result<(), String> {
    if !local(root).is_some_and(|m| m.is_dir()) {
        return Err("开始菜单目录不可访问".into());
    }
    let mut dirs = vec![root.to_owned()];
    let mut complete = true;
    while let Some(dir) = dirs.pop() {
        let Ok(children) = read(&dir) else {
            complete = false;
            continue;
        };
        for child in children {
            let Ok(child) = child else {
                complete = false;
                continue;
            };
            let Ok(meta) = child.metadata() else {
                complete = false;
                continue;
            };
            if !available(&meta) {
                continue;
            }
            let path = child.path();
            if meta.is_dir() {
                dirs.push(path);
            } else if meta.is_file()
                && let Some(app) = entry(scope, root, &path)
            {
                out.push(app);
            }
        }
    }
    if complete {
        Ok(())
    } else {
        Err("部分开始菜单条目无法读取".into())
    }
}

/// 图标位置不可靠时仍可使用该快捷方式的本地目标。无需请求图标处理程序。
pub(super) struct Resources {
    location: Option<(String, i32)>,
    target: Option<PathBuf>,
    arguments: String,
}

// Only parse local shortcut bytes already checked against the Start menu.
// Do not resolve targets, open remote paths, or keep command lines in the cache.
pub(super) fn launch_hint(path: &Path) -> Option<(String, String)> {
    let data = match ext(path)?.as_str() {
        "lnk" => link_icon(&link_bytes(path)?)?,
        "exe" => return Some((path.file_stem()?.to_str()?.into(), String::new())),
        _ => return None,
    };
    let target = data
        .target
        .as_deref()
        .filter(|p| ext(p).as_deref() == Some("exe"))
        .and_then(Path::file_stem)
        .and_then(|stem| stem.to_str())
        .unwrap_or_default();
    Some((target.into(), data.arguments))
}

fn icon_file(file: &Path) -> bool {
    matches!(ext(file).as_deref(), Some("ico" | "exe" | "dll" | "icl"))
        && local(file).is_some_and(|meta| meta.is_file())
}

impl Resources {
    pub(super) fn has_explicit(&self) -> bool {
        self.location.is_some()
    }

    pub(super) fn explicit(&self) -> Option<(PathBuf, i32)> {
        let (location, index) = self.location.as_ref()?;
        let file = expand(location)?;
        icon_file(&file).then_some((file, *index))
    }

    pub(super) fn target(&self) -> Option<&Path> {
        self.target.as_deref().filter(|file| icon_file(file))
    }

    pub(super) fn web_link(&self) -> bool {
        self.target.as_deref().is_some_and(|path| {
            matches!(ext(path).as_deref(), Some("url" | "html" | "htm"))
                && local(path).is_some_and(|m| m.is_file())
        })
    }
}

fn link_bytes(path: &Path) -> Option<Vec<u8>> {
    let file = fs::File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !available(&meta) || meta.len() > MAX_LINK {
        return None;
    }
    let mut bytes = Vec::new();
    (&file).take(MAX_LINK + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_LINK {
        return None;
    }
    Some(bytes)
}

// Compare the complete launch data, including arguments, working directory,
// elevation flags and extra blocks. Only target timestamps are incidental.
pub(super) fn launch_signature(path: &Path) -> Option<Vec<u8>> {
    if ext(path)? != "lnk" {
        return None;
    }
    let mut bytes = link_bytes(path)?;
    let info = link_icon(&bytes)?;
    let target = info.target()?;
    if ext(target)? != "exe" {
        return None;
    }
    bytes.get_mut(28..52)?.fill(0);
    Some(bytes)
}

fn plain_link(bytes: &[u8]) -> bool {
    // HasArguments / RunAsUser: preserve explicit launch semantics.
    bytes
        .get(20..24)
        .is_some_and(|data| u32::from_le_bytes(data.try_into().unwrap()) & (0x20 | 0x2000) == 0)
}

pub(super) fn resources(path: &Path) -> Option<Resources> {
    match ext(path)?.as_str() {
        "exe" => Some(Resources {
            location: None,
            target: Some(path.to_owned()),
            arguments: String::new(),
        }),
        "lnk" => {
            let bytes = link_bytes(path)?;
            let mut candidates = link_icon(&bytes)?;
            // 某些本地入口只有 PIDL 或采用本机代码页，原始字段没有可读路径。
            // 仅此时借用启动预检的只读解析，结果仍须通过本地资源校验。
            if candidates.target.is_none()
                && !candidates.has_explicit()
                && fixed_volume_hint(&bytes)
            {
                candidates.target = raw_target(path);
            }
            Some(candidates)
        }
        _ => None,
    }
}

// 仅读取明确的「此电脑 / 固定盘」IDList 前缀作为尝试 GetPath 的条件。
// 未知布局、虚拟入口、网络位置均跳过。此提示不能代替对实际路径的 local 检查。
fn fixed_volume_hint(bytes: &[u8]) -> bool {
    use windows::Win32::UI::Shell::CLSID_MyComputer;
    if bytes.get(20).is_none_or(|flags| flags & 1 == 0) {
        return false;
    }
    let Some([lo, hi, ids @ ..]) = bytes.get(0x4c..) else {
        return false;
    };
    let Some(ids) = ids.get(..u16::from_le_bytes([*lo, *hi]) as usize) else {
        return false;
    };
    let [20, 0, 0x1f, _, rest @ ..] = ids else {
        return false;
    };
    let mut computer = [0; 16];
    computer[0..4].copy_from_slice(&CLSID_MyComputer.data1.to_le_bytes());
    computer[4..6].copy_from_slice(&CLSID_MyComputer.data2.to_le_bytes());
    computer[6..8].copy_from_slice(&CLSID_MyComputer.data3.to_le_bytes());
    computer[8..].copy_from_slice(&CLSID_MyComputer.data4);
    let Some([_, _, 0x2f, letter, b':', b'\\', 0, ..]) = rest.strip_prefix(&computer) else {
        return false;
    };
    let drive = [*letter as u16, 58, 92, 0];
    letter.is_ascii_alphabetic() && unsafe { GetDriveTypeW(drive.as_ptr()) == DRIVE_FIXED }
}

// 只解析 .lnk 内的 LinkInfo / StringData。参数仅用于入口分类，不解析网络目标或执行参数。
fn link_icon(bytes: &[u8]) -> Option<Resources> {
    let dword =
        |offset| Some(u32::from_le_bytes(bytes.get(offset..offset + 4)?.try_into().ok()?) as usize);
    let word =
        |offset| Some(u16::from_le_bytes(bytes.get(offset..offset + 2)?.try_into().ok()?) as usize);
    if dword(0)? != 0x4c
        || bytes.get(4..20)? != [1, 20, 2, 0, 0, 0, 0, 0, 192, 0, 0, 0, 0, 0, 0, 70]
    {
        return None;
    }
    let flags = dword(20)?;
    let mut pos = 0x4c;
    if flags & 1 != 0 {
        pos += 2 + word(pos)?;
    }
    let mut target = None;
    if flags & 2 != 0 {
        let end = pos + dword(pos)?;
        let info = bytes.get(pos..end)?;
        if dword(pos + 8)? & 1 != 0 {
            if dword(pos + 4)? >= 36 && dword(pos + 28)? > 0 {
                let units: Vec<_> = info
                    .get(dword(pos + 28)?..)?
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|p| u16::from_le_bytes([p[0], p[1]]))
                    .take_while(|&v| v != 0)
                    .collect();
                target = String::from_utf16(&units).ok();
            } else if dword(pos + 16)? > 0 {
                let data = info.get(dword(pos + 16)?..)?.split(|&b| b == 0).next()?;
                target = std::str::from_utf8(data).ok().map(str::to_owned);
            }
        }
        pos = end;
    }
    let target = target.as_deref().and_then(expand);
    let unicode = flags & 0x80 != 0;
    let mut arguments = String::new();
    for bit in [4, 8, 16, 32, 64] {
        if flags & bit == 0 {
            continue;
        }
        let count = word(pos)?;
        pos += 2;
        let end = pos + count * if unicode { 2 } else { 1 };
        let field = bytes.get(pos..end)?;
        if matches!(bit, 32 | 64) && count > 0 {
            let text = if unicode {
                let units: Vec<_> = field
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|p| u16::from_le_bytes([p[0], p[1]]))
                    .collect();
                String::from_utf16(&units).ok()
            } else {
                std::str::from_utf8(field).ok().map(str::to_owned)
            };
            if bit == 64 {
                return Some(Resources {
                    location: Some((text?, dword(0x38)? as i32)),
                    target,
                    arguments,
                });
            }
            arguments = text.unwrap_or_default();
        }
        pos = end;
    }
    Some(Resources {
        location: None,
        target,
        arguments,
    })
}

#[test]
fn sibling_survives_a_directory_read_error() {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("igo-menu-{}-{nonce}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let children = ["A", "B"].map(|s| root.join(s));
    for child in &children {
        fs::create_dir(child).unwrap();
        fs::write(child.join("sample.lnk"), b"").unwrap();
    }
    let first = std::cell::Cell::new(true);
    let mut entries = Vec::new();
    let partial = collect_with("test", &root, &mut entries, |dir| {
        if dir != root && first.replace(false) {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        fs::read_dir(dir)
    });
    let mut complete = Vec::new();
    collect("test", &root, &mut complete).unwrap();
    for child in &children {
        fs::remove_file(child.join("sample.lnk")).unwrap();
        fs::remove_dir(child).unwrap();
    }
    fs::remove_dir(root).unwrap();
    assert!(partial.is_err());
    assert_eq!(entries.len(), 1);
    assert_eq!(complete.len(), 2);
    assert!(complete.contains(&entries[0]));
}

#[test]
fn rejected_icon_location_does_not_discard_local_target() {
    // 不打开任何目标。只在内存中合成含负图标索引的 .lnk 字段。
    let mut data = vec![0u8; 0x4c];
    data[0] = 0x4c;
    data[4..20].copy_from_slice(&[1, 20, 2, 0, 0, 0, 0, 0, 192, 0, 0, 0, 0, 0, 0, 70]);
    data[20] = 2 | 64;
    data[0x38..0x3c].copy_from_slice(&(-42i32).to_le_bytes());
    let target = b"C:\\Sample\\Tool.exe\0";
    for field in [28 + target.len() as u32, 28, 1, 0, 28, 0, 0] {
        data.extend(field.to_le_bytes());
    }
    data.extend(target);
    let location = br"\\server\share\icon.dll";
    data.extend((location.len() as u16).to_le_bytes());
    data.extend(location);
    let source = link_icon(&data).unwrap();
    assert_eq!(source.location.as_ref().map(|(_, index)| *index), Some(-42));
    assert_eq!(
        source.target.as_deref(),
        Some(Path::new(r"C:\Sample\Tool.exe"))
    );
    assert!(source.explicit().is_none());
    data.pop();
    assert!(link_icon(&data).is_none());
}

#[test]
fn shortcut_arguments_are_separate_from_target_and_icon() {
    let mut data = vec![0u8; 0x4c];
    data[0] = 0x4c;
    data[4..20].copy_from_slice(&[1, 20, 2, 0, 0, 0, 0, 0, 192, 0, 0, 0, 0, 0, 0, 70]);
    data[20] = 2 | 16 | 32 | 64 | 128;
    let target = b"C:\\Sample\\Tool.exe\0";
    for field in [28 + target.len() as u32, 28, 1, 0, 28, 0, 0] {
        data.extend(field.to_le_bytes());
    }
    data.extend(target);
    for value in [r"C:\示例目录", "--uninstall", r"C:\Sample\Tool.ico"] {
        data.extend((value.encode_utf16().count() as u16).to_le_bytes());
        data.extend(value.encode_utf16().flat_map(u16::to_le_bytes));
    }
    assert!(!plain_link(&data));
    let fields = link_icon(&data).unwrap();
    assert_eq!(fields.arguments, "--uninstall");
    assert_eq!(fields.target.unwrap(), Path::new(r"C:\Sample\Tool.exe"));
    assert_eq!(fields.location.unwrap().0, r"C:\Sample\Tool.ico");
    assert!(link_icon(&data[..data.len() - 3]).is_none());
}
