//! The toolbar and the outer frame stay in Slint. The document is a single
//! Unicode RichEdit child, with native selection, scrolling, IME and undo.
mod document;
mod events;
mod ime;
mod lines;
mod stream;

use crate::{App, Palette, platform::note_common};
use events::Hooks;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::ComponentHandle;
use std::{
    cell::{Cell, RefCell},
    ptr::null_mut,
    rc::Rc,
    sync::OnceLock,
};
use windows::Win32::UI::Controls::RichEdit as re;
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
    UI::{
        Controls::{EM_EMPTYUNDOBUFFER, EM_SETRECT},
        Input::KeyboardAndMouse::{GetFocus, SetFocus},
        WindowsAndMessaging::*,
    },
};

#[derive(Clone, Copy)]
struct Control(HWND);

impl Control {
    fn create(parent: HWND) -> Result<Self, String> {
        // The class remains registered for the lifetime of our process.
        static LOADED: OnceLock<bool> = OnceLock::new();
        if !*LOADED.get_or_init(|| unsafe {
            !LoadLibraryExW(
                windows_sys::w!("Msftedit.dll"),
                null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
            .is_null()
        }) {
            return Err("无法载入 Windows 富文本控件".into());
        }
        let styles = WS_CHILD
            | WS_VSCROLL
            | re::ES_NOOLEDRAGDROP
            | re::ES_SAVESEL
            | (ES_MULTILINE | ES_WANTRETURN | ES_AUTOVSCROLL | ES_NOHIDESEL) as u32;
        // SAFETY: The parent belongs to our UI thread. No caller-owned
        // pointer is passed to (or retained by) the system class.
        let hwnd = unsafe {
            // GDI text and background writes have no usable alpha channel.
            // Give RichEdit its own opaque surface so the transparent Slint
            // parent cannot add desktop colours to the paper or the text.
            CreateWindowExW(
                WS_EX_LAYERED,
                re::MSFTEDIT_CLASS.0,
                windows_sys::w!(""),
                styles,
                0,
                0,
                1,
                1,
                parent,
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        if hwnd.is_null() {
            return Err("无法创建便签编辑器".into());
        }
        // SAFETY: the RichEdit child is ours and has not been shown yet.
        if unsafe { SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA) } == 0 {
            unsafe { DestroyWindow(hwnd) };
            return Err("无法初始化便签正文图层".into());
        }
        let control = Self(hwnd);
        control.send(re::EM_SETUIANAME, 0, windows_sys::w!("便签正文") as isize);
        control.send(re::EM_EXLIMITTEXT, 0, stream::MAX as isize);
        control.send(re::EM_AUTOURLDETECT, 0, 0);
        control.defaults();
        Ok(control)
    }

    fn send(self, msg: u32, wp: usize, lp: isize) -> isize {
        // SAFETY: All messages here run synchronously on the UI thread.
        // Call sites keep each message's typed buffers alive until return.
        unsafe { SendMessageW(self.0, msg, wp, lp) }
    }

    fn mirror(self, dst: Control, (fg, bg): (u32, u32)) -> Result<(), String> {
        let bytes = self.save()?;
        let sel = dst.selection();
        let mut scroll = windows_sys::Win32::Foundation::POINT::default();
        dst.send(re::EM_GETSCROLLPOS, 0, (&raw mut scroll) as isize);
        let mask = dst.send(re::EM_SETEVENTMASK, 0, 0);
        let result = dst.load(&bytes);
        dst.colors(fg, bg);
        let len = dst.text().len();
        dst.select(sel.start.min(len)..sel.end.min(len));
        dst.send(re::EM_SETSCROLLPOS, 0, (&raw const scroll) as isize);
        dst.send(EM_EMPTYUNDOBUFFER, 0, 0);
        dst.send(re::EM_SETEVENTMASK, 0, mask);
        result
    }

    fn layout(self, bounds: [f32; 4], scale: f32, paper: bool) -> Result<(), String> {
        // Includes previously hidden editors and transfers to the paper HWND,
        // which may already own focus and receive no new WM_SETFOCUS.
        ime::ensure_context(self.0);
        let [x, y, w, h] = bounds.map(|v| (v * scale).round() as i32);
        let mut rect = RECT::default();
        unsafe {
            if SetWindowPos(
                self.0,
                HWND_TOP,
                x,
                y,
                w.max(1),
                h.max(1),
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            ) == 0
                || GetClientRect(self.0, &mut rect) == 0
            {
                return Err("无法定位便签编辑器".into());
            }
        }
        let [left, top, bottom] = if paper {
            [18., 11., 4.]
        } else {
            [14., 10., 10.]
        }
        .map(|n| (n * scale).round() as i32);
        rect.left = left;
        rect.top = top;
        rect.right = (rect.right - rect.left).max(rect.left + 1);
        rect.bottom = (rect.bottom - bottom).max(rect.top + 1);
        // Reflow immediately so hit testing works before the next paint,
        // including right after a resize or transfer between windows.
        self.send(EM_SETRECT, 0, (&raw const rect) as isize);
        // A layered RichEdit can otherwise retain the previous window's
        // background in the margins outside its new formatting rectangle.
        unsafe {
            windows_sys::Win32::Graphics::Gdi::InvalidateRect(self.0, null_mut(), 1);
        }
        Ok(())
    }
}

// Slint draws the fold. Exclude its outer triangle from both painting and
// hit-testing so the real desktop shows through, including while resizing.
fn clip_paper(parent: HWND, size: slint::PhysicalSize, scale: f32, metrics: crate::Metrics) {
    use windows_sys::Win32::{Foundation::POINT, Graphics::Gdi::*};
    let (w, h) = (size.width as i32, size.height as i32);
    let corner = (metrics.get_paper_fold_size() * scale).round() as i32;
    if w <= corner || h <= corner {
        return;
    }
    let triangle = [
        POINT {
            x: w - corner,
            y: h,
        },
        POINT {
            x: w,
            y: h - corner,
        },
        POINT { x: w, y: h },
    ];
    let radius = metrics.get_paper_radius() * scale;
    // SAFETY: parent is the owned UI-thread paper HWND. SetWindowRgn
    // transfers ownership of the combined shape to Windows only on success.
    unsafe {
        let paper = super::window::frame_region(w, h, radius);
        if paper.is_null() {
            return;
        }
        let cut = CreatePolygonRgn(triangle.as_ptr(), 3, WINDING);
        if !cut.is_null() {
            CombineRgn(paper, paper, cut, RGN_DIFF);
            DeleteObject(cut);
        }
        super::window::apply_region(parent, paper);
    }
}

struct Pane {
    hooks: Rc<Hooks>,
    theme_key: Option<(bool, bool, bool)>,
    added_clip: bool,
    paper_size: Option<(slint::PhysicalSize, f32)>,
}

impl Pane {
    fn create(parent: HWND, ui: &App, initial: &[u8]) -> Result<Self, String> {
        let edit = Control::create(parent)?;
        if let Err(e) = edit.load(initial) {
            unsafe {
                DestroyWindow(edit.0);
            }
            return Err(e);
        }
        let hooks = Hooks::attach(ui.as_weak(), parent, edit)?;
        // Prevent a repaint of the software-rendered frame from drawing over
        // the document. Hidden children have no clipping region.
        let style = unsafe { GetWindowLongPtrW(parent, GWL_STYLE) };
        let added_clip = style & WS_CLIPCHILDREN as isize == 0;
        if added_clip {
            unsafe {
                SetWindowLongPtrW(parent, GWL_STYLE, style | WS_CLIPCHILDREN as isize);
            }
        }
        Ok(Self {
            hooks,
            theme_key: None,
            added_clip,
            paper_size: None,
        })
    }

    fn theme(&mut self, ui: &App, edit: Control, dark: bool, paper: bool) {
        self.hooks.paper.set(paper);
        // The native editor is painted before Slint dispatches property changes.
        // Read the applied backdrop from this window, including solid fallback.
        let glass = ui.get_frost_active();
        if self.theme_key == Some((dark, paper, glass)) {
            return;
        }
        let bgr = |c: slint::Color| u32::from_le_bytes([c.red(), c.green(), c.blue(), 0]);
        let palette = ui.global::<Palette>();
        self.hooks.dark.set(dark);
        self.hooks.pin_color.set(bgr(palette.get_pin_red()));
        self.hooks.hint_color.set(bgr(if paper {
            palette.get_paper_muted()
        } else {
            palette.get_subtle()
        }));
        edit.send(re::EM_SETEVENTMASK, 0, 0);
        let colors = if paper {
            let background = if glass {
                palette.get_paper_glass()
            } else {
                palette.get_paper()
            };
            (bgr(palette.get_paper_text()), bgr(background))
        } else {
            let background = if glass {
                palette.get_writing_glass()
            } else {
                palette.get_writing()
            };
            (bgr(palette.get_text()), bgr(background))
        };
        self.hooks.palette.set(colors);
        edit.colors(colors.0, colors.1);
        if self.theme_key.is_none() {
            edit.select(0..0);
            edit.send(EM_EMPTYUNDOBUFFER, 0, 0);
        }
        self.theme_key = Some((dark, paper, glass));
        edit.send(
            re::EM_SETEVENTMASK,
            0,
            (re::ENM_CHANGE | re::ENM_SELCHANGE) as isize,
        );
    }
}

impl Drop for Pane {
    fn drop(&mut self) {
        let parent = self.hooks.parent.get();
        self.hooks.detach();
        if self.added_clip && !parent.is_null() {
            unsafe {
                let style = GetWindowLongPtrW(parent, GWL_STYLE);
                SetWindowLongPtrW(parent, GWL_STYLE, style & !(WS_CLIPCHILDREN as isize));
            }
        }
    }
}

#[derive(Default)]
pub struct Editor {
    pane: Option<Pane>,
    launcher: Option<Pane>,
    pin: Cell<Option<usize>>,
    clocks: Rc<[(usize, String, String)]>,
    // Winit can replace the host HWND when showing a hidden panel. Restore
    // from the last successful snapshot, never from an in-flight disk write.
    saved: RefCell<Option<Vec<u8>>>,
}

impl Editor {
    pub fn set_clocks(&mut self, values: Vec<(usize, String, String)>) {
        if self.clocks.as_ref() == values {
            return;
        }
        self.clocks = values.into();
        for pane in self.pane.iter().chain(self.launcher.iter()) {
            pane.hooks.set_clocks(self.clocks.clone());
        }
    }
    pub fn set_pin(&self, index: Option<usize>) {
        self.pin.set(index);
        for pane in self.pane.iter().chain(self.launcher.iter()) {
            pane.hooks.set_pin(index);
        }
    }

    pub fn is_composing(&self) -> bool {
        self.pane
            .iter()
            .chain(self.launcher.iter())
            .any(|p| p.hooks.composing.get())
    }

    // Only for explicit window transitions. Never move focus for an autosave.
    pub fn finish_input(&self) {
        for pane in self.pane.iter().chain(self.launcher.iter()) {
            pane.hooks.release_input();
        }
    }

    pub fn sync_views(&self) -> Result<(), String> {
        if let Some(p) = &self.launcher {
            p.hooks.sync()?;
        }
        if let Some(p) = &self.pane {
            p.hooks.sync()?;
        }
        Ok(())
    }

    pub fn close_launcher(&mut self) -> Result<(), String> {
        let Some(launcher) = &self.launcher else {
            return Ok(());
        };
        // Closing the mirror must not interrupt typing in the desktop view.
        launcher.hooks.release_input();
        launcher.hooks.sync()?;
        self.launcher = None;
        Ok(())
    }

    pub fn show_launcher(&mut self, ui: &App, bounds: [f32; 4], focus: bool) -> Result<(), String> {
        let window = ui.window();
        let handle = window.window_handle();
        let RawWindowHandle::Win32(raw) =
            handle.window_handle().map_err(|_| "窗口未就绪")?.as_raw()
        else {
            return Err("窗口未就绪".into());
        };
        let parent = raw.hwnd.get() as HWND;
        if self
            .launcher
            .as_ref()
            .is_none_or(|v| v.hooks.parent.get() != parent || v.hooks.edit().is_none())
        {
            self.close_launcher()?;
            let bytes = self.snapshot()?;
            let replica = Pane::create(parent, ui, &bytes)?;
            replica.hooks.set_pin(self.pin.get());
            let desk = &self.pane.as_ref().ok_or("便签尚未打开")?.hooks;
            replica.hooks.peer.replace(Rc::downgrade(desk));
            desk.peer.replace(Rc::downgrade(&replica.hooks));
            self.launcher = Some(replica);
        }
        let pane = self.launcher.as_mut().unwrap();
        let edit = pane.hooks.edit().ok_or("窗口未就绪")?;
        pane.theme(ui, edit, ui.global::<Palette>().get_dark(), false);
        edit.layout(bounds, window.scale_factor(), false)?;
        pane.hooks.set_clocks(self.clocks.clone());
        if focus {
            unsafe {
                SetFocus(edit.0);
            }
        }
        Ok(())
    }

    pub fn show(
        &mut self,
        ui: &App,
        host: &slint::Window,
        bounds: [f32; 4],
        dark: bool,
        initial: Option<&[u8]>,
        focus: bool,
    ) -> Result<(), String> {
        if !ui.get_detached() {
            self.close_launcher()?;
        }
        let window = host.window_handle();
        let Ok(handle) = window.window_handle() else {
            return Err("便签窗口未就绪".into());
        };
        let RawWindowHandle::Win32(raw) = handle.as_raw() else {
            return Err("便签窗口未就绪".into());
        };
        let parent = raw.hwnd.get() as HWND;
        if let Some(pane) = self.pane.as_mut()
            && pane.hooks.edit().is_some()
            && pane.hooks.parent.get() != parent
        {
            let old = pane.hooks.parent.get();
            pane.hooks.move_to(parent)?;
            // Prevent the software window surface from obscuring native text.
            unsafe {
                if pane.added_clip && !old.is_null() {
                    let style = GetWindowLongPtrW(old, GWL_STYLE);
                    SetWindowLongPtrW(old, GWL_STYLE, style & !(WS_CLIPCHILDREN as isize));
                }
                let style = GetWindowLongPtrW(parent, GWL_STYLE);
                pane.added_clip = style & WS_CLIPCHILDREN as isize == 0;
                if pane.added_clip {
                    SetWindowLongPtrW(parent, GWL_STYLE, style | WS_CLIPCHILDREN as isize);
                }
            }
        }
        if self
            .pane
            .as_ref()
            .is_none_or(|pane| pane.hooks.edit().is_none())
        {
            self.pane = None;
            let initial = initial
                .or(self.saved.get_mut().as_deref())
                .ok_or("便签正文未载入")?;
            let pane = Pane::create(parent, ui, initial)?;
            pane.hooks.set_pin(self.pin.get());
            self.pane = Some(pane);
        }
        let pane = self.pane.as_mut().ok_or("便签尚未打开")?;
        let edit = pane.hooks.edit().ok_or("便签尚未打开")?;
        let paper_size = ui
            .get_detached()
            .then(|| (host.size(), host.scale_factor()));
        if let Some((size, scale)) = paper_size
            && pane.paper_size != paper_size
        {
            clip_paper(parent, size, scale, ui.global::<crate::Metrics>());
        }
        pane.paper_size = paper_size;
        pane.theme(ui, edit, dark, ui.get_detached());
        edit.layout(bounds, host.scale_factor(), ui.get_detached())?;
        pane.hooks.set_clocks(self.clocks.clone());
        unsafe {
            if focus && GetFocus() != edit.0 {
                SetFocus(edit.0);
            } else if !focus && !ui.get_detached() && ui.get_tool_focus() >= 0 {
                pane.hooks.wants_focus.set(false);
                if GetFocus() == edit.0 {
                    SetFocus(parent);
                }
            }
        }
        Ok(())
    }

    pub fn hide(&mut self, _: &App) {
        let Some(pane) = &mut self.pane else { return };
        if pane.paper_size.take().is_some() && !pane.hooks.parent.get().is_null() {
            // The folded tab has its own shape. Remove the paper cutout.
            unsafe {
                windows_sys::Win32::Graphics::Gdi::SetWindowRgn(
                    pane.hooks.parent.get(),
                    null_mut(),
                    1,
                );
            }
        }
        if let Some(edit) = pane.hooks.edit() {
            pane.hooks.wants_focus.set(false);
            unsafe {
                if GetFocus() == edit.0 {
                    SetFocus(pane.hooks.parent.get());
                }
                ShowWindow(edit.0, SW_HIDE);
            }
        }
    }

    fn edit(&self) -> Option<Control> {
        if let Some(p) = &self.launcher
            && (p.hooks.changed.get() || p.hooks.wants_focus.get())
            && let Some(edit) = p.hooks.edit()
        {
            return Some(edit);
        }
        self.pane.as_ref()?.hooks.edit()
    }

    fn ready(&self) -> Result<Control, String> {
        if self.is_composing() {
            return Err("请先完成输入法组字".into());
        }
        self.edit().ok_or_else(|| "便签尚未打开".into())
    }

    pub fn focus(&self) {
        if let Some(edit) = self.pane.as_ref().and_then(|p| p.hooks.edit()) {
            unsafe {
                SetFocus(edit.0);
            }
        }
    }

    pub fn command(&mut self, _: &App, op: &str) -> Result<(), String> {
        let edit = self.ready()?;
        unsafe {
            SetFocus(edit.0);
        }
        edit.command(op)?;
        if op != "copy" && self.launcher.is_some() {
            for pane in self.pane.iter().chain(self.launcher.iter()) {
                if pane.hooks.edit().is_some_and(|e| e.0 == edit.0) {
                    pane.hooks.changed.set(true);
                }
            }
        }
        Ok(())
    }

    pub fn paragraphs(&self) -> Option<(Vec<String>, usize)> {
        let e = self.ready().ok()?;
        let text = e.text();
        let pos = e.selection().start.min(text.len());
        Some((
            text.split(|&c| c == 13)
                .map(String::from_utf16_lossy)
                .collect(),
            text[..pos].iter().filter(|&&c| c == 13).count(),
        ))
    }
    pub fn go_to(&self, index: usize) {
        if let Ok(e) = self.ready() {
            let t = e.text();
            if let Some(pos) = std::iter::once(0)
                .chain(
                    t.iter()
                        .enumerate()
                        .filter_map(|(i, c)| (*c == 13).then_some(i + 1)),
                )
                .nth(index)
            {
                e.select(pos..pos);
                e.send(windows_sys::Win32::UI::Controls::EM_SCROLLCARET, 0, 0);
            }
        }
    }
    pub fn append(&mut self, text: &str) -> Result<(), String> {
        let edit = self.ready()?;
        let old = edit.text();
        let end = old.len();
        let value = if end == 0 || old.last() == Some(&13) {
            text.to_owned()
        } else {
            format!("\r{text}")
        };
        if end + value.encode_utf16().count() > stream::MAX {
            return Err(stream::TOO_LARGE.into());
        }
        edit.select(end..end);
        edit.replace(&value);
        edit.send(windows_sys::Win32::UI::Controls::EM_SCROLLCARET, 0, 0);
        if !edit
            .text()
            .ends_with(&text.encode_utf16().collect::<Vec<_>>())
        {
            return Err("无法追加便签".into());
        }
        Ok(())
    }
    pub fn make_task(&self, index: usize) {
        self.go_to(index);
        if let Ok(e) = self.ready() {
            e.replace("☐ ");
        }
    }

    pub fn snapshot(&self) -> Result<Vec<u8>, String> {
        self.sync_views()?;
        let data = self.ready()?.save().inspect_err(|_| {
            self.saved.take();
        })?;
        self.saved.replace(Some(data.clone()));
        Ok(data)
    }

    pub fn length(&self) -> usize {
        self.edit().map_or(0, |edit| {
            note_common::length(&String::from_utf16_lossy(&edit.text()))
        })
    }

    pub fn active(&self) -> i32 {
        self.edit().map_or(0, Control::active)
    }
}

#[cfg(test)]
mod tests;
