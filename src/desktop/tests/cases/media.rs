//! Exercise the production Slint hit areas with synthetic media only.
//! No resident endpoint, WinRT session or command dispatcher is attached.
use super::*;
use std::{cell::RefCell, rc::Rc};

pub(super) fn verify(_ui: &App, _ctl: &presentation::Controller) {
    let ui = App::new().expect("isolated media component");
    let events = Rc::new(RefCell::new(Vec::new()));
    let recorded = events.clone();
    ui.on_command(move |name| {
        if name.starts_with("media-") || matches!(name.as_str(), "web" | "translation") {
            recorded.borrow_mut().push(name.to_string());
        }
    });
    ui.set_reduced(true);
    ui.set_blank(true);
    ui.set_home(true);
    ui.window().dispatch_event(WindowEvent::Resized {
        size: slint::LogicalSize::new(640., 160.),
    });
    let mut track = MediaInfo {
        active: true,
        title: "很长的曲名和说明文字，不能挤走播放按钮".into(),
        can_prev: true,
        can_play: true,
        can_next: true,
        ..MediaInfo::default()
    };
    ui.set_media(track.clone());
    let click = |x: f32, action: &str| {
        slint::platform::update_timers_and_animations();
        events.borrow_mut().clear();
        click_at(&ui, x, 30.);
        if action.is_empty() {
            assert!(events.borrow().is_empty(), "unexpected media action at {x}");
        } else {
            assert_eq!(
                *events.borrow(),
                [format!("media-down-{action}"), format!("media-{action}")],
                "unexpected media gesture at {x}"
            );
        }
    };
    click(553., "prev");
    click(583., "play");
    click(613., "next");
    track.playing = true;
    track.artist = "演示作者".into();
    ui.set_media(track.clone());
    slint::platform::update_timers_and_animations();
    events.borrow_mut().clear();
    let position = slint::LogicalPosition::new(583., 30.);
    let button = slint::platform::PointerEventButton::Left;
    ui.window()
        .dispatch_event(WindowEvent::PointerMoved { position });
    ui.window()
        .dispatch_event(WindowEvent::PointerPressed { position, button });
    track.can_next = false;
    ui.set_media(track.clone());
    slint::platform::update_timers_and_animations();
    ui.window()
        .dispatch_event(WindowEvent::PointerReleased { position, button });
    assert_eq!(
        *events.borrow(),
        ["media-down-pause", "media-cancel-next", "media-pause"]
    );
    click(583., "pause");
    click(613., "");
    click_at(&ui, 153., 30.);
    assert!(ui.get_editing());
    click(553., "");
    click(613., "pause");
    // 输入后两侧操作互斥。媒体仍在播放，但不再占用空间或响应旧热区。
    ui.set_translation_enabled(true);
    ui.set_query("wx".into());
    ui.set_blank(false);
    ui.set_home(false);
    assert!(!ui.get_media_visible() && ui.get_translate_visible() && ui.get_web_visible());
    slint::platform::update_timers_and_animations();
    for (x, command) in [(552., "translation"), (613., "web")] {
        events.borrow_mut().clear();
        click_at(&ui, x, 30.);
        assert_eq!(*events.borrow(), [command]);
        assert_eq!(ui.get_query(), "wx");
    }
    ui.set_translating(true);
    assert!(!ui.get_translate_visible() && ui.get_web_visible());
    ui.set_translating(false);
    ui.set_translation_enabled(false);
    assert!(!ui.get_translate_visible() && ui.get_web_visible());
    ui.set_noting(true);
    assert!(!ui.get_web_visible() && !ui.get_media_visible());
    ui.set_noting(false);
    ui.set_blank(true);
    ui.set_query("".into());
    ui.set_home(true);
    assert!(ui.get_media_visible() && !ui.get_translate_visible() && !ui.get_web_visible());
    click(613., "pause");
    track.can_play = false;
    ui.set_media(track);
    click(613., "");
    ui.set_media(MediaInfo::default());
    click(613., "");
}
