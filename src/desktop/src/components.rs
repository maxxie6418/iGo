slint::slint! {
    #[edition = "1.19"]
    import { PreferencesWindow, PreferenceGroup, Volume } from "../ui/workspace.slint";
    import { ReminderSheet } from "../ui/reminder.slint";
    import { App, Entry, OptionRow } from "../ui/window.slint";
    import { MenuItem } from "../ui/v2.slint";
    import { DeskWindow } from "../ui/desk.slint";
    import { Preview } from "../ui/preview.slint";
    import { Palette, Metrics } from "../ui/shared.slint";
    import { MediaInfo } from "../ui/media.slint";
    import { Translation, TrRow } from "../ui/translation.slint";
    import { Chat } from "../ui/chat.slint";
    export { PreferencesWindow, PreferenceGroup, Volume, ReminderSheet, DeskWindow, App, Preview, Entry, OptionRow, MenuItem, Palette, Metrics, MediaInfo, Translation, TrRow, Chat }
}

// Slint invokes the attributes hook in new(), before it sets the window title.
// Scope the initial taskbar policy to the paper, never the launcher or reminders.
#[cfg(windows)]
thread_local! {
    static CREATING_DESK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn desk_window() -> Result<DeskWindow, slint::PlatformError> {
    #[cfg(windows)]
    CREATING_DESK.set(true);
    let desk = DeskWindow::new();
    #[cfg(windows)]
    CREATING_DESK.set(false);
    desk
}

pub fn window() -> Result<App, String> {
    let backend = slint::BackendSelector::new()
        .backend_name("winit".into())
        // Softbuffer presents an opaque CGImage on macOS. Metal preserves
        // the alpha channel needed by the native window blur.
        .renderer_name(
            if cfg!(target_os = "macos") {
                "skia"
            } else {
                "skia-software"
            }
            .into(),
        );
    #[cfg(windows)]
    let backend = backend.with_winit_window_attributes_hook(|attrs| {
        use slint::winit_030::winit::platform::windows::WindowAttributesExtWindows;
        attrs.with_skip_taskbar(CREATING_DESK.get())
    });
    #[cfg(target_os = "macos")]
    let backend = {
        use slint::winit_030::{
            SlintEvent,
            winit::{
                event_loop::EventLoop,
                platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS},
            },
        };
        #[cfg(test)]
        let secondary = crate::platform::window::secondary_test();
        #[cfg(not(test))]
        let secondary = false;
        // Winit activates NSApp during startup even if the initial window
        // is invisible. Defer our normal activation policy until after launch.
        if secondary || std::env::args_os().skip(1).eq(["--login"]) {
            let mut builder = EventLoop::<SlintEvent>::with_user_event();
            builder
                .with_activation_policy(ActivationPolicy::Prohibited)
                .with_activate_ignoring_other_apps(false)
                .with_default_menu(false);
            backend.with_winit_event_loop_builder(builder)
        } else {
            backend
        }
    };
    #[cfg(all(test, target_os = "macos"))]
    let backend = if crate::platform::window::secondary_test() {
        let area = crate::platform::window::test_screen().ok_or("未连接副屏，已取消测试")?;
        let screens = objc2_app_kit::NSScreen::screens(objc2::MainThreadMarker::new().unwrap());
        let top = screens.objectAtIndex(0).frame().size.height - area.origin.y - area.size.height;
        let position =
            slint::winit_030::winit::dpi::LogicalPosition::new(area.origin.x + 40., top + 40.);
        backend.with_winit_window_attributes_hook(move |attrs| {
            attrs.with_active(false).with_position(position)
        })
    } else {
        backend
    };
    backend
        .select()
        .map_err(|e| format!("无法创建渲染器 {e}"))?;
    App::new().map_err(|e| format!("无法创建窗口 {e}"))
}
