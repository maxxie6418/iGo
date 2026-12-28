use super::scope::{self, UNAVAILABLE};
use std::path::{Path, PathBuf};
use windows::{
    Win32::{
        Foundation::{ERROR_CANCELLED, HWND, RPC_E_CHANGED_MODE},
        System::Com::*,
        UI::{Shell::*, WindowsAndMessaging::SW_SHOWNORMAL},
    },
    core::{HRESULT, HSTRING, PWSTR, w},
};

struct Com(bool);
impl Com {
    fn enter() -> Result<Self, String> {
        let status = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if status == RPC_E_CHANGED_MODE {
            return Ok(Self(false));
        }
        status.ok().map_err(|_| "无法初始化 Windows Shell")?;
        Ok(Self(true))
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() }
        }
    }
}
fn take(value: PWSTR) -> Option<PathBuf> {
    if value.is_null() {
        return None;
    }
    unsafe {
        let text = value.to_string().ok();
        CoTaskMemFree(Some(value.0.cast()));
        text.map(PathBuf::from)
    }
}
// Keep a slot per known folder. A failed lookup must never turn into an
// empty path (or silently shift Documents into the Desktop slot).
pub fn defaults(enabled: [bool; 3]) -> [Option<PathBuf>; 3] {
    let ids = [FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads];
    std::array::from_fn(|i| {
        if !enabled[i] {
            return None;
        }
        unsafe { SHGetKnownFolderPath(&ids[i], KF_FLAG_DONT_VERIFY, None) }
            .ok()
            .and_then(take)
            .filter(|path| !path.as_os_str().is_empty())
    })
}

pub fn choose(owner: isize) -> Result<Option<PathBuf>, String> {
    let _com = Com::enter()?;
    let dialog = || -> windows::core::Result<_> {
        unsafe {
            let picker: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            picker.SetOptions(
                picker.GetOptions()?
                    | FOS_PICKFOLDERS
                    | FOS_FORCEFILESYSTEM
                    | FOS_NOCHANGEDIR
                    | FOS_PATHMUSTEXIST
                    | FOS_DONTADDTORECENT
                    | FOS_NODEREFERENCELINKS,
            )?;
            picker.SetTitle(w!("选择本地文件夹"))?;
            picker.Show((owner != 0).then_some(HWND(owner as _)))?;
            picker.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)
        }
    };
    match dialog() {
        Ok(text) => scope::normalize(&take(text).ok_or(UNAVAILABLE)?).map(Some),
        Err(e) if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => Ok(None),
        Err(_) => Err("无法选择本地目录".into()),
    }
}

fn locate_only(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|x| x.to_str()) else {
        return true;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "lnk"
            | "url"
            | "appref-ms"
            | "website"
            | "scf"
            | "library-ms"
            | "search-ms"
            | "exe"
            | "com"
            | "dll"
            | "scr"
            | "cpl"
            | "msc"
            | "msi"
            | "msp"
            | "mst"
            | "msix"
            | "appx"
            | "appxbundle"
            | "msixbundle"
            | "bat"
            | "cmd"
            | "reg"
            | "ps1"
            | "psm1"
            | "psd1"
            | "js"
            | "jse"
            | "vbs"
            | "vbe"
            | "ws"
            | "wsh"
            | "wsf"
            | "hta"
            | "chm"
            | "jar"
            | "py"
            | "pyw"
            | "pl"
            | "sh"
            | "ahk"
            | "pif"
            | "gadget"
            | "inf"
            | "ins"
            | "application"
            | "appinstaller"
    )
}

pub fn can_open(path: &Path, is_dir: bool) -> bool {
    is_dir || !locate_only(path)
}

pub fn open_checked(
    roots: &[PathBuf],
    path: &Path,
    is_dir: bool,
    locate: bool,
    expected: scope::Identity,
) -> Result<(), String> {
    let mut checks = scope::Checks::new(roots);
    let (path, _guard) = checks.verified(path, is_dir, expected).ok_or(UNAVAILABLE)?;
    if !locate && !can_open(&path, is_dir) {
        return Err("此类型可能执行程序，请选择定位".into());
    }
    let _com = Com::enter()?;
    unsafe {
        let mut pidl = std::ptr::null_mut();
        SHParseDisplayName(&HSTRING::from(path.as_os_str()), None, &mut pidl, 0, None)
            .map_err(|_| UNAVAILABLE)?;
        if pidl.is_null() {
            return Err(UNAVAILABLE.into());
        }
        let actual = SHGetNameFromIDList(pidl, SIGDN_FILESYSPATH)
            .ok()
            .and_then(take);
        let outcome = if actual.as_deref() != Some(path.as_path()) {
            Err(UNAVAILABLE.into())
        } else if locate {
            SHOpenFolderAndSelectItems(pidl, None, 0).map_err(|_| "无法在资源管理器中定位".into())
        } else {
            let mut info = SHELLEXECUTEINFOW {
                cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
                fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI | SEE_MASK_IDLIST,
                lpIDList: pidl.cast(),
                lpVerb: w!("open"),
                nShow: SW_SHOWNORMAL.0,
                ..Default::default()
            };
            ShellExecuteExW(&mut info).map_err(|_| "无法打开，请检查默认应用".into())
        };
        CoTaskMemFree(Some(pidl.cast()));
        outcome
    }
}
