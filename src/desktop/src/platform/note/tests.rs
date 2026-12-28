//! Hidden, disposable Win32 controls. No real profile or clipboard access.
use super::*;
use windows_sys::Win32::UI::Controls::EM_UNDO;

struct Host(HWND);
impl Host {
    fn new() -> Self {
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                windows_sys::w!("STATIC"),
                null_mut(),
                WS_POPUP,
                0,
                0,
                640,
                426,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        assert!(!hwnd.is_null());
        Self(hwnd)
    }

    fn edit(&self) -> Control {
        Control::create(self.0).expect("system RichEdit")
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.0);
        }
    }
}

#[test]
fn rich_edit_stream_keeps_unicode_styles_and_long_text() {
    let host = Host::new();
    let edit = host.edit();
    let value = format!("标题🍎\r{}", "字".repeat(40_000));
    edit.replace(&value);
    edit.select(0..4);
    edit.command("heading").unwrap();
    assert_eq!(edit.active() & 7, 1);
    edit.command("bold").unwrap();
    edit.command("italic").unwrap();
    let bytes = edit.save().unwrap();
    let loaded = host.edit();
    loaded.load(&bytes).unwrap();
    assert_eq!(String::from_utf16(&loaded.text()).unwrap(), value);
    loaded.select(0..2);
    assert_eq!(loaded.active() & 7, 7);
    loaded.command("bold").unwrap();
    assert_eq!(loaded.active() & 7, 5);
}

#[test]
fn rich_views_round_trip_unicode_styles_and_selection() {
    let a = Host::new();
    let b = Host::new();
    let left = a.edit();
    let right = b.edit();
    left.replace("标题🍎\r正文");
    left.select(0..2);
    left.command("bold").unwrap();
    left.mirror(right, (0, 0xfff5bd)).unwrap();
    assert_eq!(right.text(), left.text());
    right.select(0..2);
    assert_ne!(right.active() & 2, 0);
    let end = right.text().len();
    right.select(end..end);
    right.replace("追加");
    right.mirror(left, (0, 0xf4f6f8)).unwrap();
    assert_eq!(right.text(), left.text());
    assert_eq!(left.selection(), 0..2);
    assert_ne!(left.active() & 2, 0);
}

#[test]
fn heading_returns_to_plain_text_on_enter() {
    let host = Host::new();
    let edit = host.edit();
    edit.command("heading").unwrap();
    edit.replace("标题");
    assert_eq!(edit.active() & 1, 1);
    assert!(edit.enter(false));
    edit.replace("正文");
    assert_eq!(edit.active() & 7, 0);
    assert_eq!(String::from_utf16(&edit.text()).unwrap(), "标题\r正文");
}

#[test]
fn rich_edit_task_toggle_undo_continuation_and_rule() {
    let host = Host::new();
    let edit = host.edit();
    edit.replace("散步");
    edit.command("task").unwrap();
    assert_eq!(edit.active() & 32, 32);
    assert!(edit.enter(true));
    assert_eq!(String::from_utf16(&edit.text()).unwrap(), "☑ 散步");
    assert_ne!(edit.send(EM_UNDO, 0, 0), 0);
    assert_eq!(String::from_utf16(&edit.text()).unwrap(), "☐ 散步");
    edit.select(4..4);
    assert!(edit.enter(false));
    assert_eq!(String::from_utf16(&edit.text()).unwrap(), "☐ 散步\r☐ ");
    assert!(edit.enter(false));
    edit.command("rule").unwrap();
    let text = String::from_utf16(&edit.text()).unwrap();
    assert!(text.contains(note_common::RULE));
    assert_eq!(note_common::length(&text), 2);
}

#[test]
fn rich_edit_invalid_or_embedded_rtf_does_not_replace_the_document() {
    let host = Host::new();
    let edit = host.edit();
    edit.replace("保留");
    for invalid in [
        br"{\rtf1 missing".as_slice(),
        br"{\rtf1{\object data}}",
        b"invalid",
    ] {
        assert!(edit.load(invalid).is_err());
        assert_eq!(String::from_utf16(&edit.text()).unwrap(), "保留");
    }
}

// Invoked by the non-activating secondary preview. No clipboard or global input.
impl Editor {
    #[allow(dead_code)]
    pub fn check_dual(&self) {
        let desk = self.pane.as_ref().unwrap().hooks.edit().unwrap();
        let launcher = self.launcher.as_ref().unwrap().hooks.edit().unwrap();
        assert_eq!(desk.text(), launcher.text());
        for (from, to, line) in [
            (launcher, desk, "\r同步设计稿"),
            (desk, launcher, "\r14:30 团队评审"),
        ] {
            let end = from.text().len();
            from.select(end..end);
            from.replace(line);
            self.sync_views().unwrap();
            assert_eq!(from.text(), to.text());
            assert!(String::from_utf16_lossy(&to.text()).ends_with(line));
        }
        println!("Launcher and desktop note synchronized both ways");
    }
}
