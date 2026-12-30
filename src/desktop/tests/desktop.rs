//! Winit requires a main-thread event loop. Keep the acceptance executable
//! separate from the product and use only synthetic entries and a fresh profile.
#![allow(dead_code, unused_imports)]

#[path = "../src/components.rs"]
mod components;
#[path = "../src/files.rs"]
mod files;
#[path = "../src/platform/mod.rs"]
mod platform;
#[path = "../src/presentation/mod.rs"]
mod presentation;
#[path = "../src/storage/mod.rs"]
mod storage;

#[path = "cases/blur.rs"]
mod blur;
#[path = "cases/chat_gate.rs"]
mod chat_gate;
#[path = "cases/input.rs"]
mod input_cases;
#[path = "cases/language.rs"]
mod language_cases;
#[cfg(target_os = "macos")]
#[path = "cases/macos.rs"]
mod macos;
#[path = "cases/media.rs"]
mod media_cases;
#[path = "cases/note_pin.rs"]
mod note_pin;
#[path = "cases/panel.rs"]
mod panel;
#[cfg(windows)]
#[path = "cases/platform/secondary.rs"]
mod secondary;
#[path = "cases/update.rs"]
mod update;

use components::*;
use i_slint_core::input::{InternalKeyEvent, KeyEventType};
use igo_core::{AppEntry, AppKind};
use slint::{
    ComponentHandle, Model,
    platform::{Key, WindowEvent},
};
use std::{fs, io::Write, time::Duration};

fn compose(ui: &App, text: &str, commit: bool) {
    let mut event = InternalKeyEvent::default();
    if commit {
        event.event_type = KeyEventType::CommitComposition;
        event.key_event.text = text.into();
    } else {
        event.event_type = KeyEventType::UpdateComposition;
        event.preedit_text = text.into();
        event.preedit_selection = Some(text.len() as i32..text.len() as i32);
    }
    ui.window().dispatch_event(WindowEvent::internal(event));
}
fn press(ui: &App, key: Key) {
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
}
#[track_caller]
fn check_file_tips(ui: &App) {
    assert!(ui.get_file_mode());
    assert!(ui.get_blank(), "query: {:?}", ui.get_query());
    assert!(ui.get_file_tips());
    assert!(!ui.get_busy() && ui.get_empty().is_empty() && ui.get_status().is_empty());
    assert_eq!((ui.get_selected(), ui.get_rows().row_count()), (-1, 0));
    assert_eq!((ui.get_alternatives(), ui.get_scroll()), (0, 0.));
    assert!(ui.get_inspection().is_empty());
    let preview = ui.global::<Preview>();
    assert!(!preview.get_expanded() && preview.get_item().is_empty());
}
fn verify_folder_favorites(ui: &App, dir: &std::path::Path) {
    let before = ui.get_rows().iter().map(|row| row.id).collect::<Vec<_>>();
    let path = platform::files::normalize(dir).unwrap();
    let action = |a: &str, b: &str| ui.invoke_action(a.into(), b.into());
    action("folder-drop", path.to_str().unwrap());
    action("folder-drop", path.to_str().unwrap());
    assert_eq!(ui.get_rows().row_count(), before.len() + 1);
    let row = ui.get_rows().row_data(before.len()).unwrap();
    assert!(row.folder && row.favorite && !row.file);
    action("menu", &row.id);
    assert!(
        ui.get_actions()
            .iter()
            .any(|op| op.id == "folder-replace" && op.label == "重新选择文件夹")
    );
    assert!(ui.get_actions().iter().any(|op| op.id == "locate"));
    assert!(!ui.get_actions().iter().any(|op| op.id == "launch-app"));
    action("choose", "2");
    assert_eq!(ui.get_folder_edit_id(), row.id);
    action("folder-save", "开发文档");
    assert!(ui.get_folder_edit_id().is_empty());
    action("move:-2", &row.id);
    assert_eq!(ui.get_rows().row_data(0).unwrap().label, "开发文档");
    assert!(ui.invoke_keyboard(Key::RightArrow.into(), false, false, true, false));
    assert_eq!(ui.get_rows().row_data(1).unwrap().id, row.id);
    action("star", &row.id);
    assert_eq!(
        ui.get_rows().iter().map(|item| item.id).collect::<Vec<_>>(),
        before
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("report-00.txt")).unwrap(),
        "isolated sample"
    );
}
fn verify_bindings(ui: &App) {
    press(ui, Key::F6);
    assert!(ui.get_tool_focus() >= 0);
    press(ui, Key::F6);
    assert_eq!(ui.get_tool_focus(), -1);
    let option = |id: &str| ui.invoke_action("option".into(), id.into());
    let binding = |id: &str| ui.invoke_action("binding".into(), id.into());
    press(ui, Key::F1);
    ui.invoke_action("category".into(), "2".into());
    assert!(ui.get_options().iter().any(|r| r.id == "key-0"));
    assert!(ui.get_search_hints());
    option("search-hints");
    assert!(!ui.get_search_hints());
    option("search-hints");
    assert!(ui.get_search_hints());
    option("key-0");
    press(ui, Key::F5);
    assert!(!ui.get_binding_error().is_empty());
    binding("save");
    assert!(!ui.get_binding_title().is_empty());
    press(ui, Key::Escape);
    assert!(ui.get_settings() && ui.get_binding_title().is_empty());
    option("key-0");
    press(ui, Key::F8);
    assert_eq!(ui.get_binding_value(), "F8");
    press(ui, Key::Return);
    press(ui, Key::Escape);
    press(ui, Key::F1);
    assert!(!ui.get_settings());
    press(ui, Key::F8);
    assert!(ui.get_settings());
    option("key-0");
    binding("reset");
    binding("save");
    option("key-10");
    ui.invoke_keyboard("@".into(), false, true, false, false);
    assert!(!ui.get_binding_error().is_empty());
    ui.invoke_keyboard("!".into(), false, true, false, false);
    binding("save");
    press(ui, Key::Escape);
    compose(ui, "！tree", true);
    assert!(ui.get_translating());
    assert_eq!(ui.get_query(), "tree");
    ui.invoke_command("apps".into());
    compose(ui, " ！", true);
    assert!(ui.invoke_keyboard(" ".into(), false, false, false, false));
    assert!(ui.get_translating());
    assert_eq!(ui.get_query(), "tree");
    press(ui, Key::F1);
    option("key-10");
    binding("reset");
    binding("save");
    press(ui, Key::Escape);
    ui.invoke_command("apps".into());
    ui.invoke_command("clear".into());
    if !ui.get_collapsed() {
        click_at(ui, 30., 30.);
    }
    // Rebinding mode switching must keep the same first step, even with apps alone.
    press(ui, Key::F1);
    option("key-2");
    press(ui, Key::F8);
    binding("save");
    for id in ["page-files", "page-translation", "page-chat"] {
        option(id);
    }
    press(ui, Key::Escape);
    assert!(ui.get_collapsed() && ui.get_modes().row_count() == 1);
    press(ui, Key::F8);
    assert!(ui.get_home() && !ui.get_collapsed());
    press(ui, Key::F8);
    assert!(ui.get_home() && !ui.get_collapsed());
    press(ui, Key::F1);
    for id in ["page-files", "page-translation", "page-chat"] {
        option(id);
    }
    option("key-2");
    binding("reset");
    binding("save");
    press(ui, Key::Escape);
    ui.invoke_command("browse".into());
    assert!(ui.get_collapsed());
}
fn edit_options(ui: &App, sheet: &str, ids: &[&str]) {
    ui.invoke_action("option".into(), format!("detail-{sheet}").into());
    assert!(!ui.get_detail_title().is_empty());
    for id in ids {
        assert!(
            ui.get_detail_rows().iter().any(|r| r.id == *id),
            "missing {id} in {sheet}"
        );
        ui.invoke_action("detail".into(), (*id).into());
    }
    ui.invoke_action("detail".into(), "save".into());
    assert_eq!(ui.get_detail_title(), "", "{}", ui.get_detail_error());
}
fn click_at(ui: &App, x: f32, y: f32) {
    let position = slint::LogicalPosition::new(x, y);
    let button = slint::platform::PointerEventButton::Left;
    for event in [
        WindowEvent::PointerMoved { position },
        WindowEvent::PointerPressed { position, button },
        WindowEvent::PointerReleased { position, button },
    ] {
        ui.window().dispatch_event(event);
    }
}
fn fixture() -> Vec<AppEntry> {
    (0..24)
        .map(|i| AppEntry {
            id: format!("sample-{i}"),
            name: match i {
                0 => "设计工具".into(),
                1 => "我的设计".into(),
                2 => "微信".into(),
                _ => format!("View {i:02}"),
            },
            kind: AppKind::Shortcut,
            source: format!(r"C:\sample\folder-{i}\test.lnk"),
        })
        .collect()
}

// Compare a weak app substring and an exact file stem against a real isolated index.
fn verify_default_search(ui: &App, ctl: &presentation::Controller) {
    let mut entries = fixture();
    entries[3].name = "Sample report-00 viewer".into();
    ctl.fixture(ui, entries);
    let query = |s: &str| {
        ui.set_query(s.into());
        ui.invoke_command("edit".into());
    };
    let wait = || {
        for _ in 0..400 {
            ui.invoke_command("receive".into());
            if ui.get_file_mode()
                && ui
                    .get_rows()
                    .row_data(0)
                    .is_some_and(|r| r.file && r.label == "report-00.txt")
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!(
            "missing report, mode={} status={} rows={}",
            ui.get_mode(),
            ui.get_status(),
            ui.get_rows().row_count()
        );
    };
    query("128*3+50");
    let calc = ui.get_rows().row_data(0).unwrap();
    assert!(calc.calculation && calc.label == "434" && !ui.get_file_mode());
    ctl.take_copies();
    press(ui, Key::Return);
    assert_eq!(ctl.take_copies(), ["434"]);
    press(ui, Key::Tab);
    assert_eq!(ui.get_query(), "434");
    assert!(!ui.get_rows().iter().any(|r| r.calculation));
    query("（１００＋２０）×０．８");
    let row = ui.get_rows().row_data(0).unwrap();
    assert!(row.calculation && row.label == "96");
    ui.invoke_action("open".into(), row.id);
    assert_eq!(ctl.take_copies(), ["96"]);
    query("1/0");
    press(ui, Key::Return);
    assert!(ctl.take_copies().is_empty());
    query("");
    assert!(!ui.get_rows().iter().any(|r| r.calculation));
    query("report-00");
    assert!(!ui.get_file_mode() && ui.get_rows().row_data(0).unwrap().id == "sample-3");
    query("report-00.txt");
    wait();
    assert_eq!(ui.get_mode(), "apps");
    ui.invoke_command("apps".into());
    assert!(!ui.get_file_mode() && ui.get_rows().row_count() == 0);
    assert!(ui.get_app_miss());
    assert_eq!(ui.get_cycle_shortcut(), "Tab");
    assert!(!ui.get_web_key().is_empty());
    press(ui, Key::Tab);
    assert!(ui.get_file_mode() && !ui.get_app_miss());
    ui.invoke_command("apps".into());
    assert!(ui.get_app_miss());
    query("report-00");
    assert!(!ui.get_file_mode() && ui.get_rows().row_data(0).unwrap().id == "sample-3");
    let modes = ui.get_modes();
    query("report-00.txt");
    assert!(ui.get_modes() == modes);
    assert!(!ui.get_file_mode());
    ui.invoke_command("translation".into());
    assert!(ui.get_translating());
    ui.invoke_command("apps".into());
    assert!(!ui.get_file_mode() && ui.get_query() == "report-00.txt");
    query("");
    query("report-00.txt");
    wait();
    query("View");
    assert!(!ui.get_file_mode());
    press(ui, Key::F1);
    let w = ctl.fixture_workspace();
    w.set_query("智能模式".into());
    w.invoke_action("@filter".into());
    assert_eq!(w.get_groups().row_count(), 1);
    w.invoke_action("search-strategy".into());
    w.invoke_action("@close".into());
    assert!(w.get_query().is_empty() && w.window().is_visible());
    w.invoke_action("@close".into());
    assert_eq!(ui.get_query(), "View");
    query("report-00");
    wait();
    assert_eq!(ui.get_mode(), "apps");
    query("View");
    query("report-00");
    press(ui, Key::DownArrow);
    for _ in 0..20 {
        ui.invoke_command("receive".into());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        !ui.get_file_mode(),
        "background result stole manual selection"
    );
    assert!(ui.invoke_keyboard(Key::Return.into(), true, false, false, false));
    wait();
    assert_eq!(ui.get_mode(), "files");
    query("View");
    assert!(ui.get_file_mode());
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(windows)]
    if std::env::args().nth(1).as_deref() == Some("--secondary-preview") {
        return secondary::preview(&std::env::args().nth(2).unwrap_or_else(|| "pin".into()));
    }
    if std::env::args().any(|arg| arg == "--ignored") {
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    if platform::window::secondary_test()
        && std::env::args().any(|s| {
            matches!(
                s.as_str(),
                "--foreground-probe" | "--calculator-smoke" | "--launch-calculator"
            )
        })
    {
        return Err("副屏测试不允许前台探测或启动外部应用".into());
    }
    // Separately opted-in smoke test. Never use an arbitrary installed application.
    if std::env::args().any(|arg| arg == "--calculator-smoke") {
        #[cfg(target_os = "macos")]
        let calc = platform::apps::discover_progress(|_| {})?
            .entries
            .into_iter()
            .find(|app| {
                app.kind == AppKind::Bundle && app.source == "/System/Applications/Calculator.app"
            })
            .ok_or("macOS Calculator isn't available")?;
        #[cfg(windows)]
        let calc = platform::apps::discover()?
            .into_iter()
            .find(|app| {
                app.kind == AppKind::Packaged
                    && app.source == "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"
            })
            .ok_or("Windows Calculator isn't available")?;
        platform::apps::launch(&calc, false)?;
        println!("System accepted the Calculator activation");
        return Ok(());
    }
    let native = cfg!(target_os = "macos") && std::env::args().any(|arg| arg == "--mac-window");
    let foreground = std::env::args().any(|arg| arg == "--foreground-probe");
    let auto_probe = foreground && std::env::args().any(|arg| arg == "--index-startup");
    let verify_pin = std::env::args().any(|arg| arg == "--note-pin");
    let ui = components::window()?;
    let endpoint = platform::window::Endpoint::open(if foreground {
        "iGo-test-foreground"
    } else if native {
        "iGo-test-mac-window"
    } else {
        "iGo-test-input"
    })?
    .ok_or("Already testing this instance")?;
    let resident = platform::window::Resident::start(
        &ui,
        if native {
            platform::window::shortcut_names()[0]
        } else if foreground {
            "isolated-probe"
        } else {
            "unregistered"
        },
        endpoint,
    )?;
    let temporary = storage::test_base();
    let root = temporary.join(format!(
        "igo-check-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    fs::create_dir(&root)?;
    let store = storage::Store::isolated(root.clone());
    #[cfg(target_os = "macos")]
    if native && platform::window::secondary_test() {
        assert!(!resident.shortcut_active());
        store.save_preview(true)?;
    } else if native {
        assert!(
            resident.shortcut_active(),
            "default shortcut already in use"
        );
        resident.change_shortcut("Ctrl+Option+K")?;
        assert!(resident.shortcut_active());
        resident.change_shortcut(platform::window::shortcut_names()[0])?;
        store.save_preview(true)?;
    }
    let reports = root.join("reports");
    fs::create_dir(&reports)?;
    for i in 0..24 {
        fs::write(
            reports.join(format!("report-{i:02}.txt")),
            "isolated sample",
        )?;
    }
    let mut prefs = storage::Preferences {
        icons: native,
        // Optional for UI checks on a desktop in active use. The ordinary
        // lifecycle test and synthetic blur cases retain their original policy.
        hide_on_blur: !verify_pin
            && (!native
                || !std::env::args()
                    .any(|a| matches!(a.as_str(), "--keep-visible" | "--secondary-screen"))),
        // An older build saved a drag. It must not position a new panel.
        position: (0.23, 0.55),
        tools: storage::Tools {
            media: false,
            cloud: false,
            ..Default::default()
        },
        files: storage::FilePreferences {
            auto_index: auto_probe,
            standard: [false; 3],
            extra: vec![reports.clone()],
            ..Default::default()
        },
        ..Default::default()
    };
    // The interaction suite starts with the saved single-bar layout. It also
    // exercises bottom and split layouts through the real settings controls.
    let mut panel = storage::Panel {
        status: false,
        ..Default::default()
    };
    if !native && !foreground && !verify_pin {
        prefs.files.excluded.push(reports.join("ignored"));
        // Existing profiles can have only chat selected and a custom prefix.
        panel.apps = false;
        panel.files = false;
        panel.translation = false;
        panel.note = false;
        let mut old = storage::Interaction::default();
        old.prefixes[3] = "!".into();
        store.save_interaction(&old)?;
    } else if foreground || verify_pin {
        // The foreground probe samples solid palette pixels for painted frames.
        store.save_interaction(&storage::Interaction {
            frost: false,
            ..Default::default()
        })?;
    }
    store.save_panel(&panel)?;
    let ctl = presentation::install(&ui, store.clone(), prefs, String::new(), resident);
    // Retain regression coverage for the fallback on hosts that cannot create a second window.
    ctl.fixture_embedded_settings(!foreground);
    #[cfg(target_os = "macos")]
    if native {
        macos::verify(&ui, ctl)?;
        if platform::window::secondary_test() {
            let (saved, warning) = store.load_interaction()?;
            assert!(warning.is_empty() && !saved.show_dock && !saved.show_menu_bar);
        }
        let (note, warning) = store.load_note()?;
        assert!(warning.is_empty() && note.starts_with(br"{\rtf"));
        assert!(store.load_panel()?.0.status);
        assert_eq!(root.parent(), Some(temporary.as_path()));
        fs::remove_dir_all(root)?;
        return Ok(());
    }
    if auto_probe {
        // Exercise the production timer without entering file mode or touching real user roots.
        ctl.open(&ui)?;
        assert!(!ctl.fixture_index());
    } else {
        ui.show()?;
    }
    platform::window::place_on(&ui, Some(Default::default()), 0.5, 0.46);
    if !foreground {
        ui.set_reduced(true);
    }
    ctl.fixture(&ui, fixture());
    platform::window::resize(&ui, ui.get_desired(), true);
    // AppKit defers the first native resize until Winit starts. The
    // synchronous suite needs a non-empty editor before its first IME commit.
    #[cfg(target_os = "macos")]
    if !foreground {
        ui.window().dispatch_event(WindowEvent::Resized {
            size: slint::LogicalSize::new(640., 426.),
        });
    }
    ui.invoke_activate();
    if foreground {
        assert_eq!(ui.get_desired(), 60.);
        println!("READY");
        std::io::stdout().flush()?;
        slint::run_event_loop_until_quit()?;
        ctl.shutdown();
    } else if verify_pin {
        // Raw window handles for the native editor become available only
        // after Winit resumes. Keep the regular synchronous suite headless.
        let panel = ui.clone_strong();
        let ctl = std::rc::Rc::new(ctl);
        let notes = ctl.clone();
        slint::Timer::single_shot(Duration::from_millis(180), move || {
            panel.invoke_activate();
            note_pin::verify(&panel, &notes);
            panel.invoke_command("note".into());
            panel.invoke_command("note-detach".into());
            slint::Timer::single_shot(Duration::from_millis(180), move || {
                assert!(panel.get_detached());
                panel.invoke_command("apps".into());
                platform::window::resize(&panel, panel.get_desired(), true);
                click_at(&panel, 550., 30.);
                slint::Timer::single_shot(Duration::from_millis(180), move || {
                    assert!(panel.get_home() && panel.get_detached());
                    notes.fixture_timer_position(&panel);
                    slint::quit_event_loop().unwrap();
                });
            });
        });
        slint::run_event_loop_until_quit()?;
        ctl.shutdown();
        ui.hide()?;
        println!("Note input, paragraph pin, caret, home strip and unpin passed");
    } else {
        update::verify(&ui, &ctl, &root);
        chat_gate::verify(&ui);
        ctl.fixture_enable_chat(&ui);
        panel::verify(&ui);
        verify_bindings(&ui);
        input_cases::verify_restore_switch(&ui, &ctl);
        media_cases::verify(&ui, &ctl);
        language_cases::verify(&ui, &ctl);
        input_cases::verify(&ui, &ctl);
        blur::verify(&ui, &ctl);
        assert!(ui.get_collapsed());
        press(&ui, Key::Tab);
        assert!(ui.get_home() && !ui.get_collapsed() && ui.get_mode() == "apps");
        assert!(ui.invoke_keyboard(Key::Tab.into(), false, false, false, true));
        assert!(ui.get_home() && !ui.get_collapsed());
        let origin = ui.window().position();
        assert_eq!(ui.get_modes().row_count(), 4);
        assert!(ui.get_starter() && ui.get_home());
        assert_eq!((ui.get_selected(), ui.get_rows().row_count()), (-1, 0));
        press(&ui, Key::Return);
        assert!(ui.get_home());
        press(&ui, Key::Tab);
        check_file_tips(&ui);
        ui.set_search_hints(false);
        assert!(!ui.get_file_tips() && ui.get_rows().row_count() == 0);
        ui.set_search_hints(true);
        assert_eq!(ui.get_desired(), 426.);
        // The empty body is informational. Settings remain in the toolbar.
        click_at(&ui, 580., 125.);
        check_file_tips(&ui);
        ui.invoke_command("search-more".into());
        ui.invoke_action("choose".into(), "1".into());
        assert!(ui.get_settings() && ui.get_category() == 3);
        assert_eq!(ui.get_detail_title(), "文件搜索");
        press(&ui, Key::Escape);
        assert!(ui.get_settings() && ui.get_detail_title().is_empty());
        press(&ui, Key::Escape);
        assert!(ui.get_file_mode() && ui.get_blank());
        compose(&ui, "/", true);
        assert!(ui.get_blank() && !ui.get_folders());
        compose(&ui, "／", true);
        assert!(ui.get_blank() && ui.get_folders());
        compose(&ui, "项目/设计", true);
        assert_eq!(ui.get_query(), "项目/设计");
        assert!(ui.invoke_keyboard("s".into(), true, true, false, false));
        assert!(ui.get_settings() && ui.get_category() == 3);
        assert_eq!(ui.get_detail_title(), "文件搜索");
        press(&ui, Key::Escape);
        assert!(ui.get_settings() && ui.get_detail_title().is_empty());
        press(&ui, Key::Escape);
        assert!(ui.get_file_mode() && ui.get_folders());
        assert_eq!(ui.get_query(), "项目/设计");
        ui.invoke_command("clear".into());
        assert!(ui.get_blank() && ui.get_folders());
        press(&ui, Key::Backspace);
        assert!(ui.get_file_mode() && ui.get_folders());
        compose(&ui, "  ／/设计", true);
        assert!(ui.get_folders() && ui.get_file_mode());
        assert_eq!(ui.get_query(), "设计");
        ui.invoke_command("clear".into());
        press(&ui, Key::Tab);
        assert_eq!(ui.global::<Translation>().get_status(), "empty");
        press(&ui, Key::Tab);
        assert!(ui.get_chatting() && ui.get_blank());
        press(&ui, Key::Escape);
        press(&ui, Key::F1);
        press(&ui, Key::Tab);
        assert_eq!(ui.get_selected(), -2);
        press(&ui, Key::Tab);
        assert_eq!(ui.get_selected(), -3);
        compose(&ui, "呼出或收起", true);
        assert_eq!(ui.get_options().row_count(), 1);
        press(&ui, Key::Return);
        assert_eq!(ui.get_selected(), 0);
        press(&ui, Key::F2);
        assert!(ui.get_inspection().contains("呼出或收起"));
        press(&ui, Key::Escape);
        assert!(ui.get_inspection().is_empty() && !ui.get_query().is_empty());
        press(&ui, Key::Escape);
        assert!(ui.get_settings() && ui.get_query().is_empty());
        press(&ui, Key::Escape);
        assert!(ui.get_home());
        press(&ui, Key::F6);
        press(&ui, Key::RightArrow);
        press(&ui, Key::RightArrow);
        assert_eq!(ui.get_tool_focus(), 2);
        assert!(ui.get_home());
        press(&ui, Key::Return);
        assert!(ui.get_translating());
        press(&ui, Key::Escape);
        compose(&ui, "  ＃Light", true);
        assert_eq!(ui.get_query(), "Light");
        assert_eq!(ui.global::<Translation>().get_status(), "wait");
        ctl.fixture_dictionary(&root)?;
        let tr = ui.global::<Translation>();
        press(&ui, Key::Return);
        press(&ui, Key::Return);
        assert_eq!(tr.get_status(), "running");
        let start = std::time::Instant::now();
        while tr.get_status() == "running" {
            ui.invoke_command("receive".into());
            assert!(start.elapsed() < std::time::Duration::from_secs(3));
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(tr.get_status(), "ready");
        assert_eq!(ctl.take_copies(), ["光"]);
        tr.invoke_request("provider".into(), "0".into());
        assert_eq!(tr.get_result(), "光");
        // A new default takes effect only at the next fresh translation.
        ui.invoke_select_text(5, 1);
        press(&ui, Key::F1);
        ui.invoke_action("option".into(), "dark".into());
        edit_options(&ui, "translation", &["provider-3"]);
        press(&ui, Key::F1);
        assert!(ui.get_translating() && tr.get_status() == "ready");
        assert_eq!(tr.get_provider(), 0);
        assert_eq!(tr.get_result(), "光");
        assert_eq!((ui.get_anchor(), ui.get_cursor()), (5, 1));
        assert!(ctl.take_copies().is_empty());
        press(&ui, Key::F1);
        ui.invoke_action("option".into(), "dark".into());
        edit_options(&ui, "translation", &["provider-1"]);
        press(&ui, Key::Escape);
        tr.invoke_request("reverse".into(), "".into());
        assert!(tr.get_chinese() && tr.get_manual());
        press(&ui, Key::F1);
        press(&ui, Key::Escape);
        assert!(tr.get_chinese() && tr.get_manual());
        assert!(ctl.take_copies().is_empty());
        ui.set_query("apple".into());
        ui.invoke_command("edit".into());
        assert!(!tr.get_chinese() && !tr.get_manual());
        ui.set_query("Light".into());
        ui.invoke_command("edit".into());
        press(&ui, Key::Return);
        ui.invoke_select_text(5, 1);
        press(&ui, Key::Tab);
        ui.invoke_command("receive".into());
        assert!(ctl.take_copies().is_empty());
        assert!(ui.get_chatting());
        assert_eq!((ui.get_anchor(), ui.get_cursor()), (5, 1));
        assert!(ui.global::<Chat>().get_messages().row_count() == 0);
        press(&ui, Key::Tab);
        assert_eq!(ui.get_mode(), "apps");
        assert_eq!(ui.get_query(), "Light");
        assert_eq!((ui.get_anchor(), ui.get_cursor()), (5, 1));
        assert_eq!(ui.global::<Chat>().get_messages().row_count(), 0);
        press(&ui, Key::Tab);
        assert!(ui.get_file_mode());
        press(&ui, Key::Tab);
        assert!(ui.get_translating());
        press(&ui, Key::DownArrow);
        assert_eq!(ui.global::<Translation>().get_status(), "setup");
        assert_eq!(ui.global::<Translation>().get_result(), "");
        assert_eq!(ui.get_connection(), "");
        press(&ui, Key::Tab);
        assert!(ui.get_chatting());
        press(&ui, Key::Escape);
        assert!(ui.get_home());
        ui.invoke_command("chat".into());
        assert_eq!(ui.get_query(), "Light");
        assert_eq!((ui.get_anchor(), ui.get_cursor()), (5, 1));
        ui.global::<Chat>().invoke_request("send".into());
        assert_eq!(ui.get_connection(), "model");
        assert_eq!(ui.get_desired(), 426.);
        assert_eq!(ui.get_services().row_count(), 2);
        assert_eq!(ui.get_services().row_data(0).unwrap(), "DeepSeek");
        assert_eq!(ui.get_model_name(), "deepseek-flash");
        // Simulate an existing conversation without credentials or remote calls.
        // A changed model must not reach validation on the first confirmation.
        let chat = ui.global::<Chat>();
        ctl.fixture_conversation(&ui);
        press(&ui, Key::Return);
        assert!(ui.get_config_error().is_empty());
        press(&ui, Key::Escape);
        assert_eq!(ui.get_connection(), "model");
        press(&ui, Key::Return);
        assert!(ui.get_config_error().is_empty());
        press(&ui, Key::Return);
        assert!(ui.get_config_error().contains("API Key"));
        assert_eq!(chat.get_messages().row_count(), 2);
        ui.invoke_pick_service(1);
        assert_eq!(ui.get_url(), "https://api.xiaomimimo.com/v1");
        assert_eq!(ui.get_model_name(), "mimo-v2.6-flash");
        ui.invoke_save_service(
            "http://not-local.invalid".into(),
            "demo".into(),
            "".into(),
            false,
        );
        assert!(!ui.get_config_error().is_empty());
        assert_eq!(ui.get_connection(), "model");
        press(&ui, Key::Escape);
        assert!(ui.get_settings() && ui.get_connection().is_empty());
        language_cases::verify_prompts(&ui);
        press(&ui, Key::Escape);
        assert!(ui.get_chatting());
        assert_eq!(ui.get_query(), "Light");
        assert_eq!(chat.get_messages().row_count(), 2);
        // Test credentials live only in the test thread's in-memory store.
        chat.invoke_request("setup".into());
        let preset = (ui.get_url(), ui.get_model_name());
        compose(&ui, "sample-test-value", true);
        assert!(
            ui.get_query().is_empty(),
            "service field lost focus to settings"
        );
        press(&ui, Key::Return);
        assert_eq!(ui.get_connection(), "model");
        assert_eq!(chat.get_messages().row_count(), 2);
        assert!(!platform::model::has_key(&preset.0, &preset.1)?);
        // A short dismissal preserves the form but never authorizes a later
        // Enter to clear the conversation without a new confirmation.
        ctl.dismiss_fixture(&ui, Duration::from_secs(1));
        ui.invoke_command("show".into());
        press(&ui, Key::Return);
        assert_eq!(ui.get_connection(), "model");
        assert_eq!(chat.get_messages().row_count(), 2);
        assert!(!platform::model::has_key(&preset.0, &preset.1)?);
        press(&ui, Key::Return);
        assert_eq!(ui.get_connection(), "");
        assert_eq!(chat.get_messages().row_count(), 0);
        assert!(platform::model::has_key(&preset.0, &preset.1)?);
        press(&ui, Key::Escape);
        assert_eq!(ui.get_query(), "Light");
        assert_eq!((ui.get_anchor(), ui.get_cursor()), (5, 1));
        chat.invoke_request("setup".into());
        assert!(ui.get_saved_key() && !ui.get_service_verified());
        ui.invoke_pick_service(1);
        assert!(!ui.get_saved_key());
        ui.invoke_pick_service(0);
        ui.invoke_save_service(preset.0.clone(), preset.1.clone(), "".into(), true);
        assert!(!platform::model::has_key(&preset.0, &preset.1)?);
        press(&ui, Key::Escape);
        assert!(ui.get_chatting());
        assert_eq!(ui.get_query(), "Light");
        ui.global::<Chat>().invoke_request("new".into());
        assert!(ui.get_query().is_empty());
        press(&ui, Key::Escape);
        let multiline = format!("标题\n{}\n末尾", "长段".repeat(1000));
        compose(&ui, &format!("@{multiline}"), true);
        assert_eq!(ui.get_query().as_str(), multiline);
        assert!(ui.get_has_lines());
        ui.global::<Chat>().invoke_request("new".into());
        press(&ui, Key::Escape);
        compose(&ui, "@#hello", true);
        assert_eq!(ui.get_query(), "#hello");
        assert!(ui.get_chatting());
        press(&ui, Key::Backspace);
        assert_eq!(ui.get_query(), "#hell");
        assert!(ui.get_chatting());
        ui.invoke_command("apps".into());
        assert_eq!(ui.get_query(), "#hell");
        assert!(!ui.get_chatting() && !ui.get_translating());
        ui.invoke_command("clear".into());
        press(&ui, Key::F1);
        edit_options(&ui, "chat", &["chat"]);
        edit_options(&ui, "translation", &["detail", "local"]);
        press(&ui, Key::Escape);
        assert_eq!(ui.get_modes().row_count(), 2);
        press(&ui, Key::Tab);
        assert!(ui.get_file_mode());
        press(&ui, Key::Tab);
        assert!(ui.get_home());
        compose(&ui, "View", true);
        assert!(ui.invoke_keyboard(
            char::from(Key::Return).to_string().into(),
            true,
            false,
            false,
            false
        ));
        assert_ne!(ui.get_status(), "正在打开…");
        assert!(ui.get_file_mode() && ui.get_query() == "View");
        press(&ui, Key::Escape);
        ui.invoke_command("clear".into());
        press(&ui, Key::F1);
        ui.invoke_action("option".into(), "cloud-config".into());
        assert_eq!(ui.get_services().row_count(), 4);
        ui.invoke_pick_service(3);
        assert_eq!(ui.get_url(), "translation.googleapis.com");
        assert!(ui.get_needs_key() && !ui.get_saved_key());
        ui.invoke_save_service(ui.get_url(), "".into(), "".into(), false);
        assert!(ui.get_config_error().contains("Google Cloud"));
        ui.invoke_pick_service(0);
        assert_eq!(ui.get_url(), "edge.microsoft.com");
        ui.invoke_pick_service(1);
        assert_eq!(ui.get_url(), "translate.googleapis.com");
        assert!(!ui.get_needs_key());
        ui.invoke_pick_service(2);
        assert!(ui.get_needs_key());
        ui.invoke_save_service(ui.get_url(), "invalid".into(), "".into(), false);
        assert!(!ui.get_config_error().is_empty());
        ui.invoke_pick_service(0);
        ui.invoke_save_service(ui.get_url(), "".into(), "".into(), false);
        assert_eq!(ui.get_connection(), "");
        ui.invoke_action("category".into(), "3".into());
        ui.invoke_action("option".into(), "detail-translation".into());
        assert!(
            !ui.get_detail_rows()
                .iter()
                .find(|r| r.id == "cloud")
                .unwrap()
                .checked
        );
        press(&ui, Key::Escape);
        ui.invoke_command("back".into());
        assert_eq!(ui.get_modes().row_count(), 2);
        press(&ui, Key::F1);
        edit_options(&ui, "translation", &["cloud"]);
        ui.invoke_command("back".into());
        compose(&ui, "View", true);
        assert!(ui.invoke_keyboard(
            char::from(Key::Return).to_string().into(),
            true,
            true,
            false,
            false
        ));
        assert!(ui.get_translating());
        assert_eq!(ui.global::<Translation>().get_status(), "manual");
        assert!(ui.global::<Translation>().get_hint().contains("微软"));
        tr.set_result("测试".into());
        tr.set_status("ready".into());
        tr.invoke_request("provider".into(), "0".into());
        assert_eq!(tr.get_result(), "测试");
        assert_eq!(tr.get_status(), "ready");
        // Inserting another provider changes the index, never the method.
        press(&ui, Key::F1);
        edit_options(&ui, "translation", &["local"]);
        press(&ui, Key::Escape);
        assert_eq!(tr.get_provider(), 1);
        assert_eq!(tr.get_result(), "测试");
        press(&ui, Key::F1);
        ui.invoke_action("option".into(), "cloud-config".into());
        ui.invoke_pick_service(1);
        ui.invoke_save_service(ui.get_url(), "".into(), "".into(), false);
        press(&ui, Key::Escape);
        assert_eq!(tr.get_result(), "");
        assert_eq!(tr.get_status(), "manual");
        assert!(tr.get_hint().contains("谷歌"));
        press(&ui, Key::F1);
        edit_options(&ui, "translation", &["cloud"]);
        press(&ui, Key::Escape);
        assert_eq!(tr.get_provider(), 0);
        assert_eq!(tr.get_status(), "wait");
        press(&ui, Key::F1);
        edit_options(&ui, "translation", &["local"]);
        press(&ui, Key::Escape);
        assert!(ui.get_home() && ui.get_query().is_empty());
        compose(&ui, "@draft", true);
        assert_eq!(ui.get_query(), "@draft");
        ui.invoke_command("clear".into());
        press(&ui, Key::F1);
        edit_options(&ui, "chat", &["chat"]);
        edit_options(&ui, "translation", &["detail", "local"]);
        press(&ui, Key::Escape);
        assert_eq!(ui.window().position(), origin);
        compose(&ui, "设计", true);
        ui.invoke_select_text(6, 3);
        press(&ui, Key::Tab);
        assert!(ui.get_file_mode() && !ui.get_folders());
        assert_eq!((ui.get_anchor(), ui.get_cursor()), (6, 3));
        press(&ui, Key::Backspace);
        assert!(ui.get_file_mode());
        assert_eq!(ui.get_query().as_str(), "设");
        assert!(!ui.invoke_keyboard(
            char::from(Key::Backspace).to_string().into(),
            false,
            false,
            false,
            true
        ));
        press(&ui, Key::Backspace);
        assert!(ui.get_file_mode() && ui.get_query().is_empty());
        check_file_tips(&ui);
        ui.invoke_command("clear".into());
        compose(&ui, "//设计", true);
        assert!(ui.get_file_mode() && ui.get_folders());
        assert_eq!(ui.get_query().as_str(), "设计");
        press(&ui, Key::Escape);
        assert!(ui.get_file_mode() && !ui.get_folders() && ui.get_query() == "设计");
        ui.invoke_command("folders".into());
        press(&ui, Key::F1);
        ui.invoke_action("category".into(), "3".into());
        assert_eq!(ui.get_category(), 3);
        press(&ui, Key::Escape);
        assert!(ui.get_file_mode() && ui.get_folders());
        press(&ui, Key::F1);
        ui.invoke_action("category".into(), "3".into());
        edit_options(&ui, "files", &["files"]);
        press(&ui, Key::Escape);
        assert!(ui.get_collapsed());
        press(&ui, Key::Tab);
        assert!(ui.get_home() && !ui.get_collapsed());
        press(&ui, Key::Tab);
        assert!(!ui.get_file_mode() && !ui.get_files_enabled() && ui.get_translating());
        press(&ui, Key::Escape);
        ui.invoke_command("clear".into());
        compose(&ui, "/abc", true);
        assert_eq!(ui.get_query().as_str(), "/abc");
        ui.invoke_command("clear".into());
        press(&ui, Key::F1);
        edit_options(&ui, "files", &["files"]);
        press(&ui, Key::Escape);
        assert!(ui.get_files_enabled());
        ctl.fixture(&ui, vec![]);
        assert!(ui.get_starter() && ui.get_rows().row_count() == 0);
        ctl.fixture(&ui, fixture());
        assert_eq!(ui.get_selected(), -1);
        compose(&ui, "View", true);
        press(&ui, Key::DownArrow);
        let selected = ui.get_rows().row_data(1).unwrap().id;
        let mut expanded = fixture();
        for n in 24..39 {
            expanded.push(AppEntry {
                id: format!("package-{n}"),
                name: format!("View 00 {n}"),
                kind: AppKind::Packaged,
                source: String::new(),
            });
        }
        ctl.fixture(&ui, expanded);
        assert!(ui.get_scroll() < 0.);
        assert_eq!(
            ui.get_rows()
                .row_data(ui.get_selected() as usize)
                .unwrap()
                .id,
            selected
        );
        ui.invoke_command("clear".into());
        ctl.fixture(&ui, fixture());
        // Reading a later list row must not change the user's keyboard selection.
        compose(&ui, "View", true);
        assert!(!ui.get_app_grid());
        platform::window::resize(&ui, ui.get_desired(), true);
        let scroll_down = || {
            ui.window().dispatch_event(WindowEvent::PointerScrolled {
                position: slint::LogicalPosition::new(632., 147.),
                delta_x: 0.,
                delta_y: -490.,
            });
            assert_eq!((ui.get_selected(), ui.get_scroll()), (0, -490.));
            assert_eq!((ui.get_result_first(), ui.get_result_count()), (9, 10));
        };
        scroll_down();
        press(&ui, Key::F1);
        press(&ui, Key::Escape);
        assert_eq!((ui.get_selected(), ui.get_scroll()), (0, -490.));
        ui.invoke_command("clear".into());
        // Refreshing a short result list leaves the viewport unchanged.
        let rows = fixture();
        ctl.fixture(&ui, rows[8..10].to_vec());
        compose(&ui, "View", true);
        assert_eq!(ui.get_rows().row_count(), 2);
        platform::window::resize(&ui, ui.get_desired(), true);
        ctl.fixture(&ui, rows[3..10].to_vec());
        assert_eq!(ui.get_selected(), 5);
        assert_eq!(ui.get_scroll(), 0.);
        ui.invoke_command("clear".into());
        ctl.fixture(&ui, fixture());
        compose(&ui, "sheji", false);
        assert!(ui.get_composing());
        assert!(ui.get_query().is_empty());
        press(&ui, Key::Tab);
        press(&ui, Key::Return);
        assert!(!ui.get_settings() && ui.get_home());
        assert_ne!(ui.get_status().as_str(), "正在打开…");
        compose(&ui, "设计", true);
        assert_eq!(ui.get_query().as_str(), "设计");
        assert_eq!(ui.get_rows().row_count(), 2);
        assert_eq!(ui.get_rows().row_data(0).unwrap().id.as_str(), "sample-0");
        press(&ui, Key::F2);
        assert!(ui.get_inspection().contains(r"C:\sample\folder-0\test.lnk"));
        press(&ui, Key::Escape);
        press(&ui, Key::DownArrow);
        assert_eq!(ui.get_selected(), 1);
        ui.invoke_select_text(6, 3);
        press(&ui, Key::F1);
        assert_eq!(ui.get_desired(), 426.);
        ui.invoke_action("category".into(), "1".into());
        assert_eq!(ui.get_desired(), 426.);
        press(&ui, Key::Escape);
        assert_eq!(ui.get_query().as_str(), "设计");
        assert_eq!((ui.get_anchor(), ui.get_cursor()), (6, 3));
        assert_eq!(
            ui.get_selected(),
            1,
            "F1 must preserve the selected identity"
        );
        let mut reduced = fixture();
        reduced.retain(|item| item.id != "sample-1");
        ctl.fixture(&ui, reduced.clone());
        ctl.fixture(&ui, reduced);
        assert_eq!(ui.get_selected(), -1);
        press(&ui, Key::Return);
        assert_ne!(ui.get_status().as_str(), "正在打开…");
        press(&ui, Key::DownArrow);
        assert_eq!(ui.get_selected(), 0);
        ctl.fixture(&ui, fixture());
        let id = ui.get_rows().row_data(0).unwrap().id;
        click_at(&ui, 576., 120.);
        assert!(ui.get_rows().row_data(0).unwrap().favorite);
        ui.invoke_action("menu".into(), id.clone());
        assert_eq!(ui.get_actions().row_data(0).unwrap().id, "open");
        assert_eq!(ui.get_actions().row_data(0).unwrap().label, "打开窗口");
        let again = ui.get_actions().row_data(1).unwrap();
        assert_eq!(again.id, "launch-app");
        assert_eq!(again.label, "启动应用");
        assert_eq!(ui.get_actions().row_data(2).unwrap().id, "star");
        press(&ui, Key::Escape);
        assert!(ui.get_menu().is_empty());
        assert_eq!(ui.get_query().as_str(), "设计");
        click_at(&ui, 576., 120.);
        assert!(!ui.get_rows().row_data(0).unwrap().favorite);
        ctl.finish_fixture_action(&ui, &id, false, false);
        assert_eq!(ui.get_query().as_str(), "设计");
        ctl.finish_fixture_action(&ui, "sample-1", true, true);
        assert!(ui.window().is_visible());
        assert_eq!(ui.get_query().as_str(), "设计");
        ui.invoke_command("clear".into());
        compose(&ui, "wx", true);
        assert_eq!(ui.get_rows().row_count(), 1);
        ui.invoke_action("star".into(), "sample-2".into());
        press(&ui, Key::F1);
        edit_options(&ui, "apps", &["pinyin"]);
        press(&ui, Key::Escape);
        assert_eq!(ui.get_rows().row_count(), 0);
        assert_eq!(ui.get_selected(), -1);
        ui.invoke_command("clear".into());
        assert!(ui.get_home());
        assert_eq!(ui.get_rows().row_data(0).unwrap().id.as_str(), "sample-1");
        assert_eq!(ui.get_result_first(), 0);
        assert_eq!(ui.get_result_count() as usize, ui.get_rows().row_count());
        assert_eq!(ui.window().position(), origin);
        ui.invoke_command("favorites".into());
        ui.invoke_command("add-favorite".into());
        assert!(ui.get_adding());
        assert!(!ui.get_rows().iter().any(|r| r.id == "sample-2"));
        let added = ui.get_rows().row_data(0).unwrap().id;
        press(&ui, Key::Return);
        assert!(ui.get_managing());
        assert_eq!(ui.get_rows().row_count(), 2);
        assert_ne!(ui.get_status().as_str(), "正在打开…");
        ui.invoke_command("add-favorite".into());
        press(&ui, Key::Escape);
        assert!(ui.get_managing());
        assert_eq!(ui.get_rows().row_count(), 2);
        verify_folder_favorites(&ui, &reports);
        for i in 10..17 {
            ui.invoke_command("add-favorite".into());
            ui.invoke_action("open".into(), format!("sample-{i}").into());
        }
        assert_eq!(ui.get_rows().row_count(), 9);
        let mut fewer = fixture();
        fewer.retain(|e| e.id != "sample-16");
        ctl.fixture(&ui, fewer);
        assert!(
            ui.get_rows()
                .iter()
                .any(|r| r.missing && r.id == "sample-16")
        );
        for i in 10..17 {
            ui.invoke_action("star".into(), format!("sample-{i}").into());
        }
        ui.invoke_action("star".into(), added);
        press(&ui, Key::Escape);
        assert!(ui.get_home());
        press(&ui, Key::Tab);
        assert!(ui.get_file_mode());
        assert!(!ui.global::<Preview>().get_enabled());
        press(&ui, Key::F1);
        compose(&ui, "文件预览", true);
        assert!(
            ui.get_options()
                .iter()
                .any(|r| r.id == "page-files" && r.path == "模式与工具")
        );
        // Force an actual write failure in the isolated profile. Retrying may
        // persist only the current intent and must never enable file search.
        let blocker = root.join("preview.json");
        fs::create_dir(&blocker)?;
        edit_options(&ui, "files", &["preview"]);
        assert!(ui.global::<Preview>().get_enabled());
        let wait_for_retry = |expected: bool| {
            for _ in 0..300 {
                ui.invoke_command("receive".into());
                if ui
                    .get_options()
                    .iter()
                    .any(|option| option.id == "retry-save")
                    == expected
                {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("save acknowledgement did not update retry row");
        };
        wait_for_retry(true);
        assert_eq!(ui.get_query(), "文件预览");
        assert_eq!(ui.get_options().row_data(0).unwrap().id, "retry-save");
        fs::remove_dir(&blocker)?;
        ui.invoke_action("option".into(), "retry-save".into());
        wait_for_retry(false);
        assert!(store.preview()?);
        press(&ui, Key::Escape);
        assert!(ui.get_settings() && ui.get_query().is_empty());
        press(&ui, Key::Escape);
        assert!(ui.get_file_mode() && !ui.global::<Preview>().get_expanded());
        let wait_reports = || {
            for _ in 0..400 {
                ui.invoke_command("receive".into());
                if !ui.get_busy() && ui.get_rows().row_count() == 24 {
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("file fixture failed to load: {}", ui.get_empty());
        };
        compose(&ui, "report", true);
        wait_reports();
        // Selection leaves literal spaces to the editor, including key repeats.
        let space = |repeat| ui.invoke_keyboard(" ".into(), false, false, false, repeat);
        let preview = ui.global::<Preview>();
        assert!(!space(false));
        press(&ui, Key::DownArrow);
        assert!(!space(false) && !space(true) && !space(false));
        assert!(!preview.get_expanded());
        ui.invoke_command("preview".into());
        assert!(preview.get_expanded());
        press(&ui, Key::DownArrow);
        assert!(!preview.get_expanded() && ui.get_selected() == 2);
        press(&ui, Key::DownArrow);
        ui.invoke_command("preview".into());
        assert!(preview.get_expanded());
        assert_eq!(preview.get_item(), ui.get_rows().row_data(3).unwrap().id);
        assert!(ui.invoke_keyboard(Key::Return.into(), true, true, false, false));
        assert!(ui.get_translating() && ui.get_query() == "report");
        press(&ui, Key::Escape);
        wait_reports();
        assert!(ui.get_file_mode() && ui.get_selected() == 3);
        assert!(!space(false) && preview.get_expanded());
        press(&ui, Key::Escape);
        assert!(!preview.get_expanded() && ui.get_file_mode());
        press(&ui, Key::Escape);
        assert!(ui.get_selected() == 3 && ui.get_query() == "report");
        assert!(!space(false));
        platform::window::resize(&ui, ui.get_desired(), true);
        let point_at = |row: i32| {
            let y = ui.get_body_top()
                + ui.get_result_top()
                + (row as f32 + 0.5) * ui.get_result_stride();
            ui.window().dispatch_event(WindowEvent::PointerMoved {
                position: slint::LogicalPosition::new(130., y),
            });
        };
        press(&ui, Key::F6);
        point_at(3);
        assert_eq!((ui.get_selected(), ui.get_tool_focus()), (3, -1));
        press(&ui, Key::DownArrow);
        point_at(3);
        assert_eq!(
            ui.get_selected(),
            4,
            "stationary pointer stole keyboard selection"
        );
        for row in [5, 2, 1, 0] {
            point_at(row);
            assert_eq!(ui.get_selected(), row);
            assert!(!ui.get_keyboard_selection());
        }
        ui.invoke_select_text(1, 1);
        press(&ui, Key::RightArrow);
        assert!(!ui.global::<Preview>().get_expanded());
        ui.invoke_select_text(0, 6);
        press(&ui, Key::RightArrow);
        assert!(!ui.global::<Preview>().get_expanded());
        ui.invoke_select_text(6, 6);
        press(&ui, Key::RightArrow);
        assert!(ui.global::<Preview>().get_expanded());
        point_at(2);
        assert_eq!(
            ui.get_selected(),
            0,
            "preview must follow explicit selection"
        );
        let double_height = ui.get_file_row_height();
        for compact in [true, false] {
            press(&ui, Key::F1);
            edit_options(&ui, "files", &["file-rows"]);
            press(&ui, Key::Escape);
            wait_reports();
            assert_eq!(ui.get_compact_files(), compact);
            assert_eq!(ui.get_file_row_height() < double_height, compact);
            assert_eq!(ui.get_query(), "report");
            assert!(ui.global::<Preview>().get_expanded());
        }
        press(&ui, Key::Escape);
        assert!(!ui.global::<Preview>().get_expanded());
        platform::window::resize(&ui, ui.get_desired(), true);
        scroll_down();
        press(&ui, Key::F1);
        press(&ui, Key::Escape);
        wait_reports();
        assert_eq!((ui.get_selected(), ui.get_scroll()), (0, -490.));
        ui.invoke_command("preview".into());
        assert!(ui.global::<Preview>().get_expanded());
        let first = ui.get_rows().row_data(0).unwrap().id;
        let resume = |age: u64| {
            ctl.dismiss_fixture(&ui, Duration::from_secs(age));
            let start = std::time::Instant::now();
            ui.invoke_command("show".into());
            println!(
                "Launcher recall after {age}s (simulated): {:?}",
                start.elapsed()
            );
            assert!(ui.window().is_visible());
        };
        resume(1);
        // Dismiss a second time before the worker can deliver any results.
        assert_eq!(ui.get_selected(), -1);
        resume(1);
        wait_reports();
        assert_eq!(ui.get_rows().row_data(0).unwrap().id, first);
        assert_eq!(ui.get_scroll(), -490.);
        assert!(ui.global::<Preview>().get_expanded());
        ui.invoke_command("clear".into());
        check_file_tips(&ui);
        compose(&ui, "report", true);
        assert!(!ui.get_file_tips());
        ui.invoke_select_text(0, 6);
        compose(&ui, " \u{3000} ", true);
        check_file_tips(&ui);
        press(&ui, Key::F5);
        for key in [Key::DownArrow, Key::Return, Key::RightArrow] {
            ui.invoke_command("receive".into());
            press(&ui, key);
            check_file_tips(&ui);
        }
        ui.invoke_command("clear".into());
        compose(&ui, "report", true);
        wait_reports();
        assert_eq!(ui.get_selected(), 0);
        press(&ui, Key::F6);
        ui.invoke_command("search-type".into());
        assert_eq!(ui.get_tool_focus(), -1);
        assert_eq!(ui.get_actions().row_count(), 7);
        ui.invoke_action("choose".into(), "2".into());
        ui.invoke_command("files".into());
        assert_eq!(ui.get_file_scope(), "PDF");
        ui.invoke_command("clear".into());
        press(&ui, Key::Backspace);
        assert!(ui.get_file_mode() && ui.get_query().is_empty());
        assert_eq!(ui.get_file_scope(), "PDF");
        check_file_tips(&ui);
        press(&ui, Key::Escape);
        assert!(ui.get_file_mode());
        assert_eq!(ui.get_file_scope(), "文件与文件夹");
        compose(&ui, "never carry this", true);
        press(&ui, Key::F1);
        edit_options(&ui, "files", &["files"]);
        edit_options(&ui, "files", &["files"]);
        press(&ui, Key::Escape);
        assert!(ui.get_home() && ui.get_query().is_empty());
        compose(&ui, "View", true);
        press(&ui, Key::DownArrow);
        ui.invoke_select_text(4, 1);
        resume(29);
        assert_eq!(ui.get_query(), "View");
        assert_eq!(
            (ui.get_anchor(), ui.get_cursor(), ui.get_selected()),
            (4, 1, 1)
        );
        press(&ui, Key::F1);
        compose(&ui, "快捷键", true);
        resume(1);
        assert!(ui.get_settings());
        assert_eq!(ui.get_query(), "快捷键");
        press(&ui, Key::Escape);
        press(&ui, Key::Escape);
        assert_eq!(ui.get_query(), "View");
        assert!(ui.get_translate_visible());
        click_at(&ui, 527., 30.); // Translation icon, inside the shared button.
        assert!(ui.get_translating() && !ui.get_translate_visible());
        assert_eq!(ui.get_query(), "View");
        let tr = ui.global::<Translation>();
        tr.set_result("示例释义".into());
        tr.set_status("ready".into());
        resume(1);
        assert!(ui.get_translating() && tr.get_result() == "示例释义");
        ui.invoke_command("chat".into());
        resume(1);
        assert!(ui.get_chatting() && ui.get_query() == "View");
        press(&ui, Key::F1);
        resume(30);
        assert!(ui.get_home() && ui.get_query().is_empty());
        assert!(!ui.get_translate_visible());
        ui.invoke_command("chat".into());
        assert!(ui.get_query().is_empty());
        ui.invoke_command("apps".into());
        compose(&ui, "View", true);
        ctl.finish_fixture_action(&ui, "sample-1", true, false);
        assert!(!ui.window().is_visible());
        ui.invoke_command("show".into());
        assert!(ui.get_home() && ui.get_query().is_empty());
        // A drag is transient, including DPI updates and a missed pointer-up.
        ctl.fixture_drag(&ui, (0.3, 0.7));
        ui.invoke_command("drag-end".into());
        let dragged = ui.window().position();
        ui.invoke_command("scale".into());
        assert_eq!(ui.window().position(), dragged);
        press(&ui, Key::F1);
        press(&ui, Key::Escape);
        assert_eq!(ui.window().position(), dragged);
        resume(1);
        assert_eq!(ui.window().position(), origin);
        ctl.fixture_drag(&ui, (0.2, 0.25));
        resume(1);
        assert_eq!(ui.window().position(), origin);
        // A recall can interrupt a running height animation. Never replay it
        // after the saved page is restored, or after its 30-second expiry.
        ui.set_reduced(false);
        compose(&ui, "View", true);
        let _ = ui.get_drawn();
        resume(1);
        assert_eq!(ui.get_query(), "View");
        assert_eq!(ui.get_drawn(), ui.get_desired());
        resume(31);
        assert!(ui.get_collapsed() && ui.get_query().is_empty());
        assert_eq!(ui.get_drawn(), ui.get_desired());
        ctl.fixture_embedded_settings(false);
        compose(&ui, "View", true);
        press(&ui, Key::F1);
        let workspace = ctl.fixture_workspace();
        assert!(!ui.window().is_visible() && workspace.window().is_visible());
        workspace.invoke_action("@page4".into());
        assert!(workspace.get_show_index());
        #[cfg(windows)]
        if platform::files::service_preview() {
            // Changing the preference alone must never launch the installer.
            use storage::IndexEngine::*;
            let before = ui.get_query();
            for expected in [Standard, Fast, Auto] {
                workspace.invoke_action("index-engine".into());
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                while store.load()?.0.files.engine != expected {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "index setting was not persisted"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                assert_eq!(ui.get_query(), before);
            }
        }
        workspace.invoke_action("files/all-local".into());
        assert!(workspace.get_dirty());
        workspace.invoke_action("@discard".into());
        assert!(!workspace.get_dirty());
        workspace.set_query("自动索引".into());
        workspace.invoke_action("@filter".into());
        assert_eq!(workspace.get_groups().row_count(), 1);
        workspace.invoke_action("@page4".into());
        if !workspace.get_listed() {
            workspace.invoke_action("page-files".into());
        }
        assert!(!ui.get_auto_index());
        workspace.invoke_action("auto-index".into());
        assert!(ctl.fixture_index() && ui.get_auto_index());
        ui.invoke_command("toggle-auto-index".into());
        assert!(!ctl.fixture_index() && !ui.get_auto_index());
        assert!(workspace.window().is_visible());
        ui.invoke_command("toggle-auto-index".into());
        assert!(ctl.fixture_index() && ui.get_auto_index());
        workspace.invoke_action("auto-index".into());
        assert!(!ctl.fixture_index() && !ui.get_auto_index());
        workspace.invoke_action("@close".into());
        assert!(!workspace.window().is_visible() && ui.window().is_visible());
        assert_eq!(ui.get_drawn(), ui.get_desired());
        assert_eq!(ui.get_query(), "View");
        verify_default_search(&ui, &ctl);
        ctl.fixture_drag(&ui, (0.7, 0.3));
        ctl.shutdown();
        assert!(store.preview()? && store.quick_restore()?);
        assert!(store.load_interaction()?.0.smart_search);
        let loaded = store.load()?.0;
        assert_eq!(loaded.position, (0.23, 0.55));
        assert_eq!(loaded.usage.recent, ["sample-1"]);
        assert_eq!(loaded.usage.favorites, ["sample-2"]);
        assert!(!loaded.search.pinyin);
        assert!(!loaded.tools.cloud);
        assert_eq!(loaded.tools.prompt(true), "先给结论");
        assert_eq!(
            loaded.tools.prompt(false),
            storage::Tools::default_prompt(false)
        );
        ui.hide()?;
        println!(
            "Slint: modes, draft, unconfigured service, composition, selection, search, settings, favorites, completion and recovery passed"
        );
    }
    assert_eq!(root.parent(), Some(temporary.as_path()));
    assert!(
        root.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("igo-check-")
    );
    fs::remove_dir_all(root)?;
    Ok(())
}
