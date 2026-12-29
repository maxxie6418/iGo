//! A non-activating list follows the caret. The typed query stays in RichEdit
//! until confirmation, so cancellation, ordinary paths and IME remain native.
use super::*;
use crate::platform::{note_common, window};
use std::{cell::RefCell, ops::Range};

pub(super) const CHOOSE: u32 = WM_APP + 50;

// Bound the lookbehind even for a multi-megabyte single-line note. All
// positions, including the start of the trigger, are UTF-16 offsets.
fn before_caret(edit: Control) -> Option<(usize, String)> {
    let sel = edit.selection();
    if !sel.is_empty() || sel.start == 0 {
        return None;
    }
    let end = sel.start;
    let start = end.saturating_sub(32);
    Some((end, edit.text_range(start..end)?))
}

fn query(edit: Control) -> Option<(Range<usize>, String)> {
    let (end, text) = before_caret(edit)?;
    let (left, query) = text.rsplit_once('/')?;
    let start = end - 1 - query.encode_utf16().count();
    if (start != 0 && !left.ends_with(char::is_whitespace))
        || !query.chars().all(char::is_alphanumeric)
    {
        return None;
    }
    Some((start..end, query.to_owned()))
}

impl Hooks {
    pub(super) fn markdown(&self, edit: Control) -> bool {
        let Some((end, text)) = before_caret(edit) else {
            return false;
        };
        let prefix = text.rsplit(['\r', '\n']).next().unwrap_or("");
        let start = end - prefix.encode_utf16().count();
        if start > 0 && text == prefix {
            return false;
        }
        let Some(op) = note_common::markdown(prefix) else {
            return false;
        };
        self.apply_trigger(edit, start..end, op);
        true
    }

    fn apply_trigger(&self, edit: Control, range: Range<usize>, op: &str) {
        self.slash.close();
        match edit.apply_prefix(range, op) {
            Ok(()) => self.refresh(true),
            Err(error) => self.error(error),
        }
    }

    pub(super) fn picker_key(&self, edit: Control, key: u16) -> bool {
        if self
            .slash
            .0
            .borrow()
            .as_ref()
            .is_none_or(|p| p.items.is_empty())
        {
            return false;
        }
        match key {
            VK_ESCAPE => self.slash.close(),
            VK_RETURN | VK_TAB => self.choose(edit, None),
            VK_DOWN | VK_UP => {
                if let Some(popup) = self.slash.0.borrow().as_ref() {
                    let count = popup.items.len();
                    let index =
                        (popup.index() + if key == VK_DOWN { 1 } else { count - 1 }) % count;
                    unsafe {
                        SendMessageW(popup.list, LB_SETCURSEL, index, 0);
                    }
                }
            }
            _ => return false,
        }
        true
    }

    pub(super) fn choose(&self, edit: Control, clicked: Option<HWND>) {
        if clicked.is_some_and(|list| {
            self.slash
                .0
                .borrow()
                .as_ref()
                .is_none_or(|p| p.list != list)
        }) {
            return;
        }
        let Some(popup) = self.slash.0.take() else {
            return;
        };
        if let Some((range, term)) = query(edit)
            && popup.trigger == range
            && popup.term == term
            && let Some(&(op, _)) = popup.items.get(popup.index())
        {
            drop(popup);
            self.apply_trigger(edit, range, op);
        }
    }
}

#[derive(Default)]
pub(super) struct Picker(RefCell<Option<Popup>>);

impl Picker {
    pub(super) fn is_open(&self) -> bool {
        self.0.borrow().is_some()
    }
    pub(super) fn close(&self) {
        drop(self.0.take());
    }
    pub(super) fn hide(&self) {
        if let Some(p) = self.0.borrow().as_ref() {
            unsafe {
                ShowWindow(p.list, SW_HIDE);
            }
        }
    }

    pub(super) fn update(&self, edit: Control, slash_typed: bool) {
        if !slash_typed && !self.is_open() {
            return;
        }
        let old = self.0.take();
        let Some((trigger, term)) = query(edit) else {
            return;
        };
        if !slash_typed
            && old
                .as_ref()
                .is_none_or(|p| p.trigger.start != trigger.start)
        {
            return;
        }
        let items = note_common::slash_commands(&term);
        let Some(mut popup) = old.or_else(|| Popup::new(edit)) else {
            return;
        };
        popup.trigger = trigger;
        popup.items = items;
        popup.term = term;
        // Keep tracking an unmatched query during corrections. Hidden lists
        // never capture Return or arrow keys.
        if popup.items.is_empty() {
            unsafe {
                ShowWindow(popup.list, SW_HIDE);
            }
        } else {
            popup.show(edit);
        }
        self.0.replace(Some(popup));
    }
}

struct Popup {
    list: HWND,
    font: Gdi::HFONT,
    trigger: Range<usize>,
    term: String,
    items: Vec<(&'static str, &'static str)>,
}

impl Popup {
    fn new(edit: Control) -> Option<Self> {
        // SAFETY: owned by this editor's top-level window. The subclass
        // retains only an HWND, never a pointer to Rust state.
        unsafe {
            let list = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                windows_sys::w!("LISTBOX"),
                windows_sys::w!("便签指令"),
                WS_POPUP | WS_BORDER | LBS_NOINTEGRALHEIGHT as u32,
                0,
                0,
                1,
                1,
                GetParent(edit.0),
                null_mut(),
                null_mut(),
                null_mut(),
            );
            if list.is_null() {
                return None;
            }
            if SetWindowSubclass(list, Some(mouse), 1, edit.0 as usize) == 0 {
                DestroyWindow(list);
                return None;
            }
            let dpi = GetDpiForWindow(edit.0) as i32;
            let font = Gdi::CreateFontW(
                -(14 * dpi / 96),
                0,
                0,
                0,
                Gdi::FW_NORMAL as i32,
                0,
                0,
                0,
                Gdi::DEFAULT_CHARSET as u32,
                0,
                0,
                Gdi::CLEARTYPE_QUALITY as u32,
                0,
                windows_sys::w!("Microsoft YaHei UI"),
            );
            SendMessageW(list, WM_SETFONT, font as usize, 0);
            SendMessageW(list, LB_SETITEMHEIGHT, 0, (26 * dpi / 96) as isize);
            Some(Self {
                list,
                font,
                trigger: 0..0,
                term: String::new(),
                items: Vec::new(),
            })
        }
    }

    fn index(&self) -> usize {
        unsafe { SendMessageW(self.list, LB_GETCURSEL, 0, 0).max(0) as usize }
    }

    fn show(&self, edit: Control) {
        let at = menu::caret(edit);
        // SAFETY: LISTBOX copies the label during LB_ADDSTRING. Showing the
        // popup without activation keeps the caret and IME with the editor.
        unsafe {
            SendMessageW(self.list, LB_RESETCONTENT, 0, 0);
            for (_, label) in &self.items {
                let row: Vec<_> = format!("   {label}").encode_utf16().chain([0]).collect();
                SendMessageW(self.list, LB_ADDSTRING, 0, row.as_ptr() as isize);
            }
            SendMessageW(self.list, LB_SETCURSEL, 0, 0);
            let area =
                window::monitor_area(Gdi::MonitorFromPoint(at, Gdi::MONITOR_DEFAULTTONEAREST));
            let dpi = GetDpiForWindow(edit.0) as i32;
            let row = SendMessageW(self.list, LB_GETITEMHEIGHT, 0, 0) as i32;
            let width = 144 * dpi / 96;
            let height = row * self.items.len() as i32 + 2 * GetSystemMetrics(SM_CYBORDER);
            let x = at.x.min(area.right - width).max(area.left);
            let below = at.y + 26 * dpi / 96;
            let y = if below + height <= area.bottom {
                below
            } else {
                (at.y - height - 4).max(area.top)
            };
            SetWindowPos(
                self.list,
                HWND_TOP,
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }
}

impl Drop for Popup {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.list);
            Gdi::DeleteObject(self.font);
        }
    }
}

unsafe extern "system" fn mouse(
    hwnd: HWND,
    msg: u32,
    wp: usize,
    lp: isize,
    _: usize,
    edit: usize,
) -> isize {
    unsafe {
        match msg {
            WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
            WM_MOUSEMOVE | WM_LBUTTONDOWN => {
                let hit = SendMessageW(hwnd, LB_ITEMFROMPOINT, 0, lp);
                if hit >> 16 == 0 {
                    SendMessageW(hwnd, LB_SETCURSEL, hit as usize, 0);
                    if msg == WM_LBUTTONDOWN {
                        PostMessageW(edit as HWND, CHOOSE, 0, hwnd as isize);
                    }
                }
                0
            }
            _ => DefSubclassProc(hwnd, msg, wp, lp),
        }
    }
}
