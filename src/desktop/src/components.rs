slint::slint! {
    #[edition = "1.19"]
    import { ReminderSheet } from "../ui/reminder.slint";
    import { App, Entry, OptionRow, MenuItem } from "../ui/window.slint";
    import { DeskWindow } from "../ui/desk.slint";
    import { Preview } from "../ui/preview.slint";
    import { Palette, Metrics } from "../ui/shared.slint";
    import { MediaInfo } from "../ui/media.slint";
    import { Translation, TrRow } from "../ui/translation.slint";
    import { Chat } from "../ui/chat.slint";
    export { ReminderSheet, DeskWindow, App, Preview, Entry, OptionRow, MenuItem, Palette, Metrics, MediaInfo, Translation, TrRow, Chat }
}

pub fn window() -> Result<App, String> {
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("skia-software".into())
        .select()
        .map_err(|e| format!("无法创建软件渲染器 {e}"))?;
    App::new().map_err(|e| format!("无法创建窗口 {e}"))
}
