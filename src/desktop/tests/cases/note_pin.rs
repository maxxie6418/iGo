//! Exercise the real header and editor with an isolated note document.
use super::*;

pub(super) fn verify(ui: &App, ctl: &presentation::Controller) {
    assert!(ui.get_home() && ui.get_collapsed());
    ui.invoke_command("note".into());
    platform::window::resize(ui, ui.get_desired(), true);
    assert!(ui.get_noting(), "{}", ui.get_mode());
    assert!(ui.get_note_error().is_empty(), "{}", ui.get_note_error());
    assert_eq!(ui.get_pinned_line(), -1);

    compose(ui, "普通便签", true);
    // The former append button must be editable space, even after typing.
    click_at(ui, 577., 30.);
    assert_eq!(ui.get_query(), "普通便签");
    assert_eq!(ui.get_note_count(), 0);
    press(ui, Key::Return);
    assert!(ui.get_blank() && !ui.get_note_pinned());
    assert_eq!(ui.get_note_count(), 4);

    compose(ui, "：明早开会", true);
    assert!(ui.get_note_pin_input());
    click_at(ui, 577., 30.);
    assert_eq!(ui.get_query(), "：明早开会");
    assert_eq!(ui.get_pinned_line(), -1);
    press(ui, Key::Return);
    assert!(ui.get_note_pinned() && !ui.get_note_pin_input());
    assert_eq!(ui.get_pinned_line(), 1);
    assert_eq!(ui.get_pin_label(), "明早开会");

    // The toolbar tracks the caret, while the line stays on the pinned paragraph.
    compose(ui, "带上资料", true);
    press(ui, Key::Return);
    assert!(!ui.get_note_pinned());
    assert_eq!(ui.get_pinned_line(), 1);
    click_at(ui, 28., 76.);
    assert_eq!(ui.get_pinned_line(), 2);
    assert_eq!(ui.get_pin_label(), "带上资料");
    click_at(ui, 28., 76.);
    assert_eq!(ui.get_pinned_line(), -1);
    assert!(ui.get_pin_label().is_empty());

    ui.invoke_command("apps".into());
    compose(ui, ":回家取件", true);
    assert!(ui.get_pin_writing());
    click_at(ui, 539., 30.);
    assert!(ui.get_pin_writing() && ui.get_pin_label().is_empty());
    press(ui, Key::Return);
    assert!(ui.get_home() && ui.get_pin_space() > 0.);
    assert_eq!(ui.get_pin_label(), "回家取件");
    compose(ui, "整理资料", true);
    let pin = |repeat| ui.invoke_keyboard(Key::UpArrow.into(), false, false, true, repeat);
    assert!(pin(true));
    assert_eq!(ui.get_pin_label(), "回家取件");
    assert!(pin(false));
    assert!(ui.get_home() && ui.get_query().is_empty());
    assert_eq!(ui.get_pin_label(), "整理资料");
    compose(ui, "发邮件", true);
    ui.invoke_command("quick-pin".into());
    assert_eq!(ui.get_pin_label(), "发邮件");
    // Short text leaves most of the strip blank. Every part outside
    // the pin button must open the same paragraph, including the padding.
    for (tab, x) in [(true, 51.), (false, 340.), (true, 38.), (false, 51.)] {
        ui.set_pin_tab(tab);
        platform::window::resize(ui, ui.get_desired(), true);
        click_at(ui, ui.get_pin_x() + x, 17.);
        assert!(ui.get_noting() && ui.get_note_pinned(), "tab={tab}, x={x}");
        assert_eq!(ui.get_pinned_line(), 5);
        assert_eq!(ui.get_pin_label(), "发邮件");
        ui.invoke_command("apps".into());
    }
    ui.invoke_command("note".into());
    let lines = ctl.note_lines();
    for (line, value) in lines[3..5].iter().zip(["回家取件", "整理资料"]) {
        assert!(line.ends_with(value));
        assert_eq!(
            platform::note_common::Marker::parse(line),
            platform::note_common::Marker::Task(false)
        );
    }
    ui.invoke_command("apps".into());
    compose(ui, "取快递", true);
    ui.invoke_command("quick-timer".into());
    ctl.fixture_timer(ui, "dismiss");
    assert_eq!(ui.get_query(), "取快递");
    ui.invoke_command("quick-timer".into());
    ctl.fixture_timer(ui, "5");
    assert_eq!(ui.get_reminder_excerpt(), "取快递");
    assert!(ui.get_query().is_empty() && !ui.get_reminder_countdown().is_empty());
    assert_eq!(ui.get_pin_label(), "发邮件");
    ui.invoke_command("note".into());
    let before = ctl.note_lines();
    assert_eq!(before.len(), 7);
    assert_eq!(before[5], "发邮件");
    ui.invoke_command("apps".into());
    platform::window::resize(ui, ui.get_desired(), true);
    click_at(ui, ui.get_pin_x() + 21., 17.);
    assert!(ui.get_home() && ui.get_pin_label().is_empty());
    assert_eq!(ui.get_pinned_line(), -1);
    assert_eq!(ui.get_pin_space(), 0.);
    ui.invoke_command("note".into());
    assert_eq!(ctl.note_lines(), before);
    assert_eq!(ui.get_reminder_excerpt(), "取快递");
    ui.invoke_command("apps".into());
    if !ui.get_collapsed() {
        ui.invoke_command("browse".into());
    }
}
