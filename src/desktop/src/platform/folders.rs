//! Explicit bookmarks do not become search roots or start any watchers.
use super::files;
use crate::App;
use slint::{
    ComponentHandle,
    winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent},
};
use std::path::Path;

const UNAVAILABLE: &str = "文件夹暂不可用，可右键重新选择";
pub fn open(path: &Path, locate: bool) -> Result<(), String> {
    let real = files::normalize(path).map_err(|_| UNAVAILABLE)?;
    if real != path {
        return Err(UNAVAILABLE.into());
    }
    let roots = [real.parent().ok_or(UNAVAILABLE)?.to_owned()];
    let (_, identity) = files::Checks::new(&roots)
        .resolve(&real, true)
        .ok_or(UNAVAILABLE)?;
    files::open_checked(&roots, &real, true, locate, identity).map_err(|_| UNAVAILABLE.into())
}
pub fn install(ui: &App) {
    let weak = ui.as_weak();
    // Slint supports one event filter per window. Keep the drop handler active.
    #[cfg(windows)]
    let icons = super::window::WindowIcons::default();
    ui.window().on_winit_window_event(move |_window, event| {
        #[cfg(windows)]
        icons.sync(_window, event);
        // The native regression harness dispatches synthetic Slint events.
        // Physical input (including IME commits) must not alter its fixture.
        #[cfg(all(test, target_os = "macos"))]
        if matches!(
            event,
            WindowEvent::KeyboardInput { .. }
                | WindowEvent::Ime(_)
                | WindowEvent::ModifiersChanged(_)
                | WindowEvent::MouseInput { .. }
                | WindowEvent::MouseWheel { .. }
                | WindowEvent::DroppedFile(_)
        ) {
            return EventResult::PreventDefault;
        }
        if let WindowEvent::DroppedFile(path) = event
            && let Some(ui) = weak.upgrade()
            && (ui.get_home() || ui.get_adding() || ui.get_managing())
            && !ui.get_collapsed()
        {
            ui.invoke_action(
                "folder-drop".into(),
                path.to_str().unwrap_or_default().into(),
            );
        }
        EventResult::Propagate
    });
}
