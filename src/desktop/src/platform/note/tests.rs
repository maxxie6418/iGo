//! Hidden, disposable Win32 controls. No real profile or clipboard access.
use super::*;
use std::sync::{Mutex, MutexGuard};
use windows_sys::Win32::UI::Controls::EM_UNDO;

// Concurrent RichEdit sessions on different test threads can lose selections
// during native edits. Match the app's single UI thread, including tests with
// two live windows. Hold the lease until the last HWND has been destroyed.
struct Host(HWND, Rc<MutexGuard<'static, ()>>);
impl Host {
    fn new() -> Self {
        static SESSION: Mutex<()> = Mutex::new(());
        let guard = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        Self::create(Rc::new(guard))
    }

    fn sibling(&self) -> Self {
        Self::create(self.1.clone())
    }

    fn create(session: Rc<MutexGuard<'static, ()>>) -> Self {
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
        Self(hwnd, session)
    }

    fn edit(&self) -> Control {
        Control::create(self.0).expect("system RichEdit")
    }

    fn pane(&self) -> (Pane, Control) {
        let edit = self.edit();
        let hooks = Hooks::attach(Default::default(), self.0, edit).unwrap();
        edit.send(re::EM_SETEVENTMASK, 0, re::ENM_CHANGE as isize);
        let pane = Pane {
            hooks,
            theme_key: None,
            added_clip: false,
            paper_size: None,
        };
        (pane, edit)
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.0);
        }
    }
}

fn type_text(edit: Control, value: &str) {
    for unit in value.encode_utf16() {
        edit.send(WM_CHAR, unit as usize, 1);
    }
}

#[test]
fn typed_markers_and_slash_commands_only_consume_explicit_triggers() {
    let host = Host::new();
    let edit = host.edit();
    let hooks = Hooks::attach(Default::default(), host.0, edit).unwrap();
    edit.layout([0., 0., 600., 300.], 1., false).unwrap();
    let text = || String::from_utf16(&edit.text()).unwrap();
    for (raw, expected) in [
        ("- [ ] 中文", "☐ 中文"),
        ("[] 待办", "☐ 待办"),
        ("1. 计划", "1. 计划"),
        ("* 文字", "• 文字"),
        ("> 片段", "│ 片段"),
        ("### 原文", "### 原文"),
        ("正文 ## 段中", "正文 ## 段中"),
        ("https://example.org/a/b", "https://example.org/a/b"),
    ] {
        edit.select(0..edit.text().len());
        edit.replace("");
        type_text(edit, raw);
        assert_eq!(text(), expected);
    }

    edit.select(0..edit.text().len());
    edit.replace("前段🍎\r");
    type_text(edit, "## 标题");
    assert_eq!(text(), "前段🍎\r标题");
    assert_eq!(edit.active() & 1, 1);
    edit.replace("\r");
    type_text(edit, "/taskx");
    edit.send(WM_KEYDOWN, 8, 1);
    edit.send(WM_CHAR, 8, 1);
    edit.send(WM_KEYUP, 8, 1);
    assert!(text().ends_with("/task"), "{}", text());
    edit.send(WM_KEYDOWN, 13, 1);
    edit.send(WM_CHAR, 13, 1);
    edit.send(WM_KEYUP, 13, 1);
    type_text(edit, "准备");
    assert_eq!(text(), "前段🍎\r标题\r☐ 准备");
    edit.replace("\r");
    type_text(edit, "/");
    edit.send(WM_KEYDOWN, 27, 1);
    edit.send(WM_KEYUP, 27, 1);
    type_text(edit, "路径");
    assert!(text().ends_with("/路径"));
    for (emoji, len, marker, suffix) in [
        ("🍎", 28, "## ", "\r对"),
        ("🍎", 27, "### ", "\r### 对"),
        ("❤️", 28, "## ", "\r对"),
        ("❤️", 27, "### ", "\r### 对"),
    ] {
        edit.select(0..edit.text().len());
        edit.replace(&format!("{emoji}{}\r", "字".repeat(len)));
        type_text(edit, marker);
        type_text(edit, "对");
        assert!(text().ends_with(suffix), "{}", text());
    }
    hooks.detach();
}

#[test]
fn clocks_follow_wrapped_paragraphs_and_keep_rtf_and_selection() {
    use windows_sys::Win32::{
        Foundation::POINT,
        UI::Controls::{EM_GETRECT, EM_LINESCROLL},
    };
    let host = Host::new();
    let (pane, edit) = host.pane();
    let hooks = pane.hooks.clone();
    let mut editor = Editor {
        pane: Some(pane),
        ..Default::default()
    };
    edit.layout([0., 0., 340., 240.], 1., false).unwrap();
    let first = "第一段🍎需要在第一行之后继续换行显示";
    edit.replace(&format!("{first}\r第二段\r第三段\r{}", "文字\r".repeat(20)));
    edit.send(EM_LINESCROLL, 0, -100);
    edit.select(0..2);
    let bytes = edit.save().unwrap();
    let right = || {
        let mut r = RECT::default();
        edit.send(EM_GETRECT, 0, (&raw mut r) as isize);
        r.right
    };
    let original = right();
    editor.set_clocks(vec![
        (0, "first".into(), "05:00".into()),
        (
            first.encode_utf16().count() + 1,
            "second".into(),
            "已到时".into(),
        ),
    ]);
    assert!(right() < original);
    let hits = || {
        (0..240)
            .filter_map(|y| {
                hooks
                    .clock_at(edit, POINT { x: right() + 20, y })
                    .map(|id| (y, id))
            })
            .collect::<Vec<_>>()
    };
    let marks = hits();
    assert_eq!(marks.first().unwrap().1, "first");
    assert_eq!(marks.last().unwrap().1, "second");
    assert!(marks.last().unwrap().0 - marks.first().unwrap().0 > 40);
    assert_eq!(edit.selection(), 0..2);
    assert_eq!(bytes, edit.save().unwrap());
    edit.send(EM_LINESCROLL, 0, 2);
    assert!(hits().iter().all(|(_, id)| id != "first"));
    editor.set_clocks(vec![]);
    assert_eq!(original, right());
    assert!(hits().is_empty());
}

#[test]
fn pin_paints_wrapped_lines_without_formatting_or_changing_selection_or_undo() {
    use windows_sys::Win32::{Graphics::Gdi::*, UI::Controls::EM_LINESCROLL};
    const RED: u32 = 0x005b51eb;
    fn stripes(edit: Control) -> Vec<i32> {
        // Paint only the hidden control into a disposable bitmap. Count
        // separated runs at the leading edge of the editor's text column.
        unsafe {
            let source = GetDC(edit.0);
            let dc = CreateCompatibleDC(source);
            let image = CreateCompatibleBitmap(source, 220, 240);
            let old = SelectObject(dc, image);
            PatBlt(dc, 0, 0, 220, 240, WHITENESS);
            edit.send(WM_PRINTCLIENT, dc as usize, PRF_CLIENT as isize);
            let marks = (0..240)
                .filter(|&y| {
                    GetPixel(dc, 17, y) == RED && (y == 0 || GetPixel(dc, 17, y - 1) != RED)
                })
                .collect();
            SelectObject(dc, old);
            DeleteObject(image);
            DeleteDC(dc);
            ReleaseDC(edit.0, source);
            marks
        }
    }
    let main = Host::new();
    let paper = main.sibling();
    let (pane, edit) = main.pane();
    let hooks = pane.hooks.clone();
    let mut editor = Editor {
        pane: Some(pane),
        ..Default::default()
    };
    hooks.pin_color.set(RED);
    edit.layout([0., 0., 220., 240.], 1., false).unwrap();
    edit.replace("首行\r采购合同🍎设计预览、第二次复核、发给采购部门\r三\r四\r五\r六\r七");
    edit.select(3..7);
    edit.command("underline").unwrap();
    edit.send(EM_LINESCROLL, 0, -100);
    let snapshot = edit.save().unwrap();
    let selected = edit.selection();
    editor.set_pin(Some(1));
    let marks = stripes(edit);
    assert!(marks.len() >= 2, "pinned visual lines: {marks:?}");
    assert_eq!(edit.selection(), selected);
    assert_eq!(edit.save().unwrap(), snapshot);
    edit.select(0..0);
    assert_eq!(stripes(edit), marks);
    edit.send(WM_IME_STARTCOMPOSITION, 0, 0);
    assert_eq!(stripes(edit), marks);
    assert!(editor.is_composing());
    edit.send(WM_IME_ENDCOMPOSITION, 0, 0);
    assert!(!editor.is_composing());
    hooks.move_to(paper.0).unwrap();
    edit.layout([0., 0., 220., 240.], 1., false).unwrap();
    assert_eq!(stripes(edit), marks);
    let (other, mirror) = main.pane();
    other.hooks.pin_color.set(RED);
    edit.mirror(mirror, (0, 0xfff5bd)).unwrap();
    mirror.layout([0., 0., 180., 240.], 1., false).unwrap();
    editor.launcher = Some(other);
    editor.set_pin(Some(1));
    assert!(stripes(mirror).len() >= 2);
    edit.layout([0., 0., 220., 160.], 1., false).unwrap();
    edit.send(EM_LINESCROLL, 0, 1);
    assert!(stripes(edit).first().is_some_and(|&v| v < marks[0]));
    editor.set_pin(None);
    assert!(stripes(edit).is_empty());
    assert!(stripes(mirror).is_empty());
    edit.select(3..7);
    assert_ne!(edit.active() & 128, 0);
    assert_ne!(edit.send(EM_UNDO, 0, 0), 0);
    edit.select(3..7);
    assert_eq!(edit.active() & 128, 0);
    editor.close_launcher().unwrap();
    hooks.move_to(main.0).unwrap();
    edit.send(EM_LINESCROLL, 0, -100);
    editor.set_pin(Some(0));
    assert_eq!(stripes(edit).len(), 1);
}

#[test]
fn right_click_preserves_selection_and_composition_bypasses_shortcuts() {
    let host = Host::new();
    let edit = host.edit();
    let hooks = Hooks::attach(Default::default(), host.0, edit).unwrap();
    edit.layout([0., 0., 600., 300.], 1., false).unwrap();
    edit.replace("选择这段正文");
    edit.select(0..4);
    for msg in [WM_RBUTTONDOWN, WM_RBUTTONUP] {
        edit.send(msg, 0, (20 << 16) | 34);
    }
    assert_eq!(edit.selection(), 0..4);
    edit.send(WM_RBUTTONUP, 0, (20 << 16) | 220);
    assert_eq!(edit.selection(), 6..6);
    edit.replace("\r");
    type_text(edit, "##");
    hooks.composing.set(true);
    type_text(edit, " ");
    hooks.composing.set(false);
    assert!(String::from_utf16(&edit.text()).unwrap().ends_with("## "));
    hooks.detach();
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
    let b = a.sibling();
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
fn plain_and_clear_keep_paragraph_and_inline_styles_independent() {
    let host = Host::new();
    let edit = host.edit();
    edit.replace("│ 猫🍎\r☐ 写");
    edit.select(2..5);
    for op in ["heading", "bold", "italic", "underline", "strike"] {
        edit.command(op).unwrap();
    }
    let loaded = host.edit();
    loaded.load(&edit.save().unwrap()).unwrap();
    loaded.select(2..5);
    let inline = 2 | 4 | 128 | 256;
    assert_eq!(loaded.active(), 512 | 1 | inline);
    loaded.command("clear").unwrap();
    assert_eq!(loaded.active(), 512 | 1);
    assert_ne!(loaded.send(EM_UNDO, 0, 0), 0);
    loaded.select(2..5);
    assert_eq!(loaded.active(), 512 | 1 | inline);
    loaded.select(2..9);
    loaded.command("plain").unwrap();
    assert_eq!(String::from_utf16(&loaded.text()).unwrap(), "猫🍎\r写");
    assert_eq!(loaded.selection(), 0..5);
    loaded.select(0..3);
    assert_eq!(loaded.active(), inline);
    assert_ne!(loaded.send(EM_UNDO, 0, 0), 0);
    assert_eq!(loaded.text(), edit.text());
    loaded.select(2..5);
    assert_eq!(loaded.active(), 512 | 1 | inline);
}

#[test]
fn shortcuts_replace_utf16_ranges_and_undo_as_one_edit() {
    let host = Host::new();
    for (input, op, output, mask) in [
        ("##", "heading", "", 1),
        ("-", "bullet", "• ", 8),
        ("1.", "number", "1. ", 16),
        ("[]", "task", "☐ ", 32),
        ("• [ ]", "task", "☐ ", 32),
        (">", "quote", "│ ", 512),
        ("/引用", "quote", "│ ", 512),
    ] {
        let edit = host.edit();
        let initial = format!("🍎\r{input}正文");
        let trigger = 3..3 + input.encode_utf16().count();
        edit.replace(&initial);
        edit.select(trigger.end..trigger.end + 2);
        edit.command("underline").unwrap();
        edit.select(trigger.end..trigger.end);
        edit.apply_prefix(trigger, op).unwrap();
        let pos = 3 + output.encode_utf16().count();
        assert_eq!(edit.selection(), pos..pos, "{op}");
        assert_eq!(
            String::from_utf16(&edit.text()).unwrap(),
            format!("🍎\r{output}正文")
        );
        edit.select(pos..pos + 2);
        assert_eq!(edit.active(), mask | 128, "{op}");
        assert_ne!(edit.send(EM_UNDO, 0, 0), 0);
        assert_eq!(String::from_utf16(&edit.text()).unwrap(), initial, "{op}");
        assert_ne!(edit.send(re::EM_REDO, 0, 0), 0);
        edit.select(pos..pos + 2);
        assert_eq!(edit.active(), mask | 128, "{op}");
    }
}

#[test]
fn rule_replaces_only_a_valid_trigger_in_one_undo_step() {
    let host = Host::new();
    let edit = host.edit();
    edit.replace("中文\r");
    for ch in "---".encode_utf16() {
        edit.send(WM_CHAR, ch as usize, 1);
    }
    assert!(edit.apply_prefix(3..7, "rule").is_err());
    assert!(edit.apply_prefix(3..6, "unknown").is_err());
    assert_eq!(String::from_utf16(&edit.text()).unwrap(), "中文\r---");
    edit.apply_prefix(3..6, "rule").unwrap();
    assert_eq!(
        String::from_utf16(&edit.text()).unwrap(),
        format!("中文\r{}\r", note_common::RULE)
    );
    assert_ne!(edit.send(EM_UNDO, 0, 0), 0);
    assert_eq!(String::from_utf16(&edit.text()).unwrap(), "中文\r---");
}

#[test]
fn prefix_on_empty_paragraph_formats_the_following_input() {
    let host = Host::new();
    let edit = host.edit();
    edit.replace("##");
    edit.apply_prefix(0..2, "heading").unwrap();
    edit.replace("标题");
    assert_eq!(edit.active(), 1);
    assert!(edit.enter(false));
    edit.replace(">");
    edit.apply_prefix(3..4, "quote").unwrap();
    edit.replace("正文");
    assert_eq!(edit.active(), 512);
    assert!(edit.enter(false));
    assert_eq!(
        String::from_utf16(&edit.text()).unwrap(),
        "标题\r│ 正文\r│ "
    );
    assert!(edit.enter(false));
    edit.command("strike").unwrap();
    edit.replace("删除");
    assert_eq!(edit.active(), 256);
    assert_eq!(
        String::from_utf16(&edit.text()).unwrap(),
        "标题\r│ 正文\r删除"
    );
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

#[test]
fn rich_edit_recovers_ime_after_host_disables_input_and_after_detach() {
    use windows_sys::Win32::UI::Input::Ime::{
        IACE_CHILDREN, ImmAssociateContextEx, ImmGetContext, ImmReleaseContext,
    };
    fn has_context(hwnd: HWND) -> bool {
        unsafe {
            let context = ImmGetContext(hwnd);
            if context.is_null() {
                return false;
            }
            ImmReleaseContext(hwnd, context);
            true
        }
    }
    if unsafe { GetSystemMetrics(SM_IMMENABLED) } == 0 {
        return;
    }
    let launcher = Host::new();
    let paper = launcher.sibling();
    let edit = launcher.edit();
    let sibling = launcher.edit();
    for host in [&launcher, &paper, &launcher] {
        if unsafe { GetParent(edit.0) } != host.0 {
            assert!(!unsafe { SetParent(edit.0, host.0) }.is_null());
        }
        // Simulate winit's set_ime_allowed(false) on the parent window.
        unsafe { ImmAssociateContextEx(host.0, null_mut(), IACE_CHILDREN) };
        assert!(!has_context(edit.0));
        edit.layout([0., 0., 400., 200.], 1., host.0 == paper.0)
            .unwrap();
        assert!(has_context(edit.0));
        assert!(!has_context(host.0));
        assert!(!has_context(sibling.0));
    }
}

#[test]
fn pending_note_edits_survive_the_next_composition_ending_or_losing_focus() {
    let main = Host::new();
    let desk = main.sibling();
    let (launcher, left) = main.pane();
    let (paper, right) = desk.pane();
    launcher.hooks.peer.replace(Rc::downgrade(&paper.hooks));
    paper.hooks.peer.replace(Rc::downgrade(&launcher.hooks));
    let editor = Editor {
        launcher: Some(launcher),
        pane: Some(paper),
        ..Default::default()
    };
    let restored = main.edit();
    for (src, dst, finish, text) in [
        (left, right, WM_IME_ENDCOMPOSITION, "主窗已上屏"),
        (right, left, WM_KILLFOCUS, "分离窗已上屏"),
    ] {
        // The previous commit is still waiting for the debounce timer when
        // a new composition starts. Ending it without a result must be safe.
        let previous = dst.text();
        let end = src.text().len();
        src.select(end..end);
        type_text(src, text);
        src.send(WM_IME_STARTCOMPOSITION, 0, 0);
        assert!(editor.is_composing());
        assert_eq!(dst.text(), previous);

        src.send(finish, 0, 0);
        assert!(!editor.is_composing());
        if finish == WM_KILLFOCUS {
            assert_eq!(dst.text(), src.text());
        }
        editor.sync_views().unwrap();
        let expected = String::from_utf16(&previous).unwrap() + text;
        assert_eq!(String::from_utf16(&dst.text()).unwrap(), expected);
        restored.load(&editor.snapshot().unwrap()).unwrap();
        assert_eq!(String::from_utf16(&restored.text()).unwrap(), expected);
    }
}
