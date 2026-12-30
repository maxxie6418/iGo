//! Exercise both Shell completion paths without invoking a real application.
use super::*;

pub(super) fn verify(ui: &App, ctl: &presentation::Controller) {
    let begin = |external| {
        ctl.start_fixture_action();
        ui.invoke_command("deactivate".into());
        ctl.fixture_check_blur(ui, external);
        assert!(ui.window().is_visible() && !ctl.fixture_blur_scheduled());
    };
    assert!(ui.get_home() && ui.get_query().is_empty());
    ui.invoke_command("search-more".into());
    let hold = ui
        .get_actions()
        .iter()
        .position(|a| a.id == "toolbar-hold-window")
        .unwrap();
    ui.invoke_action("choose".into(), hold.to_string().into());
    ui.invoke_command("deactivate".into());
    assert!(ui.get_held() && ui.window().is_visible() && !ctl.fixture_blur_scheduled());
    ctl.dismiss_fixture(ui, Duration::from_secs(1));
    ui.invoke_command("show".into());
    assert!(!ui.get_held());
    compose(ui, "设计工具", true);
    ui.invoke_select_text(12, 6);

    // An owned picker never arms a deferred blur. Returning to the launcher
    // before the second check also leaves an unsuccessful search visible.
    begin(false);
    ctl.finish_fixture_action(ui, "sample-5", false, false);
    assert!(ui.window().is_visible() && !ctl.fixture_blur_scheduled());
    begin(true);
    ctl.finish_fixture_file(ui, Err("测试失败".into()));
    ctl.fixture_check_blur(ui, false);
    assert!(ui.window().is_visible() && !ctl.fixture_blur_scheduled());

    // A user-initiated refocus or dismissal retires the old foreground event.
    begin(true);
    ui.invoke_command("show".into());
    ctl.finish_fixture_file(ui, Err("测试失败".into()));
    assert!(ui.window().is_visible() && !ctl.fixture_blur_scheduled());
    begin(true);
    ctl.dismiss_fixture(ui, Duration::from_secs(1));
    ui.invoke_command("show".into());
    ctl.finish_fixture_file(ui, Err("测试失败".into()));
    assert!(ui.window().is_visible() && !ctl.fixture_blur_scheduled());

    // Still outside after failure: ordinary 30-second recovery, including
    // selection direction. A successful open instead discards the search.
    begin(true);
    ctl.finish_fixture_action(ui, "sample-5", false, false);
    ctl.fixture_check_blur(ui, true);
    assert!(!ui.window().is_visible());
    ui.invoke_command("show".into());
    assert_eq!(ui.get_query(), "设计工具");
    assert_eq!((ui.get_anchor(), ui.get_cursor()), (12, 6));
    begin(true);
    ctl.finish_fixture_file(ui, Ok(()));
    assert!(!ui.window().is_visible() && !ctl.fixture_blur_scheduled());
    ui.invoke_command("show".into());
    assert!(ui.get_home() && ui.get_query().is_empty());
}
