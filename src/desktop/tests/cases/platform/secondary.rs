//! Passive, single-use Windows preview. No real profile, tray or hotkeys.
//! Never show an app on the primary display and move it afterwards.
use crate::{
    App, DeskWindow, Palette, ReminderSheet,
    platform::{note::Editor, window},
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::{
    ComponentHandle, PhysicalPosition, Timer, TimerMode,
    winit_030::winit::{
        dpi::PhysicalPosition as Position, platform::windows::WindowAttributesExtWindows,
    },
};
use std::{
    ptr::{null, null_mut},
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::RECT,
    Graphics::Gdi::*,
    UI::{HiDpi::*, WindowsAndMessaging::*},
};

#[derive(Clone, Copy)]
struct Screen {
    area: RECT,
    scale: f32,
}

impl Screen {
    fn secondary() -> Option<Self> {
        unsafe extern "system" fn visit(m: HMONITOR, _: HDC, _: *mut RECT, data: isize) -> i32 {
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let (mut x, mut y) = (0, 0);
            // SAFETY: EnumDisplayMonitors supplies a valid monitor for this callback.
            if unsafe { GetMonitorInfoW(m, &mut info) } == 0
                || info.dwFlags & MONITORINFOF_PRIMARY != 0
                || unsafe { GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut x, &mut y) } < 0
                || x == 0
            {
                return 1;
            }
            let area = info.rcWork;
            let scale = x as f32 / 96.;
            // Reserve the compositor's shadow and space for the test backdrop.
            if area.right - area.left >= (920. * scale).ceil() as i32
                && area.bottom - area.top >= (700. * scale).ceil() as i32
            {
                // SAFETY: data points to the local result for this synchronous enumeration.
                unsafe { *(data as *mut Option<Screen>) = Some(Screen { area, scale }) };
                return 0;
            }
            1
        }
        let mut found: Option<Self> = None;
        // SAFETY: no region filter. The callback does not retain the output pointer.
        unsafe { EnumDisplayMonitors(null_mut(), null(), Some(visit), (&raw mut found) as isize) };
        found
    }

    fn center(self, width: f32, height: f32) -> PhysicalPosition {
        let r = self.area;
        PhysicalPosition::new(
            r.left + (r.right - r.left - (width * self.scale).round() as i32) / 2,
            r.top + (r.bottom - r.top - (height * self.scale).round() as i32) / 2,
        )
    }
}

pub fn preview(scene: &str) -> Result<(), Box<dyn std::error::Error>> {
    let compare = scene.starts_with("compare-");
    let scene = scene.strip_prefix("compare-").unwrap_or(scene);
    let dark = scene.starts_with("dark-");
    let scene = scene.strip_prefix("dark-").unwrap_or(scene);
    let solid = scene == "solid" || scene.ends_with("-off");
    let scene = scene.strip_suffix("-off").unwrap_or(scene);
    let compact = matches!(scene, "pin" | "tab" | "paper" | "closed");
    let variant = scene;
    let selection = variant == "selection";
    let scene = match variant {
        "selection" => "translate",
        "layout" => "appearance",
        "engine" | "apps" | "files" | "translation" | "chat" => "features",
        "binding" | "prefix" | "conflict" => "keys",
        "cloud" | "model" | "baidu" => "services",
        "appmenu" | "tip" | "notice" => "app",
        "filemenu" | "preview" => "file",
        "foldermenu" | "rename" => "home",
        "new" | "reminder" | "alert" | "due" => "note",
        _ => scene,
    };
    let categories = ["settings", "appearance", "keys", "features", "services"];
    let category = categories.iter().position(|&name| name == scene);
    if compare && !compact {
        if category.is_none()
            && !matches!(scene, "home" | "app" | "file" | "translate" | "ai" | "note")
        {
            return Err("Unknown comparison scene".into());
        }
    } else if !matches!(
        scene,
        "quick-translation"
            | "quick-note"
            | "closed"
            | "expanded"
            | "pin"
            | "tab"
            | "reminder"
            | "paper"
            | "dual"
            | "solid"
    ) {
        return Err("Unknown secondary preview scene".into());
    }
    // Use physical desktop coordinates even when the secondary origin is negative.
    // SAFETY: this dedicated test process has not created any HWND yet.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let Some(screen) = Screen::secondary() else {
        println!("SKIP: no suitable secondary monitor");
        return Ok(());
    };
    let origin = screen.center(640., 426.);
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("skia-software".into())
        .with_winit_window_attributes_hook(move |a| {
            a.with_active(false)
                .with_skip_taskbar(true)
                .with_position(Position::new(origin.x, origin.y))
        })
        .select()?;
    let app = App::new()?;
    if matches!(scene, "quick-note" | "quick-translation") {
        return quick_input(app, origin, scene == "quick-translation");
    }
    app.global::<Palette>().set_dark(dark);
    let editor = std::rc::Rc::new(std::cell::RefCell::new(Editor::default()));
    let dual = scene == "dual";
    if dual && screen.area.right - screen.area.left < (1200. * screen.scale) as i32 {
        return Err("Secondary too narrow".into());
    }
    let paper = scene == "paper" || dual;
    let reminder = matches!(variant, "reminder" | "alert" | "new" | "due");
    let sheet = reminder.then(ReminderSheet::new).transpose()?;
    let desk = paper.then(DeskWindow::new).transpose()?;
    if let Some(view) = &desk {
        app.set_detached(true);
        view.global::<Palette>().set_dark(dark);
        if !dual {
            // Standalone paper has no visible launcher to resolve the material.
            app.set_frost_active(!solid);
        }
        view.global::<Palette>().set_frost(!solid);
        view.set_front(true);
        window::watch_desk(view.window());
        let mut pos = screen.center(336., 316.);
        if dual {
            pos.x += (380. * screen.scale) as i32;
        }
        view.window().set_position(pos);
        view.show()?;
    }
    if !paper || dual {
        app.set_home(!reminder && !dual);
        app.set_minimal(!reminder && !dual && scene != "solid" && scene != "expanded");
        app.set_noting(reminder || dual);
        app.set_note_reminded(reminder && variant != "new");
        app.set_reduced(true);
        app.set_heading("全部应用".into());
        app.set_empty("还没有收藏，点「添加」选择应用或文件夹".into());
        if matches!(scene, "pin" | "tab") {
            app.set_pin_tab(scene == "tab");
            app.set_pin_label("周六 16:30 出发，带上相机和三脚架".into());
        }
        if compare && compact {
            app.set_blank(true);
            app.set_media(crate::MediaInfo {
                active: true,
                playing: true,
                can_play: true,
                can_prev: true,
                can_next: true,
                title: "Afterglow".into(),
                artist: "Mira Lane".into(),
                ..Default::default()
            });
        }
        if compare && !compact {
            comparison(&app, scene, category, !solid);
            overlay(&app, variant);
            if variant == "selection" {
                let tr = app.global::<crate::Translation>();
                app.set_query("The meeting starts at ten tomorrow morning.".into());
                tr.set_provider(2);
                tr.set_count(0);
                tr.set_rows(Default::default());
                tr.set_phonetic("".into());
                tr.set_result("会议将于明天上午十点开始。".into());
                tr.set_detail("这里的 starts at 表示会议开始的具体时间。".into());
            }
        }
        let mut pos = origin;
        if dual {
            pos.x -= (220. * screen.scale) as i32;
        }
        app.window().set_position(pos);
        app.window()
            .set_size(slint::LogicalSize::new(640., app.get_desired()));
        app.show()?;
    }
    if let Some(view) = &sheet {
        view.global::<Palette>().set_dark(dark);
        view.set_existing(variant != "new");
        view.set_evening(true);
        view.set_alert(variant == "alert");
        view.set_due(variant == "due");
        view.set_excerpt("把评审稿发给小林".into());
        view.set_current(
            if variant == "due" {
                "原定 12月28日 14:27 · 从现在延后"
            } else {
                "原定 12月28日 14:27 · 从原定时间延后"
            }
            .into(),
        );
        view.set_deadline("2026-12-28 14:27".into());
        view.window().set_position(screen.center(300., 220.));
        // Open the popup after the launcher and its native editor have settled.
        // Otherwise Winit can put the launcher above the sheet on first paint.
        let parent = app.as_weak();
        let weak = view.as_weak();
        view.on_action(move |action| {
            if action == "frame"
                && let Some(view) = weak.upgrade()
            {
                view.global::<Palette>()
                    .set_frost(window::popup_frost(&view, !solid));
                window::round_sheet(&view);
                // Neither window receives activation. Keep the sheet above its
                // owner even when the compositor inserts the test background.
                if let Some(parent) = parent.upgrade()
                    && let Ok(outer) = parent.window().window_handle().window_handle()
                    && let Ok(inner) = view.window().window_handle().window_handle()
                    && let (RawWindowHandle::Win32(panel), RawWindowHandle::Win32(sheet)) =
                        (outer.as_raw(), inner.as_raw())
                {
                    // SAFETY: two live top-level windows of this preview thread.
                    unsafe {
                        let hwnd = sheet.hwnd.get() as _;
                        SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, panel.hwnd.get());
                        SetWindowPos(
                            hwnd,
                            HWND_TOPMOST,
                            0,
                            0,
                            0,
                            0,
                            SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOMOVE | SWP_NOOWNERZORDER,
                        );
                    }
                }
            }
        });
        window::watch_sheet(view);
        let weak = view.as_weak();
        Timer::single_shot(Duration::from_millis(520), move || {
            if let Some(view) = weak.upgrade() {
                view.show().expect("Preview reminder");
            }
        });
    }
    let panel = app.as_weak();
    let note = desk.as_ref().map(ComponentHandle::as_weak);
    // Slint creates the HWND on resume. Apply the actual native material and editor
    // after that first layout, without requesting foreground or keyboard focus.
    let setup = Timer::default();
    let control = editor.clone();
    setup.start(
        TimerMode::SingleShot,
        Duration::from_millis(200),
        move || {
            let Some(app) = panel.upgrade() else { return };
            let note = note.as_ref().and_then(slint::Weak::upgrade);
            if dual {
                window::resize(&app, app.get_desired(), true);
                window::apply_frost(&app, true);
            }
            let host = if let Some(view) = &note {
                view.window()
            } else {
                window::resize(&app, app.get_desired(), true);
                window::apply_frost(&app, !solid);
                app.window()
            };
            if selection {
                use slint::platform::{PointerEventButton, WindowEvent};
                let button = PointerEventButton::Left;
                let position = slint::LogicalPosition::new(68., 121.);
                host.dispatch_event(WindowEvent::PointerMoved { position });
                host.dispatch_event(WindowEvent::PointerPressed { position, button });
                let position = slint::LogicalPosition::new(179., 121.);
                host.dispatch_event(WindowEvent::PointerMoved { position });
                host.dispatch_event(WindowEvent::PointerReleased { position, button });
            }
            let pos = host.position();
            println!("Secondary window at {},{}", pos.x, pos.y);
            if paper || reminder || (compare && app.get_noting()) {
                let bounds = if let Some(view) = &note {
                    let size = host.size().to_logical(host.scale_factor());
                    let y = view.get_editor_top();
                    [
                        0.,
                        y,
                        size.width,
                        size.height - y - view.get_editor_bottom(),
                    ]
                } else {
                    [
                        15.,
                        app.get_body_top() + 13.,
                        610.,
                        app.get_body_height() - 26.,
                    ]
                };
                control
                    .borrow_mut()
                    .show(
                        &app,
                        host,
                        bounds,
                        dark,
                        Some(br"{\rtf1\ansi V2 Note\par 10:30   Review}"),
                        false,
                    )
                    .expect("Preview editor");
                if dual {
                    let mut editor = control.borrow_mut();
                    editor
                        .show_launcher(
                            &app,
                            [
                                15.,
                                app.get_body_top() + 13.,
                                610.,
                                app.get_body_height() - 26.,
                            ],
                            false,
                        )
                        .unwrap();
                    editor.check_dual();
                    let view = note.unwrap();
                    view.set_front(false);
                    Timer::single_shot(Duration::from_millis(500), move || {
                        let native = view.window().window_handle();
                        let RawWindowHandle::Win32(raw) = native.window_handle().unwrap().as_raw()
                        else {
                            unreachable!()
                        };
                        // SAFETY: this disposable preview owns the live native handle.
                        let hwnd = raw.hwnd.get() as _;
                        unsafe {
                            assert_eq!(
                                GetWindowLongW(hwnd, GWL_STYLE) as u32
                                    & (WS_CAPTION | WS_THICKFRAME),
                                0
                            );
                            assert_eq!(GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST, 0);
                        }
                        println!("Unpinned paper is frameless");
                    });
                }
            }
        },
    );
    Timer::single_shot(
        Duration::from_millis(if compare { 1550 } else { 10000 }),
        || {
            let _ = slint::quit_event_loop();
        },
    );
    slint::run_event_loop()?;
    Ok(())
}

// Visual fixtures use no controller, login integration, credentials or user data.
fn comparison(app: &App, scene: &str, category: Option<usize>, frost: bool) {
    use crate::{Chat, Entry, MediaInfo, OptionRow, Translation};
    use slint::{ModelRc, VecModel};
    let modes = ["apps", "files", "translation", "chat", "note"];
    // Keep the historical AI comparison scene available to the test binary.
    app.set_modes(if scene == "ai" {
        ModelRc::from(modes.map(Into::into))
    } else {
        ModelRc::from(["apps", "files", "translation", "note"].map(Into::into))
    });
    app.set_show_paths(true);
    app.set_search_hints(true);
    app.set_mode(
        modes[match scene {
            "file" => 1,
            "translate" => 2,
            "ai" => 3,
            "note" => 4,
            _ => 0,
        }]
        .into(),
    );
    app.set_split(true);
    app.set_home(scene == "home");
    app.set_blank(!matches!(scene, "file" | "app" | "translate"));
    app.set_minimal(false);
    app.set_settings(category.is_some());
    app.set_file_mode(scene == "file");
    app.set_chatting(scene == "ai");
    app.set_enter_send(true);
    app.set_translating(scene == "translate");
    app.set_noting(scene == "note");
    app.set_has_apps(true);
    app.set_files_enabled(true);
    app.global::<crate::Preview>().set_enabled(true);
    if scene == "note" {
        app.set_note_count(19);
    }
    app.set_tool_focus(-1);
    app.set_web_shortcut("Alt + Enter".into());
    app.set_media(MediaInfo {
        active: true,
        playing: true,
        can_play: true,
        can_prev: true,
        can_next: true,
        title: "Afterglow".into(),
        artist: "Mira Lane".into(),
        ..Default::default()
    });
    if let Some(i) = category {
        app.set_version(env!("CARGO_PKG_VERSION").into());
        app.set_heading("设置".into());
        app.set_selected(-1);
        app.set_category(i as i32);
        let toggle = |id: &str, label: &str, checked: bool| OptionRow {
            id: id.into(),
            label: label.into(),
            checked,
            toggle: true,
            detail: id.starts_with("page-") && id != "page-note",
            ..Default::default()
        };
        let choice = |id: &str, label: &str, value: &str| OptionRow {
            id: id.into(),
            label: label.into(),
            value: value.into(),
            detail: !matches!(id, "pin-style" | "quit"),
            ..Default::default()
        };
        let rows = match i {
            0 => vec![
                toggle("hide-on-blur", "失焦时隐藏", true),
                toggle("quick-restore", "快速恢复", false),
                choice("quit", "退出 iGo", "Ctrl + Q"),
            ],
            1 => vec![
                toggle("dark", "深色外观", app.global::<Palette>().get_dark()),
                toggle("frost", "磨砂半透明", frost),
                toggle("search-hints", "搜索操作提示", true),
                choice("detail-layout", "栏位布局", "上下分栏"),
                toggle("icons", "显示应用图标", true),
                choice("pin-style", "便签置顶样式", "磨砂玻璃"),
            ],
            2 => vec![
                choice("key-7", "呼出或收起", "Ctrl+Shift+Space"),
                choice("key-0", "打开设置", "F1"),
                choice("key-1", "刷新当前搜索", "F5"),
                choice("key-2", "切换模式", "Tab"),
                choice("key-3", "选择模式", "F6"),
                choice("key-4", "聚焦播放键", "Shift+F6"),
                choice("key-5", "网页搜索", "Alt+Enter"),
                choice("key-6", "文件预览", "Alt+P"),
            ],
            3 => vec![
                toggle("page-apps", "应用搜索", true),
                toggle("page-files", "文件搜索", true),
                toggle("page-translation", "翻译", true),
                toggle("page-note", "便签", true),
                toggle("media", "媒体控制", true),
                choice("detail-engine", "网页搜索引擎", "必应"),
            ],
            _ => vec![
                choice("cloud-config", "翻译服务", "微软"),
                choice("model-config", "模型连接", "未配置"),
            ],
        };
        app.set_options(ModelRc::new(VecModel::from(rows)));
    } else if scene == "translate" {
        app.set_query("Light".into());
        let tr = app.global::<Translation>();
        tr.set_providers(ModelRc::from(["本地", "云端", "AI 详译"].map(Into::into)));
        tr.set_result("光".into());
        tr.set_phonetic("英 /laɪt/".into());
        tr.set_count(6);
        tr.set_rows(ModelRc::from(
            [
                ("名词", "光，光线"),
                ("", "灯，光源"),
                ("形容词", "轻的"),
                ("", "浅色的"),
                ("动词", "点燃"),
                ("", "照亮"),
            ]
            .map(|(label, value)| crate::TrRow {
                gloss: Default::default(),
                label: label.into(),
                value: value.into(),
                kind: "sense".into(),
            }),
        ));
        tr.set_status("ready".into());
    } else if scene == "ai" {
        app.global::<Chat>().set_messages(ModelRc::from(
            [
                "帮我把这条通知写得更自然，明天 10 点开评审会，请准时参加。",
                "大家好，明天上午 10 点我们一起过一下方案，欢迎带着问题来讨论。明天见！",
            ]
            .map(Into::into),
        ));
    } else if scene != "note" {
        let files = scene == "file";
        let labels = match scene {
            "file" => vec![
                "设计",
                "设计规范.pdf",
                "设计评审记录.md",
                "设计素材.zip",
                "封面设计.png",
            ],
            "app" => vec!["Figma", "Adobe Photoshop"],
            _ => vec![
                "Chrome",
                "VS Code",
                "微信",
                "Figma",
                "Notion",
                "Spotify",
                "资源管理器",
                "终端",
                "Photoshop",
                "Obsidian",
                "Excel",
                "",
            ],
        };
        if scene == "home" {
            app.set_first_count(6);
        } else {
            app.set_query("设计".into());
            app.set_heading(
                if files {
                    "文件与文件夹  ·  5"
                } else {
                    "应用  ·  2"
                }
                .into(),
            );
        }
        let rows = labels
            .into_iter()
            .enumerate()
            .map(|(i, label)| Entry {
                id: label.into(),
                label: label.into(),
                slot: i as i32,
                hint: if files { "D:/工作项目" } else { "" }.into(),
                file_badge: if files {
                    ["", "PDF", "", "", "image"][i]
                } else {
                    ""
                }
                .into(),
                file: files,
                can_open: true,
                file_date: if files { "2026-12-25" } else { "" }.into(),
                folder: files && i == 0,
                favorite: i >= 6,
                location: if files { "D:/工作项目" } else { "" }.into(),
                file_stamp: if files { "2026-12-25" } else { "" }.into(),
                ..Default::default()
            })
            .collect::<Vec<_>>();
        app.set_rows(ModelRc::new(VecModel::from(rows)));
    }
}

fn overlay(app: &App, variant: &str) {
    use crate::{MenuItem, OptionRow};
    use slint::{ModelRc, VecModel};
    let detail = match variant {
        "layout" => ("栏位布局", vec!["顶部单栏", "底部单栏", "上下分栏"], 2),
        "engine" => (
            "网页搜索引擎",
            vec!["Google", "必应", "百度", "DuckDuckGo"],
            1,
        ),
        "apps" => (
            "应用搜索",
            vec![
                "拼音搜索",
                "显示最近使用",
                "数字键启动",
                "优先显示收藏",
                "优先显示最近使用",
                "刷新应用目录",
            ],
            0,
        ),
        "files" => (
            "文件搜索",
            vec![
                "结果布局",
                "显示所在目录",
                "允许文件预览",
                "文件搜索服务",
                "桌面",
                "文档",
                "下载",
                "添加搜索目录",
            ],
            0,
        ),
        "translation" => (
            "翻译",
            vec![
                "本地词典",
                "云端翻译",
                "AI 详译",
                "默认方式 · 沿用上次",
                "默认方式 · 本地词典",
            ],
            0,
        ),
        "chat" => ("AI 对话", vec!["对话服务", "回车发送"], 0),
        "binding" | "prefix" | "conflict" => {
            let prefix = variant == "prefix";
            app.set_binding_id(if prefix { 8 } else { 7 });
            app.set_binding_title(
                if prefix {
                    "文件搜索前缀"
                } else {
                    "呼出或收起"
                }
                .into(),
            );
            app.set_binding_value(if prefix { "/" } else { "Ctrl+Shift+Space" }.into());
            if variant == "conflict" {
                app.set_binding_error("与其他快捷键重复".into());
            }
            return;
        }
        "cloud" | "model" | "baidu" => {
            let model = variant == "model";
            app.set_connection(if model { "model" } else { "cloud" }.into());
            app.set_needs_key(variant != "cloud");
            app.set_service(if variant == "baidu" { 2 } else { 0 });
            app.set_services(if model {
                ModelRc::from(["DeepSeek", "MiMo"].map(Into::into))
            } else {
                ModelRc::from(crate::storage::CloudService::CHOICES.map(|s| s.label().into()))
            });
            app.set_url("https://example.invalid".into());
            return;
        }
        "appmenu" | "filemenu" | "foldermenu" => {
            let mut ops = if variant == "foldermenu" {
                vec![
                    ("open", "打开文件夹"),
                    ("copy", "复制路径"),
                    ("folder-rename", "修改显示名"),
                    ("folder-replace", "重新选择文件夹"),
                    ("star", "移出收藏"),
                ]
            } else {
                vec![
                    ("open", "打开"),
                    ("star", "添加到收藏"),
                    ("locate", "打开所在位置"),
                    (
                        "copy",
                        if variant == "appmenu" {
                            "复制快捷方式路径"
                        } else {
                            "复制路径"
                        },
                    ),
                ]
            };
            if variant == "appmenu" {
                ops[0] = ("open", "打开窗口");
                ops.insert(1, ("launch-app", "启动应用"));
            }
            app.set_menu_index(if variant == "filemenu" { 1 } else { 0 });
            app.set_actions(ModelRc::new(VecModel::from(
                ops.into_iter()
                    .map(|(id, label)| MenuItem {
                        id: id.into(),
                        label: label.into(),
                        checked: false,
                    })
                    .collect::<Vec<_>>(),
            )));
            app.set_menu(
                match variant {
                    "appmenu" => "Figma",
                    "foldermenu" => "资源管理器",
                    _ => "设计",
                }
                .into(),
            );
            return;
        }
        "rename" => {
            app.set_folder_edit_id("sample".into());
            app.set_folder_edit_name("设计".into());
            app.set_folder_edit_path("D:/工作项目/设计".into());
            return;
        }
        "tip" => {
            app.set_inspection("设计规范.pdf · D:/工作项目".into());
            return;
        }
        "notice" => {
            app.set_notice("已复制路径".into());
            return;
        }
        "preview" => {
            let preview = app.global::<crate::Preview>();
            preview.set_expanded(true);
            preview.set_name("设计".into());
            preview.set_kind("文件夹".into());
            preview.set_folder(true);
            preview.set_location("D:/工作项目".into());
            preview.set_modified("2026-12-25".into());
            return;
        }
        _ => return,
    };
    let (title, labels, selected) = detail;
    let rows = labels
        .into_iter()
        .enumerate()
        .map(|(i, label)| {
            let radio = matches!(variant, "layout" | "engine") || label.starts_with("默认方式");
            let checked = if radio {
                i == selected || i == 3 && variant == "translation"
            } else {
                i < 2 || variant == "files" && i < 4
            };
            let value = match label {
                "结果布局" => "双排",
                "刷新应用目录" => "立即刷新",
                "添加搜索目录" => "选择文件夹",
                _ if radio && checked => "当前使用",
                _ => "",
            };
            OptionRow {
                id: if label == "结果布局" {
                    "file-rows"
                } else {
                    ""
                }
                .into(),
                label: label.into(),
                radio,
                checked,
                toggle: !radio && value.is_empty(),
                value: value.into(),
                ..Default::default()
            }
        })
        .collect::<Vec<_>>();
    app.set_detail_rows(ModelRc::new(VecModel::from(rows)));
    app.set_detail_title(title.into());
    app.set_detail_selected(selected as i32);
}

fn quick_input(
    app: App,
    origin: PhysicalPosition,
    translation: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    use crate::{Key, compose, presentation, press, storage};
    let dir = storage::test_base().join(format!("quick-note-{}", std::process::id()));
    std::fs::create_dir(&dir)?;
    let endpoint = window::Endpoint::open("iGo-test-quick-note")?.ok_or("Already running")?;
    let resident = window::Resident::start(&app, "passive-preview", endpoint)?;
    let mut prefs = storage::Preferences::default();
    prefs.tools.media = false;
    prefs.tools.cloud = false;
    let listener = if translation {
        let local = std::net::TcpListener::bind("127.0.0.1:0")?;
        local.set_nonblocking(true)?;
        prefs.tools.endpoint = format!("http://{}", local.local_addr()?);
        prefs.tools.model = "fixture".into();
        Some(local)
    } else {
        None
    };
    let ctl = presentation::install(
        &app,
        storage::Store::isolated(dir.clone()),
        prefs,
        String::new(),
        resident,
    );
    ctl.fixture(&app, vec![]);
    app.window().set_position(origin);
    app.window().set_size(slint::LogicalSize::new(640., 426.));
    app.show()?;
    let ui = app.clone_strong();
    Timer::single_shot(Duration::from_millis(200), move || {
        ui.invoke_activate();
        if let Some(listener) = listener {
            compose(&ui, "hello", true);
            ui.invoke_command("translation".into());
            let tr = ui.global::<crate::Translation>();
            tr.invoke_request("provider".into(), "1".into());
            assert_eq!(tr.get_status(), "scheduled");
            compose(&ui, " world", true);
            assert_eq!(tr.get_status(), "manual");
            Timer::single_shot(Duration::from_millis(620), move || {
                assert!(listener.accept().is_err());
                let tr = ui.global::<crate::Translation>();
                tr.invoke_request("provider".into(), "0".into());
                tr.invoke_request("provider".into(), "1".into());
                assert_eq!(tr.get_status(), "scheduled");
                assert!(listener.accept().is_err());
                Timer::single_shot(Duration::from_millis(850), move || {
                    let (socket, _) = listener.accept().expect("one delayed request");
                    assert!(listener.accept().is_err());
                    drop(socket);
                    ctl.shutdown();
                    println!("Translation choice passed");
                    slint::quit_event_loop().unwrap();
                });
            });
            return;
        }
        compose(&ui, "第一条", true);
        assert_eq!(ui.get_query(), "第一条");
        ui.invoke_command("note".into());
        assert!(ui.get_noting());
        assert_eq!(ui.get_query(), "第一条");
        assert_eq!(ui.get_note_count(), 0);
        ui.invoke_keyboard(Key::Return.into(), false, false, false, true);
        assert_eq!(ui.get_query(), "第一条");
        press(&ui, Key::Return);
        assert!(ui.get_query().is_empty(), "{}", ui.get_note_error());
        press(&ui, Key::Return);
        compose(&ui, "第二条", true);
        assert_eq!(ui.get_query(), "第二条");
        press(&ui, Key::Return);
        assert_eq!(ctl.note_lines(), ["第一条", "第二条"]);
        compose(&ui, "继续输入", true);
        assert_eq!(ui.get_query(), "继续输入");
        ctl.shutdown();
        println!("Quick note passed at {:?}", ui.window().position());
        slint::quit_event_loop().unwrap();
    });
    slint::run_event_loop()?;
    app.hide()?;
    drop(app);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
