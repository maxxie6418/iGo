//! Bridge Win32 notifications to the Slint controller without re-entering
//! a mutable controller borrow during SendMessageW or SetFocus.
mod clocks;
mod menu;
mod pin;
mod slash;

use super::{App, Control, ime, re, stream};
use std::{
    cell::Cell,
    ptr::null_mut,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::{self, InvalidateRect},
    UI::{
        Controls::{EM_GETRECT, EM_REPLACESEL, EM_UNDO, NMHDR},
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::*,
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

pub(super) struct Hooks {
    ui: slint::Weak<App>,
    pub(super) parent: Cell<HWND>,
    child: Cell<HWND>,
    moved: Cell<bool>,
    pub(super) paper: Cell<bool>,
    pub(super) peer: std::cell::RefCell<std::rc::Weak<Hooks>>,
    pub(super) changed: Cell<bool>,
    pub(super) palette: Cell<(u32, u32)>,
    receiving: Cell<bool>,
    pub(super) composing: Cell<bool>,
    pub(super) wants_focus: Cell<bool>,
    swallow: Cell<u16>,
    slash: slash::Picker,
    menu: Cell<Option<menu::Menu>>,
    pub(super) hint_color: Cell<u32>,
    pub(super) pin_color: Cell<u32>,
    pin: Cell<Option<usize>>,
    clocks: clocks::Clocks,
    pub(super) dark: Cell<bool>,
    hint_visible: Cell<bool>,
    pending: Arc<AtomicU8>,
}

impl Hooks {
    pub(super) fn attach(
        ui: slint::Weak<App>,
        parent: HWND,
        edit: Control,
    ) -> Result<Rc<Self>, String> {
        let hooks = Rc::new(Self {
            ui,
            parent: Cell::new(parent),
            child: Cell::new(edit.0),
            moved: Cell::new(false),
            paper: Cell::new(false),
            peer: Default::default(),
            changed: Cell::new(false),
            palette: Cell::new((0, 0)),
            receiving: Cell::new(false),
            composing: Cell::new(false),
            wants_focus: Cell::new(false),
            swallow: Cell::new(0),
            slash: Default::default(),
            menu: Cell::new(None),
            hint_color: Cell::new(0),
            pin_color: Cell::new(0),
            pin: Cell::new(None),
            clocks: Default::default(),
            dark: Cell::new(false),
            hint_visible: Cell::new(false),
            pending: Arc::default(),
        });
        for hwnd in [parent, edit.0] {
            let ptr = Rc::into_raw(hooks.clone());
            // Each installed subclass owns one strong reference until
            // explicit removal or WM_NCDESTROY, whichever comes first.
            if unsafe { SetWindowSubclass(hwnd, Some(subclass), ptr as usize, ptr as usize) } == 0 {
                unsafe {
                    drop(Rc::from_raw(ptr));
                }
                hooks.detach();
                return Err("无法接收便签输入事件".into());
            }
        }
        Ok(hooks)
    }

    pub(super) fn move_to(self: &Rc<Self>, target: HWND) -> Result<(), String> {
        let edit = self.edit().ok_or("便签编辑器未就绪")?;
        let old = self.parent.get();
        if old == target {
            return Ok(());
        }
        if self.composing.get() {
            return Err("请先完成输入法组字".into());
        }
        // Install the new parent's callback before transferring the child.
        // Both HWNDs belong to our UI thread. A failed transfer leaves the
        // original parent, child, selection and undo stack intact.
        self.slash.close();
        let ptr = Rc::into_raw(self.clone());
        unsafe {
            if SetWindowSubclass(target, Some(subclass), ptr as usize, ptr as usize) == 0 {
                drop(Rc::from_raw(ptr));
                return Err("无法连接桌面便签窗口".into());
            }
            if SetParent(edit.0, target).is_null() {
                self.remove(target);
                return Err("无法移动便签正文".into());
            }
        }
        self.moved.set(true);
        self.parent.set(target);
        if !old.is_null() {
            self.remove(old);
        }
        Ok(())
    }

    fn remove(&self, hwnd: HWND) {
        let ptr = self as *const Self;
        unsafe {
            if RemoveWindowSubclass(hwnd, Some(subclass), ptr as usize) != 0 {
                drop(Rc::from_raw(ptr));
            }
        }
    }

    pub(super) fn detach(&self) {
        self.slash.close();
        let parent = self.parent.replace(null_mut());
        let child = self.child.replace(null_mut());
        if !parent.is_null() {
            self.remove(parent);
        }
        if !child.is_null() {
            self.remove(child);
            unsafe {
                DestroyWindow(child);
            }
        }
    }

    pub(super) fn edit(&self) -> Option<Control> {
        let child = self.child.get();
        (!child.is_null()).then_some(Control(child))
    }

    pub(super) fn release_input(&self) {
        if self.composing.get()
            && let Some(edit) = self.edit()
            && unsafe { GetFocus() } == edit.0
        {
            // Let RichEdit and the current IME settle preedit synchronously
            // before we snapshot or destroy the child.
            self.wants_focus.set(false);
            unsafe {
                SetFocus(self.parent.get());
            }
        }
    }

    fn notify(&self, op: &'static str) {
        let _ = self
            .ui
            .upgrade_in_event_loop(move |ui| ui.invoke_command(op.into()));
    }

    // A single multi-line operation can emit many notifications. Changed
    // also updates the selection, so only post the strongest event once.
    fn refresh(&self, changed: bool) {
        // RichEdit may redraw only the glyphs or the selection. Remove any
        // old trailing line after a delete, reflow, undo or mirrored edit.
        if (self.pin.get().is_some() || !self.clocks.borrow().is_empty())
            && let Some(edit) = self.edit()
        {
            unsafe {
                InvalidateRect(edit.0, null_mut(), 0);
            }
        }
        if self.receiving.get() {
            return;
        }
        if changed && self.peer.borrow().strong_count() > 0 {
            self.changed.set(true);
        }
        let flag = if changed { 2 } else { 1 };
        if self.pending.fetch_max(flag, Ordering::Relaxed) != 0 {
            return;
        }
        let pending = self.pending.clone();
        let _ = self.ui.upgrade_in_event_loop(move |ui| {
            let op = if pending.swap(0, Ordering::Relaxed) == 2 {
                "note-changed"
            } else {
                "note-selection"
            };
            ui.invoke_command(op.into());
        });
    }

    // The inactive view has its own selection and scroll position. Do not
    // propagate its programmatic updates back into the active document.
    pub(super) fn sync(&self) -> Result<(), String> {
        if !self.changed.get() {
            return Ok(());
        }
        if let Some(peer) = self.peer.borrow().upgrade()
            && let (Some(src), Some(dst)) = (self.edit(), peer.edit())
        {
            if self.composing.get() || peer.composing.get() {
                return Err("请先完成输入法组字".into());
            }
            peer.receiving.set(true);
            let result = src.mirror(dst, peer.palette.get());
            peer.receiving.set(false);
            result?;
        }
        self.changed.set(false);
        Ok(())
    }

    fn error(&self, message: String) {
        let paper = self.paper.get();
        let _ = self.ui.upgrade_in_event_loop(move |ui| {
            if paper {
                ui.invoke_command(format!("desk-error-{message}").into());
            } else {
                ui.invoke_action("note-error".into(), message.into());
            }
        });
    }

    fn receive(&self, msg: u32, wp: usize, lp: isize) {
        if lp == 0 || self.composing.get() {
            return;
        }
        match msg {
            WM_COMMAND if lp as HWND == self.child.get() => match (wp >> 16) as u32 {
                EN_CHANGE => {
                    if self.hint_visible.replace(false)
                        || unsafe { GetWindowTextLengthW(lp as HWND) } == 0
                    {
                        unsafe {
                            InvalidateRect(lp as HWND, null_mut(), 1);
                        }
                    }
                    self.refresh(true);
                }
                EN_MAXTEXT => self.error(stream::TOO_LARGE.into()),
                _ => {}
            },
            WM_NOTIFY => {
                // SAFETY: All WM_NOTIFY structures start with NMHDR.
                let header = unsafe { (lp as *const NMHDR).read_unaligned() };
                if header.hwndFrom == self.child.get() && header.code == re::EN_SELCHANGE {
                    self.refresh(false);
                }
            }
            _ => {}
        }
    }

    fn paste(&self, edit: Control) {
        self.slash.close();
        if !self.composing.get()
            && let Err(message) = edit.paste()
        {
            self.error(message);
        }
    }

    fn key(&self, edit: Control, vk: u16, repeat: bool) -> bool {
        self.swallow.set(0);
        let down = |key: u16| unsafe { GetKeyState(key as i32) < 0 };
        let ctrl = down(VK_CONTROL);
        let shift = down(VK_SHIFT);
        if self.slash.is_open() {
            if !ctrl && !shift && !down(VK_MENU) && self.picker_key(edit, vk) {
                self.swallow.set(vk);
                return true;
            }
            if ctrl
                || down(VK_MENU)
                || matches!(
                    vk,
                    VK_LEFT
                        | VK_RIGHT
                        | VK_HOME
                        | VK_END
                        | VK_PRIOR
                        | VK_NEXT
                        | VK_DELETE
                        | VK_F6
                        | VK_F1
                        | VK_TAB
                        | VK_RETURN
                )
            {
                self.slash.close();
            }
        }
        if down(VK_MENU) {
            if vk != VK_RETURN {
                return false;
            }
            self.swallow.set(vk);
            return true;
        }
        let command = match vk {
            VK_F1 => Some("settings"),
            VK_OEM_COMMA if ctrl => Some("settings"),
            VK_ESCAPE => Some("back"),
            VK_TAB => Some("note-next"),
            VK_F6 => Some("note-tools"),
            VK_Q if ctrl => Some("quit"),
            VK_W if ctrl => Some("toggle"),
            _ => None,
        };
        if let Some(op) = command {
            if !repeat {
                if let Some(ui) = self.ui.upgrade()
                    && ui.get_detached()
                    && self.paper.get()
                {
                    match op {
                        "back" | "toggle" => self.notify("desk-close"),
                        "note-next" | "note-tools" => unsafe {
                            PostMessageW(edit.0, WM_CONTEXTMENU, edit.0 as usize, -1);
                        },
                        _ => self.notify(op),
                    }
                } else {
                    self.notify(op);
                }
            }
        } else if (ctrl && vk == VK_V) || (shift && vk == VK_INSERT) {
            self.paste(edit);
        } else if ctrl && (matches!(vk, VK_B | VK_I | VK_U | VK_OEM_5) || (shift && vk == VK_X)) {
            if !repeat {
                self.run_menu_item(
                    edit,
                    match vk {
                        VK_B => "bold",
                        VK_I => "italic",
                        VK_X => "strike",
                        VK_OEM_5 => "clear",
                        _ => "underline",
                    },
                );
            }
        } else if vk != VK_RETURN || shift || !edit.enter(ctrl) {
            return false;
        }
        // TranslateMessage can post a WM_CHAR even if we consume WM_KEYDOWN.
        self.swallow.set(vk);
        true
    }

    // Multiline RichEdit has no native cue banner. Paint only the empty
    // surface, leaving the hint out of selection, undo, copy and RTF.
    fn hint(&self, edit: Control) {
        use Gdi::*;
        if self.composing.get() || unsafe { GetWindowTextLengthW(edit.0) } != 0 {
            return;
        }
        let mut rect = RECT::default();
        edit.send(EM_GETRECT, 0, (&raw mut rect) as isize);
        // SAFETY: Restore the borrowed DC before releasing the temporary font.
        unsafe {
            let dc = GetDC(edit.0);
            if dc.is_null() {
                return;
            }
            let dpi = GetDpiForWindow(edit.0);
            let font = CreateFontW(
                -((15 * dpi + 48) as i32 / 96),
                0,
                0,
                0,
                FW_NORMAL as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                0,
                0,
                CLEARTYPE_QUALITY as u32,
                0,
                windows_sys::w!("Microsoft YaHei UI"),
            );
            if !font.is_null() {
                let old = SelectObject(dc, font);
                let color = SetTextColor(dc, self.hint_color.get());
                let mode = SetBkMode(dc, TRANSPARENT as i32);
                rect.top += (dpi / 48) as i32;
                DrawTextW(
                    dc,
                    windows_sys::w!("写点什么…"),
                    -1,
                    &mut rect,
                    DT_SINGLELINE | DT_NOPREFIX,
                );
                self.hint_visible.set(true);
                SetBkMode(dc, mode);
                SetTextColor(dc, color);
                SelectObject(dc, old);
                DeleteObject(font);
            }
            ReleaseDC(edit.0, dc);
        }
    }

    fn input(&self, edit: Control, msg: u32, wp: usize, lp: isize) -> bool {
        match msg {
            WM_SETFOCUS => {
                ime::ensure_context(edit.0);
                if let Some(other) = self.peer.borrow().upgrade() {
                    other.wants_focus.set(false);
                }
                self.wants_focus.set(true);
                self.refresh(false);
                let child = edit.0 as usize;
                // A click in the native view leaves Slint's F6 toolbar.
                // A later F6 may already have moved focus back to the host.
                let _ = self.ui.upgrade_in_event_loop(move |ui| {
                    if unsafe { GetFocus() } as usize == child {
                        ui.set_tool_focus(-1);
                        ime::ensure_context(child as HWND);
                    }
                });
            }
            WM_IME_STARTCOMPOSITION => {
                self.slash.hide();
                self.swallow.set(0);
                self.composing.set(true);
                unsafe {
                    InvalidateRect(edit.0, null_mut(), 1);
                }
            }
            WM_IME_ENDCOMPOSITION | WM_KILLFOCUS => {
                if msg == WM_KILLFOCUS {
                    self.slash.close();
                }
                self.swallow.set(0);
            }
            WM_PASTE | re::EM_PASTESPECIAL => {
                self.paste(edit);
                return true;
            }
            WM_DROPFILES => return true,
            WM_CHAR if self.swallow.replace(0) != 0 => return true,
            WM_CHAR if wp == 22 => {
                self.paste(edit);
                return true;
            }
            _ if self.composing.get() => {}
            WM_CHAR if wp == 32 && self.markdown(edit) => return true,
            WM_RBUTTONDOWN => {
                self.slash.close();
                unsafe {
                    SetFocus(edit.0);
                }
                return true;
            }
            WM_RBUTTONUP | WM_CONTEXTMENU => {
                self.slash.close();
                self.context_menu(edit, msg, lp);
                return true;
            }
            slash::CHOOSE => {
                self.choose(edit, Some(lp as HWND));
                return true;
            }
            WM_VSCROLL | WM_MOUSEWHEEL | WM_SHOWWINDOW | WM_SIZE => self.slash.close(),
            // Keep the host's web-search shortcut out of the editor.
            WM_SYSKEYDOWN | WM_SYSKEYUP | WM_SYSCHAR if wp == VK_RETURN as usize => return true,
            WM_KEYDOWN => return self.key(edit, wp as u16, lp & (1 << 30) != 0),
            WM_KEYUP if self.swallow.get() == wp as u16 => self.swallow.set(0),
            WM_LBUTTONDOWN => {
                self.slash.close();
                let pt = POINT {
                    x: lp as i16 as i32,
                    y: (lp >> 16) as i16 as i32,
                };
                if let Some(id) = self.clock_at(edit, pt) {
                    let op = if self.paper.get() {
                        format!("alarm:edit:{id}")
                    } else {
                        let mut point = pt;
                        unsafe {
                            Gdi::MapWindowPoints(edit.0, self.parent.get(), &mut point, 1);
                        }
                        format!("alarm:main-edit:{}:{}:{id}", point.x, point.y)
                    };
                    let _ = self
                        .ui
                        .upgrade_in_event_loop(move |ui| ui.invoke_command(op.into()));
                    return true;
                }
                if edit.click(pt).is_some() {
                    unsafe {
                        SetFocus(edit.0);
                    }
                    return true;
                }
            }
            _ => {}
        }
        false
    }
}

unsafe extern "system" fn subclass(
    hwnd: HWND,
    msg: u32,
    wp: usize,
    lp: isize,
    _: usize,
    data: usize,
) -> isize {
    // SAFETY: SetWindowSubclass holds a reference. Pin another for the
    // duration of this callback in case a nested message removes either hook.
    let state = unsafe {
        let ptr = data as *const Hooks;
        Rc::increment_strong_count(ptr);
        Rc::from_raw(ptr)
    };
    if msg == WM_NCDESTROY {
        if state.parent.get() == hwnd {
            state.parent.set(null_mut());
        }
        if state.child.get() == hwnd {
            state.slash.close();
            state.child.set(null_mut());
        }
        state.remove(hwnd);
    } else if hwnd == state.parent.get() {
        state.receive(msg, wp, lp);
    } else if hwnd == state.child.get() {
        if wp == 0
            && lp != 0
            && matches!(msg, WM_MEASUREITEM | WM_DRAWITEM)
            && let Some(menu) = state.menu.get()
            && unsafe { menu.paint_message(msg, lp) }
        {
            return 1;
        }
        if state.input(Control(hwnd), msg, wp, lp) {
            return 0;
        }
    }
    let result = unsafe { DefSubclassProc(hwnd, msg, wp, lp) };
    // RichEdit may commit or discard marked text during either message.
    // Mirror only the resulting document, including after cancellation.
    if state.child.get() == hwnd && matches!(msg, WM_IME_ENDCOMPOSITION | WM_KILLFOCUS) {
        if state.composing.replace(false) {
            unsafe {
                InvalidateRect(hwnd, null_mut(), 1);
            }
            state.refresh(true);
        }
        if msg == WM_KILLFOCUS
            && let Err(e) = state.sync()
        {
            state.error(e);
        }
    }
    if state.child.get() == hwnd
        && !state.composing.get()
        && (matches!(msg, WM_CHAR | WM_IME_ENDCOMPOSITION)
            || (msg == WM_KEYDOWN && wp as u16 == VK_BACK))
    {
        state
            .slash
            .update(Control(hwnd), msg == WM_CHAR && wp == b'/' as usize);
    }
    // Some RichEdit builds keep the old WM_COMMAND destination after
    // SetParent. Observe mutations at the child as well. The shared queue
    // coalesces these with any actual EN_CHANGE / EN_SELCHANGE notifications.
    if state.moved.get() && state.child.get() == hwnd && !state.composing.get() {
        match msg {
            WM_CHAR
            | WM_UNDO
            | EM_UNDO
            | re::EM_REDO
            | EM_REPLACESEL
            | WM_CLEAR
            | WM_CUT
            | WM_CONTEXTMENU => state.refresh(true),
            WM_KEYDOWN if matches!(wp as u16, VK_DELETE | VK_BACK) => state.refresh(true),
            WM_LBUTTONUP | WM_KEYUP => state.refresh(false),
            _ => {}
        }
    }
    if msg == WM_PAINT && state.child.get() == hwnd {
        state.hint(Control(hwnd));
    }
    if matches!(msg, WM_PAINT | WM_PRINTCLIENT) && state.child.get() == hwnd {
        if let Some(index) = state.pin.get() {
            pin::paint(Control(hwnd), index, state.pin_color.get(), wp as Gdi::HDC);
        }
        state.paint_clocks(Control(hwnd), wp as Gdi::HDC);
    }
    // With auto-hide disabled, reactivation may initially focus the top-level
    // HWND. Restore the document only when it owned focus before deactivation.
    if msg == WM_SETFOCUS
        && state.parent.get() == hwnd
        && state.wants_focus.get()
        && let Some(edit) = state.edit()
        && wp as HWND != edit.0
        && unsafe {
            GetFocus() == hwnd && GetForegroundWindow() == hwnd && IsWindowVisible(edit.0) != 0
        }
    {
        unsafe {
            SetFocus(edit.0);
        }
    }
    result
}
