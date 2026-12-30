//! Windows 应用入口。由调用者安排在工作线程上同步执行。
//! 快照只用于显示。执行、定位和取图时重新核验入口，不执行缓存中的命令行。

mod icons;
mod reuse;
mod shortcuts;
#[cfg(test)]
mod tests;

use igo_core::{AppEntry, AppKind};
use std::path::{Path, PathBuf};
use windows::{
    Win32::{
        Foundation::RPC_E_CHANGED_MODE,
        System::Com::{
            CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance,
            CoInitializeEx, CoTaskMemFree, CoUninitialize,
        },
        UI::{Shell::*, WindowsAndMessaging::SW_SHOWNORMAL},
    },
    core::{HSTRING, PCWSTR, PWSTR, w},
};

const UNAVAILABLE: &str = "应用入口已失效或发生变化，请刷新应用目录";

struct Apartment(bool);

impl Apartment {
    fn enter() -> Result<Self, String> {
        // 已由宿主初始化为 MTA 时沿用该单元，不能替宿主调用 CoUninitialize。
        let status = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if status == RPC_E_CHANGED_MODE {
            return Ok(Self(false));
        }
        status.ok().map_err(|_| "无法初始化 Windows Shell")?;
        Ok(Self(true))
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() }
        }
    }
}

// 仅接收 Shell 返回、由调用者拥有的任务分配器字符串。
fn take_text(value: PWSTR) -> Option<String> {
    if value.is_null() {
        return None;
    }
    unsafe {
        let text = value.to_string().ok();
        CoTaskMemFree(Some(value.0.cast()));
        text
    }
}

fn menus() -> impl Iterator<Item = Option<(&'static str, PathBuf)>> {
    [
        ("user", FOLDERID_StartMenu),
        ("common", FOLDERID_CommonStartMenu),
    ]
    .into_iter()
    .map(|(scope, folder)| {
        let path = unsafe { SHGetKnownFolderPath(&folder, KF_FLAG_DONT_VERIFY, None).ok()? };
        Some((scope, PathBuf::from(take_text(path)?)))
    })
}

// AppsFolder 也含传统桌面入口。只接收包族名!应用 ID，避免二次收录普通快捷方式。
fn package_id(source: &str) -> bool {
    let Some((family, app)) = source.split_once('!') else {
        return false;
    };
    let Some((name, publisher)) = family.rsplit_once('_') else {
        return false;
    };
    let valid = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
    };
    source.len() <= 130 && publisher.len() == 13 && valid(name) && valid(publisher) && valid(app)
}

fn package_entry(item: &IShellItem) -> Option<AppEntry> {
    let text = |format| take_text(unsafe { item.GetDisplayName(format).ok()? });
    let source = text(SIGDN_PARENTRELATIVEPARSING)?;
    if !package_id(&source) {
        return None;
    }
    let name = text(SIGDN_NORMALDISPLAY)?;
    (!name.trim().is_empty()).then(|| AppEntry {
        id: format!("package:{source}"),
        name,
        source,
        kind: AppKind::Packaged,
    })
}

fn collect_packages(entries: &mut Vec<AppEntry>) -> windows::core::Result<()> {
    unsafe {
        let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        loop {
            let mut slot = [None];
            let mut count = 0;
            items.Next(&mut slot, Some(&mut count))?;
            if count == 0 {
                break;
            }
            if let Some(entry) = slot[0].as_ref().and_then(package_entry) {
                entries.push(entry);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
pub fn discover() -> Result<Vec<AppEntry>, String> {
    discover_progress(|_| {}).map(|scan| scan.entries)
}

pub(crate) struct Discovery {
    pub entries: Vec<AppEntry>,
    pub complete: bool,
}

pub(crate) fn discover_progress(
    menus_ready: impl FnOnce(&[AppEntry]),
) -> Result<Discovery, String> {
    let _com = Apartment::enter()?;
    discover_sources(menus(), menus_ready, collect_packages)
}

fn discover_sources(
    roots: impl IntoIterator<Item = Option<(&'static str, PathBuf)>>,
    menus_ready: impl FnOnce(&[AppEntry]),
    packages: impl FnOnce(&mut Vec<AppEntry>) -> windows::core::Result<()>,
) -> Result<Discovery, String> {
    let mut entries = Vec::new();
    let mut complete = true;
    for menu in roots {
        let Some((scope, root)) = menu else {
            complete = false;
            continue;
        };
        complete &= shortcuts::collect(scope, &root, &mut entries).is_ok();
    }
    if !entries.is_empty() {
        menus_ready(&entries);
    }
    // Always query AppsFolder, even when a menu root was inaccessible.
    complete &= packages(&mut entries).is_ok();
    if entries.is_empty() {
        return Err(if complete {
            "没有发现可用的应用入口"
        } else {
            "应用目录读取不完整，请稍后刷新"
        }
        .into());
    }
    entries.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    entries.dedup_by(|a, b| a.id == b.id);
    Ok(Discovery { entries, complete })
}

fn checked_package(app: &AppEntry) -> Option<IShellItem> {
    if !package_id(&app.source) {
        return None;
    }
    let path = HSTRING::from(format!(r"shell:AppsFolder\{}", app.source));
    let item: IShellItem = unsafe { SHCreateItemFromParsingName(&path, None).ok()? };
    (package_entry(&item)? == *app).then_some(item)
}

// Never rewrite the snapshot or the user's shortcuts. Choose an existing
// favorite or the most recently used identity before hiding equivalent copies.
pub(crate) fn unique_launchers(entries: &mut Vec<AppEntry>, usage: &igo_core::Usage) {
    use std::collections::HashMap;
    let mut groups = HashMap::<&str, Vec<usize>>::new();
    for (i, app) in entries.iter().enumerate() {
        if app.kind == AppKind::Shortcut {
            groups.entry(&app.name).or_default().push(i);
        }
    }
    let mut keep = vec![true; entries.len()];
    for (_, mut group) in groups.into_iter().filter(|(_, g)| g.len() > 1) {
        group.sort_by_key(|&i| {
            let id = &entries[i].id;
            (
                usage
                    .favorites
                    .iter()
                    .chain(&usage.recent)
                    .position(|v| v == id)
                    .unwrap_or(usize::MAX),
                id,
            )
        });
        let mut seen = std::collections::HashSet::new();
        for i in group {
            if let Some(signature) =
                checked_shortcut(&entries[i]).and_then(shortcuts::launch_signature)
            {
                keep[i] = seen.insert(signature);
            }
        }
    }
    let mut flags = keep.into_iter();
    entries.retain(|_| flags.next().unwrap());
}

fn checked_shortcut(app: &AppEntry) -> Option<&Path> {
    let path = Path::new(&app.source);
    let (scope, root) = menus().flatten().find(|(_, root)| path.starts_with(root))?;
    entry_under(app, scope, &root)
}

pub(crate) fn catalog(mut entries: Vec<AppEntry>, usage: &igo_core::Usage) -> igo_core::Catalog {
    unique_launchers(&mut entries, usage);
    let roots: Vec<_> = menus().flatten().collect();
    igo_core::Catalog::with_launch_hints(entries, |app| {
        if app.kind != AppKind::Shortcut {
            return None;
        }
        let (scope, root) = roots
            .iter()
            .find(|(_, root)| Path::new(&app.source).starts_with(root))?;
        shortcuts::launch_hint(entry_under(app, scope, root)?)
    })
}

fn entry_under<'a>(app: &'a AppEntry, scope: &str, root: &Path) -> Option<&'a Path> {
    let path = Path::new(&app.source);
    let expected = shortcuts::entry(scope, root, path)?;
    (expected == *app && shortcuts::local(path)?.is_file()).then_some(path)
}

fn open_entry(
    path: &Path,
    show: windows::Win32::UI::WindowsAndMessaging::SHOW_WINDOW_CMD,
    new_instance: bool,
) -> Result<(), String> {
    // 不调用 Resolve，以免 Shell 搜寻替代目标。保留来源句柄至 Shell 返回。
    let (_guard, target) = shortcuts::verify_launch(path).map_err(|problem| problem.message())?;
    if !new_instance
        && let Some(path) = target.as_deref()
        && let Some(result) = reuse::Target::Executable(path).activate_existing()
    {
        return result;
    }
    let file = HSTRING::from(path.as_os_str());
    let mut request = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("open"),
        lpFile: PCWSTR(file.as_ptr()),
        nShow: show.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut request) }.map_err(|_| "Windows 未能打开应用入口".into())
}

pub fn launch(app: &AppEntry, new_instance: bool) -> Result<(), String> {
    let _com = Apartment::enter()?;
    match app.kind {
        AppKind::Shortcut => {
            // 保留 .lnk 的参数、工作目录和启动方式，不经 cmd 或自行拆分目标。
            let path = checked_shortcut(app).ok_or(UNAVAILABLE)?;
            open_entry(path, SW_SHOWNORMAL, new_instance)
        }
        AppKind::Packaged => {
            checked_package(app).ok_or(UNAVAILABLE)?;
            if !new_instance
                && let Some(result) = reuse::Target::Package(&app.source).activate_existing()
            {
                return result;
            }
            let manager: IApplicationActivationManager = unsafe {
                CoCreateInstance(
                    &ApplicationActivationManager,
                    None,
                    CLSCTX_LOCAL_SERVER | CLSCTX_INPROC_SERVER,
                )
            }
            .map_err(|_| "无法连接 Windows 应用激活服务")?;
            unsafe { manager.ActivateApplication(&HSTRING::from(&app.source), None, AO_NONE) }
                .map(|_| ())
                .map_err(|_| "Windows 未能激活打包应用".into())
        }
    }
}

pub fn locate(app: &AppEntry) -> Result<(), String> {
    if app.kind != AppKind::Shortcut {
        return Err("打包应用没有可定位的开始菜单文件".into());
    }
    let _com = Apartment::enter()?;
    let path = checked_shortcut(app).ok_or(UNAVAILABLE)?;
    with_location(path, |pidl| {
        unsafe { SHOpenFolderAndSelectItems(pidl, None, 0) }
            .map_err(|_| "无法在资源管理器中定位应用入口".into())
    })
}

// 解析后再核对一次选中的确实是原入口，不跟随快捷方式或拼接命令行。
fn with_location(
    path: &Path,
    select: impl FnOnce(*const Common::ITEMIDLIST) -> Result<(), String>,
) -> Result<(), String> {
    unsafe {
        let mut pidl = std::ptr::null_mut();
        SHParseDisplayName(&HSTRING::from(path.as_os_str()), None, &mut pidl, 0, None)
            .map_err(|_| UNAVAILABLE)?;
        if pidl.is_null() {
            return Err(UNAVAILABLE.into());
        }
        let actual = SHGetNameFromIDList(pidl, SIGDN_FILESYSPATH)
            .ok()
            .and_then(take_text);
        let result = if actual.as_deref().map(Path::new) == Some(path) {
            select(pidl)
        } else {
            Err(UNAVAILABLE.into())
        };
        CoTaskMemFree(Some(pidl.cast()));
        result
    }
}

/// 输出非预乘 sRGBA8。无图、资源不安全或入口失效时保留调用方占位图。
pub fn icon(app: &AppEntry, size: u32) -> Option<Vec<u8>> {
    icon_with_source(app, size).map(|(pixels, _)| pixels)
}

/// 只查询 HTTPS 协议关联。图标路径不参与实际搜索或启动。
pub fn browser_icon(size: u32) -> Option<Vec<u8>> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows_sys::Win32::UI::Shell::{
        ASSOCF_IS_PROTOCOL, ASSOCSTR_EXECUTABLE, AssocQueryStringW,
    };

    if !(1..=256).contains(&size) {
        return None;
    }
    let _com = Apartment::enter().ok()?;
    let mut path = vec![0u16; 32768];
    let mut len = path.len() as u32;
    // SAFETY: 两个协议字符串均以 NUL 结尾，len 表示可写 UTF-16 单元数。
    let status = unsafe {
        AssocQueryStringW(
            ASSOCF_IS_PROTOCOL,
            ASSOCSTR_EXECUTABLE,
            windows_sys::w!("https"),
            windows_sys::w!("open"),
            path.as_mut_ptr(),
            &mut len,
        )
    };
    if status != 0 {
        return None;
    }
    let path = PathBuf::from(OsString::from_wide(
        path.get(..len.checked_sub(1)? as usize)?,
    ));
    if !path.extension()?.eq_ignore_ascii_case("exe") || !shortcuts::local(&path)?.is_file() {
        return None;
    }
    icons::extract(&path, 0, size as usize)
}

#[derive(Debug, Eq, PartialEq, Ord, PartialOrd)]
enum IconSource {
    Explicit,
    LocalTarget,
    TargetFallback,
    SystemDefault,
    SystemWeb,
    Package,
}

fn icon_with_source(app: &AppEntry, size: u32) -> Option<(Vec<u8>, IconSource)> {
    if !(1..=256).contains(&size) {
        return None;
    }
    let size = size as usize;
    let _com = Apartment::enter().ok()?;
    match app.kind {
        AppKind::Shortcut => {
            let resources = shortcuts::resources(checked_shortcut(app)?)?;
            let explicit = resources.explicit();
            if let Some((path, index)) = &explicit
                && let Some(pixels) = icons::extract(path, *index, size)
            {
                return Some((pixels, IconSource::Explicit));
            }
            if resources.web_link() {
                // 不读取网址，也不查询浏览器或远端站点的图标。
                return Some((icons::stock(SIID_INTERNET, size)?, IconSource::SystemWeb));
            }
            let target = resources.target()?;
            let attempted = explicit.is_some_and(|(path, index)| path == target && index == 0);
            if !attempted && let Some(pixels) = icons::extract(target, 0, size) {
                let source = if resources.has_explicit() {
                    IconSource::TargetFallback
                } else {
                    IconSource::LocalTarget
                };
                return Some((pixels, source));
            }
            // 无自带图标的本地 exe 使用 Windows 标准应用图形。不要把系统图计为自带资源。
            if target.extension()?.eq_ignore_ascii_case("exe") {
                return Some((
                    icons::stock(SIID_APPLICATION, size)?,
                    IconSource::SystemDefault,
                ));
            }
            None
        }
        AppKind::Packaged => Some((
            icons::package(&checked_package(app)?, size)?,
            IconSource::Package,
        )),
    }
}
