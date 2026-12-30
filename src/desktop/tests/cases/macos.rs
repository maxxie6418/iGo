//! Opt-in native lifecycle test. Only dispatch input to this Slint window.
//! Uses the real app catalog, isolated preferences and test files. No user files,
//! cloud calls, vault access or changes to system event permissions.
use super::*;
use std::{cell::Cell, rc::Rc, time::Instant};

fn snapshot(ui: &App, label: &str) {
    let Some(dir) = std::env::var_os("IGO_MAC_SNAPSHOTS") else {
        return;
    };
    let frame = ui.window().take_snapshot().unwrap();
    if label == "home-material" && ui.get_frost_active() {
        let center = frame
            .as_bytes()
            .chunks_exact(4)
            .nth((frame.width() * (frame.height() / 2) + frame.width() / 2) as usize)
            .unwrap();
        assert_eq!(
            center[3],
            ui.global::<Palette>().get_frost_fill().alpha(),
            "The panel must preserve its tint alpha"
        );
    }
    let path = std::path::Path::new(&dir).join(format!("{label}.png"));
    image::save_buffer(
        path,
        frame.as_bytes(),
        frame.width(),
        frame.height(),
        image::ColorType::Rgba8,
    )
    .unwrap();
}

pub(super) fn verify(
    ui: &App,
    ctl: presentation::Controller,
) -> Result<(), Box<dyn std::error::Error>> {
    let ctl = Rc::new(ctl);
    if platform::window::secondary_test() {
        // Winit calls activateIgnoringOtherApps during didFinishLaunching.
        // Stay prohibited until that call has completed, then show without activation.
        let weak = ui.as_weak();
        let start = ctl.clone();
        slint::Timer::single_shot(Duration::from_millis(50), move || {
            use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
            let app = NSApplication::sharedApplication(objc2::MainThreadMarker::new().unwrap());
            assert!(app.setActivationPolicy(NSApplicationActivationPolicy::Accessory));
            assert!(!app.isActive());
            start.open(&weak.unwrap()).unwrap();
        });
    } else {
        ctl.open(ui)?;
    }
    let controller = ctl.clone();
    let weak = ui.as_weak();
    let step = Rc::new(Cell::new(0));
    let done = step.clone();
    let timer = slint::Timer::default();
    let expires = Instant::now() + Duration::from_secs(36);
    let secondary = platform::window::secondary_test();
    let launch = !secondary && std::env::args().any(|a| a == "--launch-calculator");
    let dictionary = std::env::args().any(|a| a == "--bundled-dictionary");
    let keep = secondary || std::env::args().any(|a| a == "--keep-visible");
    let hide = if keep { "native-hide" } else { "toggle" };
    let mut anchor = None;
    let mut icon_waits = 0;
    let mut icons_before_detach = None;
    let mut checked_english = false;
    let mut resize_cycles = 5;
    let check_transition = |ui: &App| {
        let weak = ui.as_weak();
        slint::Timer::single_shot(Duration::from_millis(110), move || {
            let ui = weak.unwrap();
            let height = ui
                .window()
                .size()
                .to_logical(ui.window().scale_factor())
                .height;
            eprintln!("mid-transition: {height} px (reduced={})", ui.get_reduced());
        });
    };
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(300),
        move || {
            let ui = weak.unwrap();
            let n = step.get();
            if secondary && n < 54 {
                platform::window::check_secondary(&ui);
            }
            let size = ui.window().size().to_logical(ui.window().scale_factor());
            if Instant::now() > expires {
                eprintln!(
                    "timeout step={n} visible={} size={size:?} desired={} foreground={} rows={}",
                    ui.window().is_visible(),
                    ui.get_desired(),
                    platform::window::foreground(&ui),
                    ui.get_rows().row_count()
                );
                step.set(-1);
                slint::quit_event_loop().unwrap();
                return;
            }
            if n == 54 {
                return;
            } // Only the explicit Quit shortcut may finish the test.
            if n == 4 || n == 18 || n == 29 || n == 33 || (n == 6 && launch) {
                if ui.window().is_visible() {
                    return;
                }
            } else if n < 35 {
                if (!keep && !platform::window::foreground(&ui))
                    || size.width != 640.
                    || (size.height - platform::window::target_height(&ui)).abs() > 1.
                {
                    return;
                }
                let expected = if matches!(n, 0 | 6 | 7 | 19 | 27 | 32 | 34) {
                    60.
                } else {
                    426.
                };
                assert_eq!(
                    ui.get_desired(),
                    expected,
                    "step {n} mode={} blank={} notice={}",
                    ui.get_mode(),
                    ui.get_blank(),
                    ui.get_notice()
                );
                let here = ui.window().position();
                assert_eq!(here, *anchor.get_or_insert(here), "input moved in step {n}");
            }
            match n {
                0 => {
                    assert_eq!(ui.get_frost_active(), platform::window::frost_unavailable_reason().is_empty());
                    snapshot(&ui, "home-material");
                    ui.invoke_command("settings".into());
                    ui.invoke_action("option".into(), "frost".into());
                    assert!(!ui.get_frost_active());
                    press(&ui, Key::Escape);
                    snapshot(&ui, "home");
                    compose(&ui, "Calculator", true);
                    check_transition(&ui);
                }
                1 | 5 => {
                    let rows = ui.get_rows();
                    if !rows
                        .iter()
                        .any(|r| r.location == "/System/Applications/Calculator.app")
                    {
                        return;
                    }
                    assert_eq!(ui.get_query(), "Calculator");
                    if n == 1 {
                        snapshot(&ui, "search");
                        press(&ui, Key::F1);
                    } else if launch {
                        let row = rows.row_data(ui.get_selected() as usize).unwrap();
                        assert_eq!(row.location, "/System/Applications/Calculator.app");
                        press(&ui, Key::Return);
                    } else {
                        ui.invoke_command("clear".into());
                    }
                }
                2 => {
                    assert!(ui.get_settings());
                    assert!(
                        ui.get_options().iter().any(|row| row.id == "quit"),
                        "options={} category={} blank={}",
                        ui.get_options().row_count(),
                        ui.get_category(),
                        ui.get_blank()
                    );
                    let enabled = || {
                        ui.get_options()
                            .iter()
                            .find(|r| r.id == "quick-restore")
                            .unwrap()
                            .checked
                    };
                    assert!(!enabled());
                    snapshot(&ui, "settings");
                    if secondary {
                        // Exercise the actual controls and leave both icons hidden
                        // for the remaining recall, note and reminder checks.
                        let checked = |id: &str| {
                            ui.get_options()
                                .iter()
                                .find(|r| r.id == id && r.toggle)
                                .unwrap()
                                .checked
                        };
                        assert!(checked("show-dock") && checked("show-menu-bar"));
                        // The passive test starts without system icons. Align
                        // the isolated preferences before testing all four states.
                        ui.invoke_action("option".into(), "show-menu-bar".into());
                        ui.invoke_action("option".into(), "show-dock".into());
                        for (id, want) in [
                            ("show-menu-bar", (false, true)),
                            ("show-dock", (true, true)),
                            ("show-menu-bar", (true, false)),
                            ("show-dock", (false, false)),
                        ] {
                            ui.invoke_action("option".into(), id.into());
                            assert!(ui.get_settings() && ui.window().is_visible());
                            assert_eq!((checked("show-dock"), checked("show-menu-bar")), want);
                            assert_eq!(controller.fixture_icons(), want);
                            platform::window::check_secondary(&ui);
                        }
                        println!("Dock and menu bar visibility combinations passed");
                    }
                    // Follow the current settings order and V2 layout. Exercise the
                    // real hit target whenever the row fits on this screen.
                    let index = ui
                        .get_options()
                        .iter()
                        .position(|r| r.id == "quick-restore")
                        .unwrap();
                    let row = ui.global::<Metrics>().get_settings_row();
                    let y = ui.get_body_top() + 4. + (index as f32 + 0.5) * row;
                    if y + row / 2. <= size.height {
                        click_at(&ui, size.width - 40., y);
                    } else {
                        ui.invoke_action("option".into(), "quick-restore".into());
                    }
                    assert!(enabled());
                    snapshot(&ui, "restore-on");
                    press(&ui, Key::Escape);
                }
                3 => {
                    assert_eq!(ui.get_query(), "Calculator");
                    platform::window::place_on(&ui, Some(Default::default()), 0.24, 0.21);
                    assert_ne!(ui.window().position(), anchor.unwrap());
                    ui.invoke_command(hide.into());
                }
                4 => ui.invoke_command("show".into()),
                6 if launch => ui.invoke_command("show".into()),
                6 => assert!(ui.get_home()),
                7 => {
                    assert!(ui.get_home() && ui.get_collapsed());
                    press(&ui, Key::Tab);
                    assert!(ui.get_home() && !ui.get_collapsed());
                    press(&ui, Key::Tab);
                    compose(&ui, "report", true);
                }
                8 => {
                    assert!(ui.get_file_mode());
                    if ui.get_busy() || ui.get_rows().row_count() != 24 {
                        return;
                    }
                    assert_eq!(ui.get_result_stride(), 46.);
                    assert_eq!(ui.get_result_top() * 2. + 7. * ui.get_result_stride(), 334.);
                    let row = ui.get_rows().row_data(0).unwrap();
                    assert_eq!(row.file_date.len(), 10);
                    assert_eq!(row.match_text.to_ascii_lowercase(), "report");
                    assert!(!row.hint.is_empty());
                    snapshot(&ui, "file-list");
                    ui.invoke_command("preview".into());
                }
                9 => {
                    let preview = ui.global::<Preview>();
                    if preview.get_excerpt() != "isolated sample" {
                        return;
                    }
                    snapshot(&ui, "files");
                    ui.invoke_command("search-type".into());
                    ui.invoke_action("choose".into(), "1".into());
                    assert!(ui.get_folders());
                    assert_eq!(ui.get_query(), "report");
                    ui.invoke_command("files".into());
                    assert!(ui.get_folders());
                    ui.invoke_command("mixed".into());
                    assert!(!ui.get_folders());
                    ui.invoke_command("clear".into());
                    ui.invoke_command("apps".into());
                    ui.invoke_command("translation".into());
                }
                10 => {
                    assert_eq!(ui.global::<Translation>().get_status(), "empty");
                    snapshot(&ui, "translation-empty");
                    compose(&ui, "Light", true);
                }
                11 => {
                    if dictionary {
                        let tr = ui.global::<Translation>();
                        if tr.get_status() != "ready" {
                            return;
                        }
                        if !checked_english {
                            assert!(!tr.get_chinese());
                            assert_eq!(tr.get_result(), "光");
                            assert_eq!(tr.get_count(), 5);
                            snapshot(&ui, "translation");
                            checked_english = true;
                            ui.invoke_command("clear".into());
                            compose(&ui, "你好", true);
                            return;
                        }
                        assert!(tr.get_chinese());
                        assert!(tr.get_result().contains("hello"), "{}", tr.get_result());
                        snapshot(&ui, "translation-zh");
                    }
                    ui.invoke_command("clear".into());
                }
                12 => {
                    assert!(ui.get_translating() && ui.get_query().is_empty());
                    press(&ui, Key::Tab);
                    assert!(!ui.get_chatting());
                    assert!(ui.get_noting(), "{}", ui.get_note_error());
                    ui.invoke_command("note-next".into());
                    assert!(ui.get_home() && ui.get_blank());
                    press(&ui, Key::F1);
                    ui.invoke_action("option".into(), "dark".into());
                }
                13 => {
                    assert!(ui.get_settings() && ui.global::<Palette>().get_dark());
                    snapshot(&ui, "dark");
                    press(&ui, Key::Escape);
                }
                14 => {
                    assert!(ui.get_home() && ui.get_query().is_empty());
                    ui.invoke_command("settings".into());
                    ui.invoke_action("option".into(), "dark".into());
                    press(&ui, Key::Escape);
                    click_at(&ui, 47., 76.);
                }
                15 => {
                    assert!(ui.get_app_grid());
                    let rows = ui.get_rows();
                    if ui.get_busy() {
                        return;
                    }
                    // Give asynchronous icon extraction time for a useful snapshot.
                    // A missing system icon can legitimately use the built-in fallback.
                    let loaded = rows
                        .iter()
                        .take(24)
                        .filter(|r| r.icon.size().width > 0)
                        .count();
                    if loaded < rows.row_count().min(24) && icon_waits < 4 {
                        icon_waits += 1;
                        return;
                    }
                    assert!(loaded > 0);
                    icon_waits = 0;
                    snapshot(&ui, "all-grid");
                    press(&ui, Key::RightArrow);
                    press(&ui, Key::DownArrow);
                    assert_eq!(ui.get_selected(), 7);
                    press(&ui, Key::PageDown);
                }
                16 => {
                    let rows = ui.get_rows();
                    let selected = ui.get_selected() as usize;
                    assert!(selected > 7);
                    let first = (-ui.get_scroll() / ui.get_result_stride()).round() as usize * 6;
                    let loaded = rows
                        .iter()
                        .skip(first)
                        .take(24)
                        .filter(|r| r.icon.size().width > 0)
                        .count();
                    if loaded < rows.row_count().saturating_sub(first).min(24) && icon_waits < 4 {
                        icon_waits += 1;
                        return;
                    }
                    assert!(loaded > 0);
                    snapshot(&ui, "all-grid-page");
                    eprintln!(
                        "All apps: {} entries, {size:?}, selected={selected}",
                        rows.row_count()
                    );
                    press(&ui, Key::Escape);
                }
                17 => {
                    assert!(ui.get_home() && !ui.get_app_grid());
                    press(&ui, Key::F1);
                    ui.invoke_action("option".into(), "quick-restore".into());
                    press(&ui, Key::Escape);
                    compose(&ui, "discard on hide", true);
                    ui.invoke_command(hide.into());
                }
                18 => {
                    assert!(ui.get_query().is_empty());
                    ui.invoke_command("show".into());
                }
                19 => {
                    assert!(ui.get_home() && ui.get_query().is_empty());
                    click_at(&ui, 30., 30.);
                }
                20 => {
                    assert!(!ui.get_minimal());
                    // Repeat native animation in both directions. The checks above
                    // verify the final frame size and top-left anchor on every pass.
                    if resize_cycles > 0 {
                        resize_cycles -= 1;
                        click_at(&ui, 30., 30.);
                        step.set(19);
                        return;
                    }
                    snapshot(&ui, "expanded");
                    click_at(&ui, 575., 76.);
                }
                21 => {
                    assert!(ui.get_noting());
                    ui.invoke_command("note-tools".into());
                    assert_eq!(ui.get_tool_focus(), 3);
                    press(&ui, Key::Return);
                    assert_eq!(ui.get_tool_focus(), -1);
                    ui.invoke_action("format".into(), "bold".into());
                    controller.insert_note(&ui, "周末计划");
                    assert_eq!(ui.get_note_count(), 4);
                    ui.invoke_action("format".into(), "bold".into());
                    controller.insert_note(&ui, "\n去图书馆");
                    ui.invoke_action("format".into(), "task".into());
                    controller.insert_note(&ui, "借书");
                    assert_eq!(ui.get_note_count(), 10);
                    assert_ne!(ui.get_note_active() & 32, 0);
                    assert_eq!(ui.get_note_error(), "");
                    snapshot(&ui, "note");
                    ui.invoke_command("settings".into());
                    ui.invoke_action("category".into(), "3".into());
                }
                22 => {
                    snapshot(&ui, "features");
                    // Recreate the native editor from persisted bytes, not retained state.
                    controller.discard_editor();
                    ui.invoke_action("category".into(), "1".into());
                    edit_options(&ui, "layout", &["layout-1"]);
                    compose(&ui, "工具栏", true);
                    snapshot(&ui, "layout");
                    press(&ui, Key::Escape);
                    press(&ui, Key::Escape);
                }
                23 => {
                    assert!(ui.get_noting() && ui.get_bottom() && ui.get_note_count() == 10);
                    snapshot(&ui, "bottom-note");
                    ui.invoke_command("settings".into());
                    edit_options(&ui, "layout", &["layout-2"]);
                    press(&ui, Key::Escape);
                }
                24 => {
                    assert!(ui.get_noting() && ui.get_split() && !ui.get_bottom());
                    snapshot(&ui, "split-note");
                    ui.invoke_command("note-next".into());
                    ui.invoke_command("all".into());
                }
                25 => {
                    assert!(ui.get_app_grid() && ui.get_split());
                    snapshot(&ui, "split-grid");
                    press(&ui, Key::Escape);
                }
                26 => {
                    assert!(ui.get_home() && !ui.get_minimal());
                    click_at(&ui, 30., 30.);
                    check_transition(&ui);
                }
                27 => {
                    assert!(ui.get_collapsed());
                    compose(&ui, "输入", true);
                    ui.invoke_select_text(6, 3);
                    ui.invoke_command("note".into());
                }
                28 => {
                    assert!(ui.get_noting() && ui.get_note_count() == 10);
                    assert!(ui.invoke_keyboard(Key::Return.into(), false, false, true, false));
                    assert!(platform::web::take_test_url().is_none());
                    ui.invoke_command("note-next".into());
                    assert_eq!(ui.get_query(), "输入");
                    assert_eq!((ui.get_anchor(), ui.get_cursor()), (6, 3));
                    ui.invoke_command("settings".into());
                    ui.invoke_action("option".into(), "page-apps".into());
                    press(&ui, Key::Escape);
                    assert!(ui.get_file_mode());
                    ui.invoke_command(hide.into());
                }
                29 => ui.invoke_command("show".into()),
                30 => {
                    super::check_file_tips(&ui);
                    snapshot(&ui, "file-tips");
                    assert_eq!(ui.get_result_stride(), 42.);
                    assert_eq!(ui.get_result_top() * 2. + 7. * ui.get_result_stride(), 302.);
                    ui.invoke_command("settings".into());
                    ui.invoke_action("option".into(), "page-apps".into());
                    press(&ui, Key::Escape);
                    ui.invoke_command("apps".into());
                }
                31 => {
                    verify_combinations(&ui);
                }
                32 => {
                    assert!(ui.get_collapsed());
                    click_at(&ui, 608., 30.);
                    press(&ui, Key::Escape);
                    assert!(!ui.window().is_visible());
                }
                33 => ui.invoke_command("show".into()),
                34 => {
                    assert!(ui.get_home() && ui.get_blank());
                    ui.invoke_command("note".into());
                }
                35 => {
                    assert!(ui.get_noting());
                    compose(&ui, "：置顶", true);
                    assert!(ui.get_note_pin_input());
                    ui.invoke_command("clear".into());
                    compose(&ui, ":再读", true);
                    assert!(ui.get_note_pin_input());
                    press(&ui, Key::Return);
                    assert!(ui.get_note_pinned());
                    assert_eq!(ui.get_pin_label(), "再读");
                    assert!(!ui.get_note_pin_input());
                    assert!(ui.get_query().is_empty());
                    assert_eq!(ui.get_note_count(), 12);
                    click_at(&ui, 60., 76.);
                }
                36 => {
                    ui.invoke_command("alarm:1:5".into());
                    assert!(ui.get_note_reminded());
                    assert!(!ui.get_reminder_countdown().is_empty());
                    icons_before_detach = Some(controller.fixture_icons());
                    ui.invoke_command("note-detach".into());
                }
                37 => {
                    assert!(ui.get_detached(), "{}", ui.get_note_error());
                    assert_eq!(Some(controller.fixture_icons()), icons_before_detach);
                    controller.insert_note(&ui, "一遍");
                    assert_eq!(ui.get_note_count(), 14);
                    assert!(ui.get_note_reminded());
                }
                38 => {
                    controller.fixture_dock(&ui);
                    ui.invoke_command("desk-peek".into());
                    controller.check_peek();
                    assert_eq!(Some(controller.fixture_icons()), icons_before_detach);
                }
                39 => {
                    ui.invoke_command("desk-fold".into());
                    ui.invoke_command("desk-focus".into());
                }
                40 => {
                    ui.invoke_command("desk-merge".into());
                    assert!(!ui.get_detached() && ui.get_noting());
                    assert_eq!(Some(controller.fixture_icons()), icons_before_detach);
                    assert_eq!(ui.get_note_count(), 14);
                    assert!(ui.get_note_reminded());
                    ui.invoke_command("native-hide".into());
                }
                41 => controller.fixture_due(&ui),
                42 => {
                    controller.fixture_check_alert(&ui);
                    ui.invoke_command("alarm:2:5".into());
                    assert!(!ui.get_reminder_due());
                    assert!(!ui.get_reminder_countdown().is_empty());
                    ui.invoke_command("show".into());
                }
                43 => ui.invoke_command("note".into()),
                44 => {
                    assert!(ui.get_note_reminded());
                    ui.invoke_action("format".into(), "reminder".into());
                }
                45 => {
                    ui.invoke_command("alarm:3:remove".into());
                    assert!(ui.get_reminder_countdown().is_empty());
                    ui.invoke_command("settings".into());
                }
                46 => {
                    controller.discard_editor();
                    press(&ui, Key::Escape);
                    assert_eq!(ui.get_note_count(), 14);
                    assert!(!ui.get_note_reminded());
                    assert_eq!(ui.get_pin_label(), "再读一遍");
                    assert!(ui.get_pinned_line() >= 0);
                    ui.invoke_command("unpin".into());
                    assert_eq!(ui.get_pinned_line(), -1);
                    ui.invoke_command("apps".into());
                    controller.fixture_home(&ui);
                    if ui.get_collapsed() {click_at(&ui,30.,30.);}
                }
                47 => {
                    assert!(ui.get_split() && ui.get_first_count()==6);
                    snapshot(&ui,"split-filled");
                    ui.invoke_command("settings".into());
                    ui.invoke_action("option".into(),"frost".into());
                    press(&ui,Key::Escape);
                }
                48 => {
                    snapshot(&ui,"material-filled");
                    ui.invoke_command("settings".into());
                    ui.invoke_action("option".into(),"frost".into());
                    edit_options(&ui,"layout",&["layout-0"]);
                    press(&ui,Key::Escape);
                }
                49 => {
                    snapshot(&ui,"filled");
                    ui.invoke_command("chat".into());
                }
                50 if ui.get_chatting() => {
                    snapshot(&ui, "chat-welcome");
                    compose(&ui,"帮我把这条通知写得更自然：明天 10 点开评审会，请准时参加。",true);
                    let id = controller.fixture_stream_start(&ui);
                    controller.fixture_stream_update(&ui, id, Some("发到团队群里，可以这样写：\n\n大家好，明天上午 10 点我们一起过一下方案，欢迎带着问题来讨论。明天见！\n\n如果是日历邀请，可以再短一点：\n明天上午 10 点开评审会，请大家准时参加，谢谢！"));
                    controller.fixture_stream_update(&ui, id, None);
                }
                50 => assert!(ui.get_home() && !ui.get_chatting()),
                51 => {
                    if ui.get_chatting() {
                        snapshot(&ui,"chat-one");
                    }
                    ui.invoke_command("settings".into());
                    edit_options(&ui,"layout",&["layout-2"]);
                    press(&ui,Key::Escape);
                }
                52 => ui.invoke_command("apps".into()),
                53 => {
                    assert!(ui.invoke_keyboard("q".into(), true, false, false, false));
                }
                _ => unreachable!(),
            }
            step.set(n + 1);
        },
    );
    platform::window::run_until_quit(move || ctl.shutdown())?;
    assert_eq!(done.get(), 54, "native event loop exited at wrong step");
    if secondary {
        println!(
            "Secondary display {:?}, no activation or global hotkeys",
            platform::window::test_screen()
        );
    } else {
        println!("Mac hotkey registration passed");
    }
    println!(
        "Mac window, app grid, search, settings, default position, restore on/off, preview, toolbar, note, hidden reminder and snooze, dock preview, detach and merge, all 15 mode combinations and Quit passed. Calculator={launch}, dictionary={dictionary}"
    );
    Ok(())
}

// Exercise every nonempty set of publicly available modes.
// Enabling before disabling prevents a transient empty set between masks.
fn verify_combinations(ui: &App) {
    let names = ["apps", "files", "translation", "note"];
    let all = (1u32 << names.len()) - 1;
    let mut current = all;
    for mask in 1..=all {
        ui.invoke_command("settings".into());
        ui.invoke_action("category".into(), "3".into());
        for enabled in [true, false] {
            for (i, name) in names.iter().enumerate() {
                let bit = 1 << i;
                if (current ^ mask) & bit != 0 && (mask & bit != 0) == enabled {
                    ui.invoke_action("option".into(), format!("page-{name}").into());
                }
            }
        }
        let expected: Vec<_> = names
            .iter()
            .copied()
            .enumerate()
            .filter_map(|(i, name)| (mask & (1 << i) != 0).then_some(name))
            .collect();
        if expected.len() == 1 {
            ui.invoke_action("option".into(), format!("page-{}", expected[0]).into());
            assert!(ui.get_notice().contains("至少保留"));
        }
        press(ui, Key::Escape);
        assert_eq!(ui.get_modes().row_count(), expected.len());
        ui.invoke_command(expected[0].into());
        for name in expected.iter().cycle().skip(1).take(expected.len()) {
            if ui.get_noting() {
                assert_eq!(ui.get_note_count(), 10);
                ui.invoke_command("note-next".into());
            } else {
                press(ui, Key::Tab);
            }
            assert_eq!(ui.get_mode(), *name, "mask {mask}");
        }
        current = mask;
    }
    assert!(ui.get_home());
    if !ui.get_collapsed() {
        ui.invoke_command("browse".into());
    }
}
