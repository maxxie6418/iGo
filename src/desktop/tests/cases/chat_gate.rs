//! Test the released mode list before opting into the separate conversation fixtures.
use super::*;

pub(super) fn verify(ui: &App) {
    let option = |id: &str| ui.invoke_action("option".into(), id.into());
    let category = |id: &str| ui.invoke_action("category".into(), id.into());
    assert!(ui.get_has_apps() && ui.get_collapsed());
    assert_eq!(ui.get_modes().row_count(), 1);
    assert_eq!(ui.get_mode(), "apps");
    for query in ["@text", "!text", "！text"] {
        compose(ui, query, true);
        ui.invoke_command("chat".into());
        ui.global::<Chat>().invoke_request("send".into());
        assert!(!ui.get_chatting() && ui.get_mode() == "apps");
        assert_eq!(ui.get_query(), query);
        assert_eq!(ui.global::<Chat>().get_messages().row_count(), 0);
        ui.invoke_command("clear".into());
    }
    press(ui, Key::F1);
    category("2");
    assert!(ui.get_options().iter().all(|r| r.id != "key-11"));
    assert!(ui.get_options().iter().any(|r| r.id == "key-12"));
    assert!(
        ui.get_options()
            .iter()
            .any(|r| r.id == "key-13" && r.value == "@")
    );
    option("key-11");
    assert!(ui.get_binding_title().is_empty());
    category("3");
    assert!(ui.get_options().iter().all(|r| r.id != "page-chat"));
    option("page-chat");
    option("detail-page-chat");
    assert!(ui.get_detail_title().is_empty());
    option("page-apps");
    assert!(ui.get_notice().contains("至少保留"));
    for id in ["page-files", "page-translation", "page-note"] {
        option(id);
    }
    category("4");
    let rows = ui.get_options();
    assert!(rows.iter().all(|r| r.id != "chat-prompt"));
    assert!(rows.iter().any(|r| r.id == "model-config"));
    assert!(rows.iter().any(|r| r.id == "translation-prompt"));
    option("chat-prompt");
    assert!(ui.get_connection().is_empty());
    option("translation-prompt");
    assert_eq!(ui.get_connection(), "translation-prompt");
    press(ui, Key::Escape);
    press(ui, Key::Escape);
    assert_eq!(
        ui.get_modes()
            .iter()
            .map(|m| m.to_string())
            .collect::<Vec<_>>(),
        ["apps", "files", "translation", "note"]
    );
    let space = || ui.invoke_keyboard(" ".into(), false, false, false, false);
    compose(ui, "@路牌", true);
    assert!(ui.get_noting() && ui.get_query() == "路牌");
    press(ui, Key::Escape);
    assert_eq!(ui.get_query(), "路牌");
    compose(ui, " /", true);
    assert!(space() && ui.get_mode() == "files" && ui.get_query() == "路牌");
    compose(ui, "／／", true);
    assert!(space() && ui.get_folders() && ui.get_query() == "路牌");
    compose(ui, "@", true);
    assert!(space() && ui.get_noting() && ui.get_query() == "路牌");
    compose(ui, "#", true);
    assert!(space() && ui.get_translating() && ui.get_query() == "路牌");
    press(ui, Key::Backspace);
    assert!(ui.get_translating() && ui.get_query() == "路");
    ui.invoke_command("apps".into());
    ui.invoke_command("clear".into());
    compose(ui, "C#", true);
    assert!(!space());
    ui.invoke_command("clear".into());
    compose(ui, "路牌# ", true);
    assert_eq!(ui.get_query(), "路牌# ");
    ui.invoke_command("clear".into());
    ui.invoke_command("translation".into());
    press(ui, Key::F6);
    press(ui, Key::RightArrow);
    assert_eq!(ui.get_tool_focus(), 3);
    press(ui, Key::F6);
    press(ui, Key::Tab);
    assert!(ui.get_noting() && !ui.get_chatting());
    ui.invoke_command("note-next".into());
    assert!(ui.get_home());
    if !ui.get_collapsed() {
        ui.invoke_command("browse".into());
    }
}
