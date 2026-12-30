use super::*;

pub(super) fn verify_prompts(ui: &App) {
    let option = |id: &str| ui.invoke_action("option".into(), id.into());
    let save = || ui.invoke_action("save-prompt".into(), "".into());
    let value = |id: &str| {
        ui.get_options()
            .iter()
            .find(|row| row.id == id)
            .unwrap()
            .value
    };
    let history = ui.global::<Chat>().get_messages();
    assert_eq!(ui.get_category(), 4);
    assert_eq!(value("translation-prompt"), "默认");
    assert_eq!(value("chat-prompt"), "默认");
    option("translation-prompt");
    assert_eq!(ui.get_prompt_text(), storage::Tools::default_prompt(false));
    ui.set_prompt_text("".into());
    compose(ui, "不要保存这一行", true);
    assert_eq!(ui.get_prompt_text(), "不要保存这一行");
    assert!(ui.get_query().is_empty());
    press(ui, Key::Escape);
    assert!(ui.get_connection().is_empty());
    option("translation-prompt");
    assert_eq!(ui.get_prompt_text(), storage::Tools::default_prompt(false));
    ui.set_prompt_text("翻".repeat(2001).into());
    save();
    assert!(!ui.get_config_error().is_empty());
    assert_eq!(ui.get_connection(), "translation-prompt");
    ui.set_prompt_text("".into());
    compose(ui, "保留术语", true);
    assert!(ui.get_config_error().is_empty());
    press(ui, Key::Return);
    compose(ui, "按原文分段", true);
    assert_eq!(ui.get_prompt_text(), "保留术语\n按原文分段");
    for _ in 0..3 {
        press(ui, Key::Tab);
    }
    press(ui, Key::Return);
    assert!(ui.get_connection().is_empty());
    assert_eq!(value("translation-prompt"), "自定义");
    assert_eq!(value("chat-prompt"), "默认");
    option("chat-prompt");
    assert_eq!(ui.get_prompt_text(), storage::Tools::default_prompt(true));
    ui.set_prompt_text("先给结论".into());
    save();
    option("translation-prompt");
    assert_eq!(ui.get_prompt_text(), "保留术语\n按原文分段");
    press(ui, Key::Tab);
    press(ui, Key::Return);
    assert_eq!(ui.get_prompt_text(), storage::Tools::default_prompt(false));
    save();
    assert_eq!(value("translation-prompt"), "默认");
    assert_eq!(value("chat-prompt"), "自定义");
    assert_eq!(ui.global::<Chat>().get_messages(), history);
}

pub(super) fn verify(ui: &App, ctl: &presentation::Controller) {
    let t = ui.global::<Translation>();
    let chat = ui.global::<Chat>();
    let reopen = |seconds| {
        ctl.dismiss_fixture(ui, Duration::from_secs(seconds));
        // A click queued just before focus moved must not mutate the hidden
        // form, clear the retained conversation or write to the clipboard.
        let query = ui.get_query();
        if ui.get_translating() {
            t.invoke_request("primary".into(), "".into());
            t.invoke_request("reverse".into(), "".into());
        } else {
            let messages = chat.get_messages();
            chat.invoke_action("copy".into(), "迟到的复制".into());
            chat.invoke_request("send".into());
            chat.invoke_request("new".into());
            assert_eq!(chat.get_messages(), messages);
            assert!(ui.get_connection().is_empty());
        }
        assert_eq!(ui.get_query(), query);
        assert!(ctl.take_copies().is_empty());
        ui.invoke_command("show".into());
    };
    ui.invoke_command("translation".into());
    assert_eq!(
        ui.get_desired(),
        426.,
        "empty translation keeps the shared panel height"
    );
    compose(ui, "ABC 中文", true);
    assert!(t.get_undetermined() && !t.get_manual());
    t.invoke_request("source".into(), "zh".into());
    assert_eq!(ui.get_query(), "ABC 中文");
    assert!(t.get_manual() && t.get_chinese() && !t.get_undetermined());
    ui.invoke_command("clear".into());
    compose(ui, "Light", true);
    t.invoke_request("source".into(), "zh".into());
    assert!(t.get_manual() && t.get_chinese());
    compose(ui, "s", true);
    assert!(!t.get_manual() && !t.get_chinese() && !t.get_undetermined());
    ui.invoke_command("clear".into());
    compose(ui, "Hello!\nHow are you?", true);
    let stale = ctl.fixture_stream_start(ui);
    ctl.fixture_stream_update(ui, stale, Some("未完成"));
    reopen(1);
    assert!(t.get_result().is_empty() && t.get_detail().is_empty());
    assert_eq!(ui.get_query(), "Hello!\nHow are you?");
    let active = ctl.fixture_stream_start(ui);
    ctl.fixture_stream_update(ui, stale, Some("不应出现"));
    ctl.fixture_stream_update(ui, stale, None);
    assert_eq!(t.get_status(), "running");
    ctl.fixture_stream_update(ui, active, Some("你好！\n你好吗？\n【译"));
    assert_eq!(t.get_result(), "你好！\n你好吗？");
    assert!(t.get_detail().is_empty());
    t.invoke_request("reverse".into(), "".into());
    assert_eq!(ui.get_query(), "Hello!\nHow are you?");
    ctl.fixture_stream_update(ui, active, Some("文说明】\n日常问候。"));
    assert_eq!(t.get_detail(), "日常问候。");
    assert_eq!(t.get_status(), "running");
    ctl.fixture_stream_update(ui, active, None);
    reopen(1);
    assert_eq!(t.get_status(), "ready");
    assert_eq!(t.get_result(), "你好！\n你好吗？");
    assert_eq!(t.get_detail(), "日常问候。");
    assert!(ctl.take_copies().is_empty());
    press(ui, Key::Return);
    assert_eq!(ctl.take_copies(), ["你好！\n你好吗？"]);
    t.invoke_request("reverse".into(), "".into());
    assert_eq!(ui.get_query(), "你好！\n你好吗？");
    assert!(t.get_chinese() && t.get_manual());
    ui.invoke_command("clear".into());
    assert!(!t.get_manual() && t.get_status() == "empty");
    // The previous fixture left the AI method active. Unclear input cannot
    // be submitted by a stale click or a shortcut before a language is chosen.
    compose(ui, "2026", true);
    assert_eq!(t.get_status(), "choose-source");
    t.invoke_request("run".into(), "".into());
    assert_eq!(t.get_status(), "choose-source");
    t.invoke_request("source".into(), "en".into());
    assert!(t.get_manual() && !t.get_chinese());
    assert_eq!(t.get_status(), "setup");
    ui.invoke_command("clear".into());
    assert_eq!(
        ui.get_desired(),
        426.,
        "clearing a result keeps the shared panel height"
    );

    ui.invoke_command("chat".into());
    for (i, reply) in ["", "部分结果", "完整回答"].into_iter().enumerate() {
        ui.invoke_command("clear".into());
        compose(ui, "问题", true);
        let id = ctl.fixture_stream_start(ui);
        let messages = chat.get_messages();
        if !reply.is_empty() {
            ctl.fixture_stream_update(ui, id, Some(reply));
        }
        if i == 2 {
            ctl.fixture_stream_update(ui, id, None);
        }
        compose(ui, "next draft", true);
        ui.invoke_select_text(5, 2);
        reopen(1);
        ctl.fixture_stream_update(ui, id, Some("迟到的结果"));
        ctl.fixture_stream_update(ui, id, None);
        assert!(ui.get_chatting() && !chat.get_streaming());
        assert_eq!(chat.get_stopped(), i < 2);
        assert_eq!(ui.get_query(), "next draft");
        assert_eq!((ui.get_anchor(), ui.get_cursor()), (5, 2));
        assert_eq!(chat.get_messages(), messages);
        assert_eq!(messages.row_data(i * 2 + 1).unwrap(), reply);
    }
    reopen(30);
    assert!(ui.get_home() && ui.get_query().is_empty());
    ui.invoke_command("chat".into());
    assert!(ui.get_query().is_empty() && chat.get_messages().row_count() == 6);
    compose(ui, "保留草稿", true);
    press(ui, Key::F1);
    edit_options(ui, "chat", &["chat"]);
    press(ui, Key::Escape);
    reopen(31);
    press(ui, Key::F1);
    edit_options(ui, "chat", &["chat"]);
    press(ui, Key::Escape);
    ui.invoke_command("chat".into());
    assert_eq!(ui.get_query(), "保留草稿");
    assert_eq!(chat.get_messages().row_count(), 6);
    chat.invoke_request("new".into());
    // Example buttons only fill the draft and never send without confirmation.
    chat.invoke_request("report".into());
    assert_eq!(ui.get_query(), "怎么快速找到最近的报告？");
    chat.invoke_request("meeting".into());
    assert_eq!(ui.get_query(), "怎么快速找到最近的报告？");
    ui.invoke_command("clear".into());
    chat.invoke_request("meeting".into());
    assert!(ui.get_query().contains("评审会"));
    assert_eq!(chat.get_messages().row_count(), 0);
    let id = ctl.fixture_stream_start(ui);
    ctl.fixture_stream_update(ui, id, Some("会议通知"));
    assert!(!chat.get_suggest_shorter());
    ctl.fixture_stream_update(ui, id, None);
    assert!(chat.get_suggest_shorter());
    chat.invoke_request("shorter".into());
    assert_eq!(ui.get_query(), "再简短一些");
    assert_eq!(chat.get_messages().row_count(), 2);
    chat.invoke_request("new".into());
    assert!(!chat.get_suggest_shorter());
    ui.invoke_command("apps".into());
    assert!(ui.get_home() && chat.get_messages().row_count() == 0);
}
