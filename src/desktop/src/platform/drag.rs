//! Native Shell file export. Only the verified item is offered, as a copy.
use crate::App;
use windows::{
    Win32::{
        Foundation::HWND,
        System::{
            Com::IDataObject,
            Ole::{DROPEFFECT_COPY, OleInitialize, OleUninitialize},
        },
        UI::Shell::{BHID_DataObject, IShellItem, SHCreateItemFromParsingName, SHDoDragDrop},
    },
    core::HSTRING,
};

struct Ole;
impl Drop for Ole {
    fn drop(&mut self) {
        // SAFETY: a successful OleInitialize is balanced on the same UI thread.
        unsafe { OleUninitialize() }
    }
}

pub fn start(ui: &App, path: &str) -> Result<(), String> {
    let owner = super::window::handle(ui).ok_or("搜索窗口不可用")?;
    // SAFETY: the Winit owner and the verified local path stay live throughout
    // the synchronous drag. Shell provides the drop source and handles Escape.
    unsafe {
        OleInitialize(None).map_err(|_| "无法初始化系统拖放")?;
        let _ole = Ole;
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None)
            .map_err(|_| "文件已变化，请重新搜索")?;
        let data: IDataObject = item
            .BindToHandler(None, &BHID_DataObject)
            .map_err(|_| "此项目无法拖出")?;
        SHDoDragDrop(Some(HWND(owner)), &data, None, DROPEFFECT_COPY)
            .map_err(|_| "系统拖放不可用")?;
    }
    Ok(())
}
