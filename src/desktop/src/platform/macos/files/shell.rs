use super::scope::{Checks, Identity, NoDownload, UNAVAILABLE, normalize};
use objc2::{MainThreadMarker, rc::autoreleasepool};
use objc2_app_kit::{NSModalResponseCancel, NSModalResponseOK, NSOpenPanel, NSWorkspace};
use objc2_foundation::{
    NSFileManager, NSSearchPathDirectory as Directory, NSSearchPathDomainMask, NSString, NSURL,
};
use std::{
    fs::File,
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::{Path, PathBuf},
};

pub fn defaults(enabled: [bool; 3]) -> [Option<PathBuf>; 3] {
    let ids = [
        Directory::DesktopDirectory,
        Directory::DocumentDirectory,
        Directory::DownloadsDirectory,
    ];
    autoreleasepool(|_| {
        let manager = NSFileManager::defaultManager();
        std::array::from_fn(|i| {
            if !enabled[i] {
                return None;
            }
            manager
                .URLsForDirectory_inDomains(ids[i], NSSearchPathDomainMask::UserDomainMask)
                .firstObject()?
                .to_file_path()
                .filter(|path| path.is_absolute())
        })
    })
}

pub fn choose(_owner: isize) -> Result<Option<PathBuf>, String> {
    let mtm = MainThreadMarker::new().ok_or("目录选择器必须在主线程运行")?;
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setTitle(Some(&NSString::from_str("选择本地文件夹")));
    panel.setPrompt(Some(&NSString::from_str("添加")));
    panel.setCanChooseDirectories(true);
    panel.setCanChooseFiles(false);
    panel.setCanCreateDirectories(false);
    panel.setResolvesAliases(false);
    panel.setAllowsMultipleSelection(false);
    let result = panel.runModal();
    if result == NSModalResponseCancel {
        return Ok(None);
    }
    if result != NSModalResponseOK {
        return Err("无法选择本地目录".into());
    }
    let path = panel
        .URLs()
        .firstObject()
        .and_then(|url| url.to_file_path())
        .ok_or(UNAVAILABLE)?;
    normalize(&path).map(Some)
}

pub(super) fn bundle(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
        return false;
    };
    const PACKAGES: &[&str] = &[
        "app",
        "appex",
        "service",
        "bundle",
        "framework",
        "plugin",
        "kext",
        "workflow",
        "prefpane",
        "pkg",
        "mpkg",
        "action",
        "osax",
        "xpc",
        "qlgenerator",
        "saver",
        "component",
        "audiounit",
        "photoslibrary",
    ];
    PACKAGES.contains(&ext.to_ascii_lowercase().as_str())
}

// Unknown associations, scripts and installers are reveal-only. Avoid even
// asking Launch Services to open a document if its file is executable.
pub fn can_open(path: &Path, is_dir: bool) -> bool {
    if is_dir {
        return !bundle(path);
    }
    let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
        return false;
    };
    const DOCUMENTS: &[&str] = &[
        "txt", "md", "log", "csv", "tsv", "rtf", "pdf", "doc", "docx", "xls", "xlsx", "ppt",
        "pptx", "odt", "ods", "odp", "pages", "numbers", "key", "epub", "json", "xml", "yaml",
        "yml", "png", "jpg", "jpeg", "gif", "bmp", "heic", "heif", "tif", "tiff", "webp", "avif",
        "svg", "psd", "raw", "dng", "mp3", "m4a", "wav", "flac", "aiff", "mp4", "m4v", "mov",
        "mkv", "avi", "webm",
    ];
    DOCUMENTS.contains(&ext.to_ascii_lowercase().as_str())
}

pub(super) fn plain_file(file: &File) -> bool {
    if !file
        .metadata()
        .is_ok_and(|m| m.is_file() && m.mode() & 0o111 == 0)
    {
        return false;
    }
    // Finder aliases can have an unremarkable extension. FinderInfo uses
    // big-endian flags at byte 8. Fail closed if the metadata is unreadable.
    let mut data = [0u8; 32];
    // SAFETY: the descriptor remains open and data has exactly the stated size.
    let n = unsafe {
        libc::fgetxattr(
            file.as_raw_fd(),
            c"com.apple.FinderInfo".as_ptr(),
            data.as_mut_ptr().cast(),
            data.len(),
            0,
            0,
        )
    };
    if n < 0 {
        return matches!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ENOATTR | libc::ENOTSUP)
        );
    }
    n >= 10 && u16::from_be_bytes([data[8], data[9]]) & 0x8000 == 0
}

pub fn open_checked(
    roots: &[PathBuf],
    path: &Path,
    is_dir: bool,
    locate: bool,
    expected: Identity,
) -> Result<(), String> {
    let _policy = NoDownload::enter().ok_or(UNAVAILABLE)?;
    let mut checks = Checks::new(roots);
    let (real, guard) = checks.verified(path, is_dir, expected).ok_or(UNAVAILABLE)?;
    autoreleasepool(|_| {
        let workspace = NSWorkspace::sharedWorkspace();
        let name = NSString::from_str(real.to_str().ok_or(UNAVAILABLE)?);
        if locate {
            return workspace
                .selectFile_inFileViewerRootedAtPath(Some(&name), &NSString::from_str(""))
                .then_some(())
                .ok_or_else(|| "无法在访达中定位".into());
        }
        if !can_open(&real, is_dir)
            || if is_dir {
                workspace.isFilePackageAtPath(&name)
            } else {
                !plain_file(&guard)
            }
        {
            return Err("此类型可能执行程序，请选择定位".into());
        }
        let url = if is_dir {
            NSURL::from_directory_path(&real)
        } else {
            NSURL::from_file_path(&real)
        }
        .ok_or(UNAVAILABLE)?;
        // Recheck after the package lookup. Only the original in-scope file
        // URL is submitted, never a command line or user-supplied URL scheme.
        checks
            .verified(&real, is_dir, expected)
            .ok_or(UNAVAILABLE)?;
        workspace
            .openURL(&url)
            .then_some(())
            .ok_or_else(|| "无法打开，请检查默认应用".into())
    })
}
