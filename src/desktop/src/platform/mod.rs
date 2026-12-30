#[cfg_attr(target_os = "macos", path = "macos/apps.rs")]
pub mod apps;
#[cfg_attr(target_os = "macos", path = "macos/drag.rs")]
pub mod drag;
#[cfg_attr(target_os = "macos", path = "macos/files.rs")]
pub mod files;
pub mod folders;
pub mod hotkeys;
pub mod index_budget;
#[cfg_attr(target_os = "macos", path = "macos/media.rs")]
pub mod media;
pub mod model;
#[cfg_attr(target_os = "macos", path = "macos/note.rs")]
pub mod note;
pub mod note_common;
pub mod reminder_time;
pub mod update;
pub mod web;
#[cfg_attr(target_os = "macos", path = "macos/window.rs")]
pub mod window;

#[cfg(target_os = "macos")]
pub fn error(text: &str) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSAlert;
    use objc2_foundation::NSString;
    if let Some(mtm) = MainThreadMarker::new() {
        let alert = NSAlert::new(mtm);
        alert.setMessageText(&NSString::from_str("iGo"));
        alert.setInformativeText(&NSString::from_str(text));
        alert.runModal();
    } else {
        eprintln!("{text}");
    }
}

#[cfg(windows)]
pub fn error(text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let reason: Vec<_> = text.encode_utf16().chain([0]).collect();
    // SAFETY: the dialog borrows two terminated UTF-16 strings for this synchronous call.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            reason.as_ptr(),
            windows_sys::w!("iGo"),
            MB_OK | MB_ICONERROR,
        );
    }
}
