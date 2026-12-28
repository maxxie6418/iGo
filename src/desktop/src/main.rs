#![windows_subsystem = "windows"]

mod components;
mod files;
mod platform;
mod presentation;
mod storage;

use components::*;

fn main() {
    if let Err(message) = run() {
        platform::error(&message);
    }
}

fn run() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        use objc2_foundation::{NSDictionary, NSNumber, NSString, NSUserDefaults};
        // The launcher restores its own state. Never replay stale AppKit windows.
        let defaults = NSDictionary::<NSString, objc2::runtime::AnyObject>::from_slices(
            &[&*NSString::from_str("ApplePersistenceIgnoreState")],
            &[&*NSNumber::new_bool(true)],
        );
        // SAFETY: NSString keys and NSNumber values are property list types.
        unsafe { NSUserDefaults::standardUserDefaults().registerDefaults(&defaults) };
    }
    let login = std::env::args_os().skip(1).eq(["--login"]);
    // Initialize the UI backend's process DPI policy before creating any HWND.
    let app = components::window()?;
    // Keep the pre-rename instance ID so two versions cannot write one profile.
    let Some(endpoint) = platform::window::Endpoint::launch("iSpace-rewrite", login)? else {
        return Ok(());
    };
    let store = storage::Store::local()?;
    let (prefs, warning) = store.load()?;
    let resident = platform::window::Resident::start(&app, &prefs.shortcut, endpoint)?;
    let controller = presentation::install(&app, store, prefs, warning, resident);
    if login {
        controller.start_hidden(&app)?;
    } else {
        controller.open(&app)?;
    }
    #[cfg(target_os = "macos")]
    platform::window::run_until_quit(move || controller.shutdown())
        .map_err(|e| format!("窗口循环出错 {e}"))?;
    #[cfg(windows)]
    slint::run_event_loop_until_quit().map_err(|e| format!("窗口循环出错 {e}"))?;
    #[cfg(windows)]
    controller.shutdown();
    Ok(())
}
