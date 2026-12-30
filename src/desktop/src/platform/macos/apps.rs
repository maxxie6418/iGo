//! 只在常用应用目录发现真实 .app。缓存是显示快照，执行与取图前从磁盘复核。
use igo_core::{AppEntry, AppKind};
use objc2::rc::autoreleasepool;
use objc2_app_kit::NSWorkspace;
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGImageAlphaInfo, CGInterpolationQuality,
    kCGColorSpaceSRGB,
};
use objc2_foundation::{
    NSBundle, NSData, NSDictionary, NSFileManager, NSLocale, NSPoint, NSPropertyListReadOptions,
    NSPropertyListSerialization, NSRect, NSSize, NSString, NSURL,
};
use std::{
    fs,
    io::{self, Read},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Component, Path, PathBuf},
};

#[cfg(test)]
#[path = "apps/tests.rs"]
mod tests;

const UNAVAILABLE: &str = "应用入口已变化或无法读取，请按 F5 刷新";
const MAX_DEPTH: usize = 4;

// Safari 的 /Applications 入口在部分系统上是符号链接，直接读取 Apple 的系统目录。
// Finder 是唯一单独加入的应用，避免遍历 CoreServices 中的后台进程。
fn roots() -> Vec<PathBuf> {
    let mut paths = vec![PathBuf::from("/Applications")];
    if let Some(home) = std::env::home_dir().filter(|dir| dir.is_absolute()) {
        paths.push(home.join("Applications"));
    }
    paths.extend([
        PathBuf::from("/System/Applications"),
        PathBuf::from("/System/Cryptexes/App/System/Applications"),
        PathBuf::from("/System/Library/CoreServices/Applications"),
        PathBuf::from("/System/Library/CoreServices/Finder.app"),
    ]);
    paths
}

fn bundle(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
}

fn group(path: &Path) -> bool {
    // 包内辅助程序、插件和文档包都不进入应用目录。
    path.extension()
        .is_none_or(|ext| ext.eq_ignore_ascii_case("localized"))
}

fn display_name(path: &NSString) -> String {
    // 未声明语言的命令行构建中 Finder 显示名可能退回英语。明确按用户语言取包内名称。
    if objc2::available!(macos = 15.4)
        && let Some(bundle) = NSBundle::bundleWithPath(path)
    {
        let languages = NSLocale::preferredLanguages();
        let table = NSString::from_str("InfoPlist");
        for key in ["CFBundleDisplayName", "CFBundleName"] {
            let value = bundle
                .localizedStringForKey_value_table_localizations(
                    &NSString::from_str(key),
                    None,
                    Some(&table),
                    &languages,
                )
                .to_string();
            if !value.trim().is_empty() && value != key {
                return value;
            }
        }
    }
    let name = NSFileManager::defaultManager()
        .displayNameAtPath(path)
        .to_string();
    name.strip_suffix(".app").unwrap_or(&name).to_owned()
}

fn identifier(path: &Path) -> io::Result<Option<String>> {
    // NSBundle 缓存 Info.plist。重读当前清单，避免同一路径换包后仍使用原身份。
    const LIMIT: u64 = 4 * 1024 * 1024;
    let contents = path.join("Contents");
    let bin = contents.join("MacOS");
    if !fs::symlink_metadata(&contents)?.is_dir() || !fs::symlink_metadata(&bin)?.is_dir() {
        return Ok(None);
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(contents.join("Info.plist"))?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > LIMIT {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Ok(None);
    }
    // SAFETY: 使用不可变数据，不请求可选的格式输出。
    let Ok(value) = (unsafe {
        NSPropertyListSerialization::propertyListWithData_options_format_error(
            &NSData::with_bytes(&bytes),
            NSPropertyListReadOptions::Immutable,
            std::ptr::null_mut(),
        )
    }) else {
        return Ok(None);
    };
    let Some(dict) = value.downcast_ref::<NSDictionary>() else {
        return Ok(None);
    };
    let string = |key: &str| {
        let item = dict.objectForKey(&NSString::from_str(key))?;
        Some(item.downcast_ref::<NSString>()?.to_string())
    };
    let (Some(id), Some(executable)) = (string("CFBundleIdentifier"), string("CFBundleExecutable"))
    else {
        return Ok(None);
    };
    if string("CFBundlePackageType").as_deref() != Some("APPL")
        || id.is_empty()
        || id.contains([':', '/'])
        || id.chars().any(char::is_control)
        || executable.contains('/')
        || executable.chars().any(char::is_control)
        || Path::new(&executable).file_name().is_none()
    {
        return Ok(None);
    }
    let file = fs::symlink_metadata(bin.join(executable))?;
    Ok((file.is_file() && file.permissions().mode() & 0o111 != 0).then_some(id))
}

fn entry(path: &Path) -> io::Result<Option<AppEntry>> {
    let Some(source) = path.to_str().filter(|s| !s.chars().any(char::is_control)) else {
        return Ok(None);
    };
    autoreleasepool(|_| {
        let Some(id) = identifier(path)? else {
            return Ok(None);
        };
        let name = display_name(&NSString::from_str(source));
        // 名称和版本号不参与身份。相同包标识的不同安装副本仍可独立选择。
        Ok(
            (!name.trim().is_empty() && !name.chars().any(char::is_control)).then(|| AppEntry {
                id: format!("bundle:{id}:{source}"),
                name,
                source: source.into(),
                kind: AppKind::Bundle,
            }),
        )
    })
}

pub(crate) struct Discovery {
    pub entries: Vec<AppEntry>,
    pub complete: bool,
}

impl Discovery {
    fn visit(&mut self, path: &Path, depth: usize) -> io::Result<()> {
        if bundle(path) {
            if let Some(app) = entry(path)? {
                self.entries.push(app);
            }
        } else if depth < MAX_DEPTH && (depth == 0 || group(path)) {
            for item in fs::read_dir(path)? {
                let Ok(item) = item else {
                    self.complete = false;
                    continue;
                };
                if item.file_name().as_encoded_bytes().starts_with(b".") {
                    continue;
                }
                match item.file_type() {
                    Ok(kind) if kind.is_dir() => {
                        if let Err(e) = self.visit(&item.path(), depth + 1)
                            && e.kind() != io::ErrorKind::NotFound
                        {
                            self.complete = false;
                        }
                    }
                    Err(_) => self.complete = false,
                    _ => {}
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn discover_progress(ready: impl FnOnce(&[AppEntry])) -> Result<Discovery, String> {
    let mut scan = Discovery {
        entries: vec![],
        complete: true,
    };
    let mut ready = Some(ready);
    for root in roots() {
        // 用户应用先返回。缺少可选目录不妨碍其余来源和缓存。
        if root == Path::new("/System/Applications")
            && !scan.entries.is_empty()
            && let Some(send) = ready.take()
        {
            send(&scan.entries);
        }
        match fs::symlink_metadata(&root) {
            Ok(meta) if meta.is_dir() => scan.complete &= scan.visit(&root, 0).is_ok(),
            Err(e) if e.kind() != io::ErrorKind::NotFound => scan.complete = false,
            _ => {}
        }
    }
    if scan.entries.is_empty() {
        return Err("没有发现可用的应用，请按 F5 刷新".into());
    }
    scan.entries.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    scan.entries.dedup_by(|a, b| a.id == b.id);
    Ok(scan)
}

fn checked(app: &AppEntry) -> Option<()> {
    let path = Path::new(&app.source);
    if app.kind != AppKind::Bundle || !bundle(path) {
        return None;
    }
    let mut current = roots().into_iter().find(|root| path.starts_with(root))?;
    let relative = path.strip_prefix(&current).ok()?.to_path_buf();
    if !fs::symlink_metadata(&current).ok()?.is_dir() {
        return None;
    }
    for (depth, part) in relative.components().enumerate() {
        let Component::Normal(name) = part else {
            return None;
        };
        if depth >= MAX_DEPTH || name.as_encoded_bytes().starts_with(b".") || !group(&current) {
            return None;
        }
        current.push(name);
        if !fs::symlink_metadata(&current).ok()?.is_dir() {
            return None;
        }
    }
    (entry(&current).ok()?? == *app).then_some(())
}

pub fn launch(app: &AppEntry, new_instance: bool) -> Result<(), String> {
    checked(app).ok_or(UNAVAILABLE)?;
    if new_instance {
        // Ask Launch Services for another instance of this exact bundle.
        return std::process::Command::new("/usr/bin/open")
            .args(["-n", &app.source])
            .status()
            .ok()
            .filter(|status| status.success())
            .map(|_| ())
            .ok_or_else(|| "macOS 未能再次打开此应用".into());
    }
    // The normal Launch Services reopen event lets apps restore minimized
    // windows or recreate their last closed window. Activation alone cannot.

    autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(&app.source), true);
        NSWorkspace::sharedWorkspace()
            .openURL(&url)
            .then_some(())
            .ok_or_else(|| "macOS 未能打开应用".into())
    })
}

pub fn locate(app: &AppEntry) -> Result<(), String> {
    checked(app).ok_or(UNAVAILABLE)?;
    autoreleasepool(|_| {
        NSWorkspace::sharedWorkspace()
            .selectFile_inFileViewerRootedAtPath(
                Some(&NSString::from_str(&app.source)),
                &NSString::from_str(""),
            )
            .then_some(())
            .ok_or_else(|| "无法在访达中定位应用".into())
    })
}

/// 在图标工作线程内完成取图和离屏绘制。仅向 Slint 传回非预乘 sRGBA8。
pub fn icon(app: &AppEntry, size: u32) -> Option<Vec<u8>> {
    if !(1..=256).contains(&size) {
        return None;
    }
    checked(app)?;
    file_icon(&NSString::from_str(&app.source), size)
}

/// 固定示例地址只用于 Launch Services 关联查询，不发起请求。
pub fn browser_icon(size: u32) -> Option<Vec<u8>> {
    if !(1..=256).contains(&size) {
        return None;
    }
    autoreleasepool(|_| {
        let url = NSURL::URLWithString(&NSString::from_str("https://example.invalid/"))?;
        let app = NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&url)?;
        let path = app.path()?;
        file_icon(&path, size)
    })
}

fn file_icon(path: &NSString, size: u32) -> Option<Vec<u8>> {
    autoreleasepool(|_| {
        let side = size as usize;
        let mut pixels = vec![0u8; side * side * 4];
        let rect = NSRect::new(NSPoint::ZERO, NSSize::new(size.into(), size.into()));
        let image = NSWorkspace::sharedWorkspace().iconForFile(path);
        let mut proposed = rect;
        // SAFETY: 仅使用调用期间有效的局部矩形。位图上下文独占像素数组并在读回前释放。
        unsafe {
            let cg = image.CGImageForProposedRect_context_hints(&mut proposed, None, None)?;
            let color = CGColorSpace::with_name(Some(kCGColorSpaceSRGB))?;
            let ctx = CGBitmapContextCreate(
                pixels.as_mut_ptr().cast(),
                side,
                side,
                8,
                side * 4,
                Some(&color),
                CGImageAlphaInfo::PremultipliedLast.0,
            )?;
            CGContext::set_interpolation_quality(Some(&ctx), CGInterpolationQuality::High);
            CGContext::draw_image(Some(&ctx), rect, Some(&cg));
        }
        for rgba in pixels.as_chunks_mut::<4>().0 {
            let alpha = u16::from(rgba[3]);
            if (1..255).contains(&alpha) {
                for c in &mut rgba[..3] {
                    *c = ((u16::from(*c) * 255 + alpha / 2) / alpha).min(255) as u8;
                }
            }
        }
        Some(pixels)
    })
}
