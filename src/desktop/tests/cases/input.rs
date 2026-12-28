//! Run in the same Slint event loop as the launcher, without global keystrokes.
use super::*;

pub(super) fn verify_restore_switch(ui: &App, ctl: &presentation::Controller) {
    let hide = || ctl.dismiss_fixture(ui, Duration::from_secs(1));
    let show = || ui.invoke_command("show".into());
    let toggle = || ui.invoke_action("option".into(), "quick-restore".into());
    let enabled = || {
        ui.get_options()
            .iter()
            .find(|r| r.id == "quick-restore")
            .unwrap()
            .checked
    };
    let origin = ui.window().position();
    press(ui, Key::F1);
    assert!(!enabled());
    press(ui, Key::Escape);
    ui.invoke_command("chat".into());
    compose(ui, "temporary question", true);
    let stream = ctl.fixture_stream_start(ui);
    ctl.fixture_stream_update(ui, stream, Some("temporary reply"));
    compose(ui, "draft", true);
    let chat = ui.global::<Chat>();
    assert!(chat.get_messages().row_count() > 0);
    hide();
    assert!(ui.get_query().is_empty() && ui.get_rows().row_count() == 0);
    assert_eq!(chat.get_messages().row_count(), 0);
    ctl.fixture_stream_update(ui, stream, Some("late reply"));
    show();
    assert!(ui.get_home() && ui.get_query().is_empty());
    assert_eq!(ui.window().position(), origin);
    ui.invoke_command("chat".into());
    assert!(ui.get_query().is_empty() && chat.get_messages().row_count() == 0);
    ui.invoke_command("apps".into());
    compose(ui, "View", true);
    press(ui, Key::F1);
    compose(ui, "快速恢复", true);
    assert_eq!(ui.get_options().row_count(), 1);
    toggle();
    assert!(enabled());
    toggle();
    assert!(!enabled());
    hide();
    show();
    assert!(ui.get_home() && !ui.get_settings() && ui.get_query().is_empty());
    press(ui, Key::F1);
    toggle();
    assert!(enabled());
    press(ui, Key::Escape);
}

pub(super) fn verify(ui: &App, ctl: &presentation::Controller) {
    verify_pressed_choice();
    let restore = |seconds| {
        ctl.dismiss_fixture(ui, Duration::from_secs(seconds));
        ui.invoke_command("show".into());
    };
    let favorite = || assert!(ui.invoke_keyboard("d".into(), true, false, false, false));

    if ui.get_collapsed() {
        press(ui, Key::DownArrow);
    }
    assert!(ui.get_starter() && ui.get_home());
    favorite();
    assert!(ui.get_adding() && !ui.get_home());
    press(ui, Key::Escape);
    assert!(ui.get_starter() && ui.get_home());
    // The synchronous test can still have the 60px viewport after expansion.
    // Deliver the pending resize before hit-testing the favorite button.
    assert!(!ui.get_collapsed());
    if ui.get_body_height() == 0. {
        ui.window().dispatch_event(WindowEvent::Resized {
            size: slint::LogicalSize::new(640., ui.get_desired()),
        });
    }
    click_at(ui, 546., 126.);
    assert!(ui.get_adding());
    let first = ui.get_rows().row_data(0).unwrap().id;
    press(ui, Key::Return);
    assert!(ui.get_home() && !ui.get_starter());
    assert_eq!(ui.get_first_count(), 0, "adding must not launch");
    assert_eq!(ui.get_rows().row_data(0).unwrap().id, first);
    press(ui, Key::RightArrow);
    assert_eq!(ui.get_selected(), 1);
    favorite();
    assert!(ui.get_adding());
    assert!(ui.get_rows().iter().all(|r| r.id != first));
    press(ui, Key::Escape);
    favorite();
    assert!(ui.get_home() && ui.get_starter());

    // A pending F6 selection isn't a confirmed mode change.
    press(ui, Key::F6);
    press(ui, Key::RightArrow);
    assert_eq!(ui.get_tool_focus(), 1);
    restore(1);
    assert_eq!(ui.get_tool_focus(), -1);
    press(ui, Key::Return);
    assert!(ui.get_home());

    compose(ui, "设计", true);
    ui.invoke_select_text(6, 3);
    restore(29);
    assert_eq!((ui.get_anchor(), ui.get_cursor()), (6, 3));
    compose(ui, "计", true);
    compose(ui, "gong", false);
    assert!(ui.get_composing());
    restore(1);
    assert!(!ui.get_composing());
    assert_eq!(ui.get_query(), "设计");
    compose(ui, "工具", true);
    assert_eq!(ui.get_query(), "设计工具");
    compose(ui, "x", false);
    restore(30);
    assert!(!ui.get_composing());
    assert!(ui.get_home() && ui.get_query().is_empty());
    assert_eq!((ui.get_anchor(), ui.get_cursor()), (0, 0));

    // New dismissal restarts the timer. An old callback cannot clear the new query.
    compose(ui, "设计", true);
    restore(29);
    compose(ui, "工具", true);
    ctl.dismiss_fixture(ui, Duration::from_secs(2));
    // Late UI actions cannot edit a hidden panel or alter stored favorites.
    ui.invoke_command("clear".into());
    ui.invoke_command("files".into());
    ui.invoke_action("star".into(), "sample-4".into());
    assert!(ui.invoke_keyboard(Key::Return.into(), false, false, false, false));
    assert!(!ui.window().is_visible() && !ui.get_file_mode());
    assert_eq!(ui.get_query(), "设计工具");
    ui.invoke_command("expire-hidden".into());
    ui.invoke_command("show".into());
    assert_eq!(ui.get_query(), "设计工具");
    ui.invoke_command("clear".into());

    assert!(ui.get_starter());
    if ui.get_collapsed() {
        press(ui, Key::DownArrow);
    }
    verify_app_grid(ui, ctl);

    // A normal search still pages by list rows, including after manual scrolling.
    compose(ui, "View", true);
    assert!(!ui.get_app_grid());
    assert_eq!(ui.get_rows().row_count(), 21);
    let target = ui.get_rows().row_data(4).unwrap().id;
    press(ui, Key::F6);
    press(ui, Key::RightArrow);
    assert_eq!(ui.get_tool_focus(), 1);
    ui.invoke_action("menu".into(), target);
    assert!(!ui.get_menu().is_empty());
    assert_eq!(ui.get_tool_focus(), -1);
    assert_eq!(ui.get_selected(), 4);
    press(ui, Key::Escape);
    assert!(ui.get_menu().is_empty());
    press(ui, Key::PageDown);
    let paged = ui.get_selected();
    assert!(paged > 4 && ui.get_scroll() < 0.);
    press(ui, Key::PageUp);
    assert_eq!(ui.get_selected(), 4);
    for _ in 0..6 {
        press(ui, Key::PageDown);
    }
    assert_eq!(ui.get_selected(), 20);
    for _ in 0..6 {
        press(ui, Key::PageUp);
    }
    assert_eq!((ui.get_selected(), ui.get_scroll()), (0, 0.));
    ui.set_scroll(-490.);
    press(ui, Key::PageDown);
    assert!(ui.get_selected() > 10 && ui.get_scroll() < -490.);
    press(ui, Key::Escape);
    ui.invoke_action("star".into(), "sample-5".into());
    ui.invoke_command("favorites".into());
    compose(ui, "View", true);
    ui.invoke_select_text(4, 1);
    ui.invoke_command("add-favorite".into());
    press(ui, Key::F1);
    restore(1);
    press(ui, Key::Escape);
    assert!(ui.get_adding());
    press(ui, Key::Escape);
    assert!(ui.get_managing());
    assert_eq!(ui.get_query(), "View");
    assert_eq!((ui.get_anchor(), ui.get_cursor()), (4, 1));
    ui.invoke_command("add-favorite".into());
    let second = ui.get_rows().row_data(0).unwrap().id;
    press(ui, Key::Return);
    assert!(ui.get_managing());
    assert_eq!(ui.get_query(), "View");
    assert_eq!((ui.get_anchor(), ui.get_cursor()), (4, 1));
    assert_eq!(
        ui.get_rows()
            .row_data(ui.get_selected() as usize)
            .unwrap()
            .id,
        "sample-5"
    );
    ui.invoke_action("star".into(), second);
    ui.invoke_action("star".into(), "sample-5".into());
    ui.invoke_command("apps".into());
    ui.invoke_command("clear".into());
}

fn verify_app_grid(ui: &App, ctl: &presentation::Controller) {
    // Twenty-four full rows and a final pair. The catalog exceeds both the
    // window and the virtual grid, even at the maximum four visible rows.
    let apps = (0..146)
        .map(|i| AppEntry {
            id: format!("grid-{i}"),
            name: format!("Grid {i:03}"),
            kind: AppKind::Shortcut,
            source: format!(r"C:\sample\grid-{i}.lnk"),
        })
        .collect();
    ctl.fixture(ui, apps);
    click_at(ui, 47., 76.);
    assert!(ui.get_app_grid() && !ui.get_home());
    assert_eq!(ui.get_rows().row_count(), 146);
    assert_eq!(ui.get_result_top(), 3.);
    assert_eq!(ui.get_result_height(), 76.);
    assert_eq!(ui.get_result_stride(), 84.);
    assert_eq!(ui.get_total(), 6. + 76. * 25. + 8. * 24.);
    assert_eq!(ui.get_desired(), 426.);
    assert_eq!((ui.get_result_first(), ui.get_result_count()), (0, 42));
    platform::window::resize(ui, ui.get_desired(), true);
    let height = platform::window::target_height(ui);
    let page = ((height - 92. + 2.) / 84.).floor().max(1.) as i32 * 6;
    let step = |key, expected| {
        press(ui, key);
        assert_eq!(ui.get_selected(), expected);
        let first = ui.get_result_first();
        let count = ui.get_result_count();
        assert_eq!(first % 6, 0);
        assert!(count <= 42 && first + count <= 146);
        assert!((first..first + count).contains(&expected));
    };
    step(Key::RightArrow, 1);
    step(Key::DownArrow, 7);
    step(Key::UpArrow, 1);
    step(Key::LeftArrow, 0);
    step(Key::UpArrow, 144);
    step(Key::DownArrow, 0);
    step(Key::RightArrow, 1);
    step(Key::RightArrow, 2);
    step(Key::UpArrow, 140); // No third item in the last row.
    step(Key::DownArrow, 2);
    step(Key::PageDown, 2 + page);
    step(Key::PageUp, 2);
    for _ in 0..=146 / page {
        press(ui, Key::PageDown);
    }
    step(Key::PageDown, 145);
    assert!(ui.get_result_first() > 0 && ui.get_scroll() < 0.);
    press(ui, Key::Menu);
    assert_eq!(ui.get_menu(), "Grid 145");
    press(ui, Key::Escape);
    assert!(ui.get_app_grid() && ui.get_menu().is_empty());
    for _ in 0..=146 / page {
        press(ui, Key::PageUp);
    }
    step(Key::PageUp, 0);

    compose(ui, "Grid 14", true);
    assert!(!ui.get_app_grid() && !ui.get_home());
    assert_eq!(ui.get_rows().row_count(), 6);
    press(ui, Key::DownArrow);
    assert_eq!(ui.get_selected(), 1);
    ui.invoke_command("clear".into());
    assert!(ui.get_app_grid());
    assert_eq!((ui.get_selected(), ui.get_scroll()), (0, 0.));
    platform::window::resize(ui, ui.get_desired(), true);
    ui.window().dispatch_event(WindowEvent::PointerScrolled {
        position: slint::LogicalPosition::new(632., 147.),
        delta_x: 0.,
        delta_y: -820.,
    });
    let first = ui.get_result_first();
    assert!(first > 0 && first % 6 == 0 && first <= 60);
    assert_eq!((ui.get_selected(), ui.get_scroll()), (0, -820.));
    press(ui, Key::F1);
    assert!(ui.get_settings() && !ui.get_app_grid());
    press(ui, Key::Escape);
    assert!(ui.get_app_grid());
    assert_eq!(ui.get_result_first(), first);
    assert_eq!((ui.get_selected(), ui.get_scroll()), (0, -820.));
    step(Key::PageDown, 60 + page);
    // A shorter refreshed catalog still uses the same window height.
    ctl.fixture(ui, fixture());
    assert_eq!(ui.get_total(), 334.);
    assert_eq!(ui.get_desired(), 426.);
    assert_eq!((ui.get_result_first(), ui.get_result_count()), (0, 24));
    press(ui, Key::Escape);
    assert!(ui.get_home() && !ui.get_app_grid());
}

/// The same app can be the only result before and after switching out of
/// Add Favorite. A release from the first page must never launch it.
fn verify_pressed_choice() {
    use std::{cell::Cell, rc::Rc};
    let ui = App::new().unwrap();
    let actions = Rc::new(Cell::new(0));
    let log = actions.clone();
    ui.on_action(move |action, id| {
        assert_eq!((action.as_str(), id.as_str()), ("open", "shared"));
        log.set(log.get() + 1);
    });
    ui.set_rows(
        Rc::new(slint::VecModel::from(vec![Entry {
            id: "shared".into(),
            label: "同一应用".into(),
            ..Entry::default()
        }]))
        .into(),
    );
    ui.set_reduced(true);
    ui.set_adding(true);
    ui.window().dispatch_event(WindowEvent::Resized {
        size: slint::LogicalSize::new(640., 160.),
    });
    slint::platform::update_timers_and_animations();
    click_at(&ui, 192., 122.);
    assert_eq!(actions.get(), 1);
    let position = slint::LogicalPosition::new(192., 122.);
    let button = slint::platform::PointerEventButton::Left;
    for adding in [false, true] {
        ui.window()
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        ui.set_adding(adding);
        slint::platform::update_timers_and_animations();
        ui.window()
            .dispatch_event(WindowEvent::PointerReleased { position, button });
        assert_eq!(actions.get(), 1, "changed action during press");
    }
    click_at(&ui, 192., 122.);
    assert_eq!(actions.get(), 2);

    // Seven whole rows. The lower inset must not open an eighth result.
    let row = ui.get_rows().row_data(0).unwrap();
    ui.set_rows(Rc::new(slint::VecModel::from(vec![row; 8])).into());
    ui.window().dispatch_event(WindowEvent::Resized {
        size: slint::LogicalSize::new(640., 426.),
    });
    slint::platform::update_timers_and_animations();
    click_at(&ui, 192., 398.);
    assert_eq!(actions.get(), 3);
    click_at(&ui, 192., 422.);
    assert_eq!(actions.get(), 3);
}
