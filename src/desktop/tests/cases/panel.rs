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
    assert_eq!(ui.get_body_top(), 60.);
    web();
    assert_eq!(
        platform::web::take_test_url().as_deref(),
        Some("https://www.google.com/search?q=%E8%8C%B6%26%E6%B0%B4")
    );
    compose(ui, "zh", false);
    assert!(ui.get_composing());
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
    assert!(ui.get_detail_rows().row_data(0).unwrap().checked);
    press(ui, Key::Escape);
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
