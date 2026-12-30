//! Exercise the panel without opening a real browser or sharing a query.
use super::*;

pub(super) fn verify(ui: &App) {
    let option = |id: &str| ui.invoke_action("option".into(), id.into());
    let web = || assert!(ui.invoke_keyboard(Key::Return.into(), false, false, true, false));
    assert!(ui.get_collapsed());
    assert_eq!(ui.get_desired(), 60.);
    assert_eq!(ui.get_modes().row_count(), 5);
    press(ui, Key::Return);
    web();
    assert_eq!(ui.get_selected(), -1);
    assert!(platform::web::take_test_url().is_none());
    compose(ui, "茶&水", true);
    assert_eq!(ui.get_desired(), 426.);
    // 无应用命中时展示文件工具栏，但不切换用户选择的模式。
    assert_eq!(ui.get_mode(), "apps");
    assert!(ui.get_file_mode() && ui.get_web_visible());
    assert_eq!(ui.get_body_top(), 92.);
    click_at(ui, 613., 30.);
    assert_eq!(
        platform::web::take_test_url().as_deref(),
        Some("https://www.google.com/search?q=%E8%8C%B6%26%E6%B0%B4")
    );
    assert_eq!(ui.get_query(), "茶&水");
    web();
    assert_eq!(
        platform::web::take_test_url().as_deref(),
        Some("https://www.google.com/search?q=%E8%8C%B6%26%E6%B0%B4")
    );
    compose(ui, "zh", false);
    assert!(ui.get_composing());
    assert!(!ui.get_web_visible() && !ui.get_media_visible() && !ui.get_translate_visible());
    ui.invoke_command("web".into());
    assert!(platform::web::take_test_url().is_none());
    compose(ui, "中", true);
    assert!(ui.invoke_keyboard(Key::Return.into(), false, false, true, true));
    assert!(platform::web::take_test_url().is_none());
    press(ui, Key::F1);
    compose(ui, "设置", true);
    web();
    assert!(platform::web::take_test_url().is_none());
    press(ui, Key::Escape);
    ui.invoke_action("category".into(), "3".into());
    // The switch and the adjacent settings button must act independently.
    click_at(ui, 522., 167.);
    let file_enabled = || {
        ui.get_options()
            .iter()
            .find(|r| r.id == "page-files")
            .unwrap()
            .checked
    };
    assert!(!file_enabled() && ui.get_detail_title().is_empty());
    click_at(ui, 574., 167.);
    assert_eq!(ui.get_detail_title(), "文件搜索");
    ui.invoke_action("detail".into(), "files".into());
    press(ui, Key::Escape);
    assert!(!file_enabled());
    click_at(ui, 522., 167.);
    assert!(file_enabled());
    option("detail-files");
    assert!(
        ui.get_detail_rows()
            .iter()
            .any(|r| r.id == "files" && r.checked)
    );
    assert!(!ui.get_compact_files());
    let layout = || {
        ui.get_detail_rows()
            .iter()
            .find(|row| row.id == "file-rows")
            .unwrap()
            .value
    };
    assert_eq!(layout(), "双排");
    // Click the actual segments, including an already active one. The draft
    // is independent of the live list until the dialog is saved.
    click_at(ui, 431., 134.);
    assert_eq!(layout(), "单排");
    click_at(ui, 431., 134.);
    assert_eq!(layout(), "单排");
    click_at(ui, 507., 134.);
    assert_eq!(layout(), "双排");
    press(ui, Key::LeftArrow);
    assert_eq!(layout(), "单排");
    press(ui, Key::RightArrow);
    assert_eq!(layout(), "双排");
    press(ui, Key::LeftArrow);
    assert_eq!(layout(), "单排");
    assert!(!ui.get_compact_files());
    press(ui, Key::Escape);
    assert!(!ui.get_compact_files());
    verify_file_scope_draft(ui);
    option("detail-engine");
    press(ui, Key::DownArrow);
    assert_eq!(ui.get_engine(), "Google");
    press(ui, Key::Escape);
    assert!(ui.get_settings() && ui.get_detail_title().is_empty());
    option("detail-engine");
    assert_eq!(ui.get_detail_selected(), 0);
    press(ui, Key::DownArrow);
    ui.invoke_action("detail".into(), "save".into());
    assert_eq!(ui.get_engine(), "必应");
    option("page-note");
    press(ui, Key::Escape);
    assert_eq!(ui.get_modes().row_count(), 4);
    web();
    assert!(
        platform::web::take_test_url()
            .unwrap()
            .starts_with("https://www.bing.com/")
    );
    ui.invoke_command("chat".into());
    let query = ui.get_query();
    web();
    assert!(platform::web::take_test_url().is_some());
    assert!(ui.get_chatting());
    assert_eq!(ui.get_query(), query);
    assert_eq!(ui.global::<Chat>().get_messages().row_count(), 0);
    ui.invoke_command("apps".into());
    ui.invoke_command("clear".into());
    click_at(ui, 30., 30.);
    assert!(ui.get_collapsed());
    click_at(ui, 30., 30.);
    assert!(!ui.get_collapsed());
    assert_eq!(ui.get_body_top(), 92.);
    press(ui, Key::F1);
    ui.invoke_action("category".into(), "1".into());
    option("detail-layout");
    press(ui, Key::RightArrow);
    ui.invoke_action("detail".into(), "cancel".into());
    assert!(!ui.get_split() && !ui.get_bottom());
    edit_options(ui, "layout", &["layout-1"]);
    press(ui, Key::Escape);
    assert!(ui.get_bottom() && !ui.get_split());
    assert_eq!(ui.get_body_top(), 60.);
    assert_eq!(ui.get_reserved(), 92.);
    press(ui, Key::F1);
    edit_options(ui, "layout", &["layout-2"]);
    press(ui, Key::Escape);
    assert!(!ui.get_bottom() && ui.get_split());
    assert_eq!(ui.get_reserved(), 124.);
    press(ui, Key::F1);
    edit_options(ui, "layout", &["layout-0"]);
    press(ui, Key::Escape);
    ui.invoke_command("all".into());
    assert!(ui.get_app_grid());
    click_at(ui, 30., 30.);
    assert!(ui.get_collapsed());
}

fn verify_file_scope_draft(ui: &App) {
    let open = || ui.invoke_action("option".into(), "detail-files".into());
    let edit = |id: &str| ui.invoke_action("detail".into(), id.into());
    let row = |id: &str| ui.get_detail_rows().iter().find(|r| r.id == id);
    let height = ui.get_desired();
    open();
    assert!(!row("all-local").unwrap().checked);
    assert!(row("add-root").is_some());
    let custom_path = row("remove-0").unwrap().label;
    assert!(custom_path.ends_with("reports"));
    assert!(row("add-excluded").is_some());
    assert!(!row("root-1").unwrap().checked);
    edit("root-1");
    // Toggle in the draft only. Never run the test against real volumes.
    press(ui, Key::UpArrow);
    press(ui, Key::UpArrow);
    press(ui, Key::Return);
    assert!(row("all-local").unwrap().checked);
    assert!(
        !ui.get_detail_rows()
            .iter()
            .any(|r| r.id.starts_with("root-"))
    );
    assert!(row("add-root").is_none() && row("remove-0").is_none());
    assert!(!ui.get_detail_rows().iter().any(|r| r.label == custom_path));
    assert!(row("add-excluded").is_some());
    assert!(row("remove-excluded-0").unwrap().label.ends_with("ignored"));
    assert_eq!(ui.get_desired(), height);
    // Commands for rows that disappeared with the scope change are ignored.
    edit("remove-0");
    edit("remove-excluded-0");
    assert!(row("remove-excluded-0").is_none() && row("add-excluded").is_some());
    edit("all-local");
    assert!(row("root-1").unwrap().checked);
    assert_eq!(row("remove-0").unwrap().label, custom_path);
    assert!(row("add-root").is_some() && row("remove-excluded-0").is_none());
    assert_eq!(ui.get_desired(), height);
    edit("all-local");
    edit("cancel");
    open();
    assert!(!row("all-local").unwrap().checked);
    assert!(!row("root-1").unwrap().checked);
    assert!(row("remove-excluded-0").is_some() && row("remove-0").is_some());
    edit("remove-excluded-0");
    edit("save");
    open();
    assert!(row("remove-excluded-0").is_none() && row("remove-0").is_some());
    edit("cancel");
}
