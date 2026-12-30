//! The winit loop dispatches messages for every HWND on the UI thread, including
//! this hidden one. Hiding or recreating the Slint surface leaves it intact.
use super::endpoint::{Endpoint, SHOW};
use crate::App;
use slint::{ComponentHandle, Weak};
use std::{
    cell::Cell,
    mem::size_of,
    ptr::{null, null_mut},
    rc::Rc,
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, POINT},
        UI::{Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

const TRAY: u32 = WM_APP + 2;
const PANEL_INACTIVE: u32 = WM_APP + 3;
// Paired with RunningApp.cs. Reuse the tray's normal, deferred quit path even
// when a background login has never created the launcher window.
const QUIT_FOR_UPDATE: u32 = WM_APP + 4;

// WM_ACTIVATEAPP alone misses transfers between windows on the same thread.
// Pass only the resident HWND. Defer all UI work until activation settles.
unsafe extern "system" fn activation(
    hwnd: HWND,
    msg: u32,
    wp: usize,
    lp: isize,
    id: usize,
    resident: usize,
) -> isize {
    unsafe {
        match msg {
            WM_ACTIVATE if (wp & 0xffff) == WA_INACTIVE as usize => {
                PostMessageW(resident as HWND, PANEL_INACTIVE, 0, 0);
            }
            WM_NCDESTROY => {
                RemoveWindowSubclass(hwnd, Some(activation), id);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}
const ICON_ID: u32 = 1;
const SHORTCUTS: [(&str, HOT_KEY_MODIFIERS, VIRTUAL_KEY); 4] = [
    ("Ctrl+Shift+Space", MOD_CONTROL | MOD_SHIFT, VK_SPACE),
    ("Alt+Space", MOD_ALT, VK_SPACE),
    ("Ctrl+Alt+Space", MOD_CONTROL | MOD_ALT, VK_SPACE),
    ("Ctrl+Alt+K", MOD_CONTROL | MOD_ALT, VK_K),
];

pub fn shortcut_names() -> [&'static str; SHORTCUTS.len()] {
    SHORTCUTS.map(|s| s.0)
}

struct State {
    ui: Weak<App>,
    taskbar_created: u32,
    tray: Cell<bool>,
    shortcut: Cell<Option<i32>>,
}

impl State {
    // Defer commands to avoid re-entering Slint from a native window procedure.
    fn command(&self, name: &'static str) -> bool {
        self.ui
            .upgrade_in_event_loop(move |ui| ui.invoke_command(name.into()))
            .is_ok()
    }
}

pub struct Resident {
    endpoint: Endpoint,
    state: Rc<State>,
}

impl Resident {
    pub fn start(ui: &App, shortcut: &str, endpoint: Endpoint) -> Result<Self, String> {
        let state = Rc::new(State {
            ui: ui.as_weak(),
            taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
            tray: Cell::new(false),
            shortcut: Cell::new(None),
        });
        let hwnd = endpoint.hwnd;
        // Keep one reference with the subclass through WM_NCDESTROY.
        let data = Rc::into_raw(state.clone());
        let installed = unsafe { SetWindowSubclass(hwnd, Some(dispatch), 1, data as usize) };
        if installed == 0 {
            unsafe { drop(Rc::from_raw(data)) };
            return Err("无法监听 iGo 驻留窗口".into());
        }
        let resident = Self { endpoint, state };
        // Conflicts are recoverable from settings. The caller checks both
        // active flags before allowing the only visible window to hide.
        #[cfg(test)]
        if shortcut == "passive-preview" {
            return Ok(resident);
        }
        #[cfg(test)]
        if shortcut == "isolated-probe" {
            if unsafe { RegisterHotKey(hwnd, 24, MOD_NOREPEAT, VK_F24.into()) } == 0 {
                return Err("独立测试键 F24 已被占用".into());
            }
            resident.state.shortcut.set(Some(24));
            return Ok(resident);
        }
        let _ = resident.change_shortcut(shortcut);
        resident.state.tray.set(add_icon(hwnd));
        Ok(resident)
    }

    pub fn watch_activation(&self, ui: &App) {
        if let Some(panel) = super::handle(ui) {
            unsafe {
                SetWindowSubclass(panel, Some(activation), 1, self.endpoint.hwnd as usize);
            }
        }
    }

    pub fn shortcut_active(&self) -> bool {
        self.state.shortcut.get().is_some()
    }

    pub fn tray_active(&self) -> bool {
        self.state.tray.get()
    }

    pub fn change_shortcut(&self, shortcut: &str) -> Result<(), String> {
        let hwnd = self.endpoint.hwnd;
        let next = reserve_shortcut(
            self.state.shortcut.get(),
            shortcut,
            |id, modifiers, key| unsafe { RegisterHotKey(hwnd, id, modifiers, key.into()) != 0 },
            |id| unsafe { UnregisterHotKey(hwnd, id) != 0 },
        )?;
        self.state.shortcut.set(Some(next));
        Ok(())
    }
}

// Distinct IDs allow reserving a new key before releasing the old one.
// Queued WM_HOTKEY events for the previous ID are ignored.
fn reserve_shortcut(
    old: Option<i32>,
    shortcut: &str,
    register: impl FnOnce(i32, HOT_KEY_MODIFIERS, VIRTUAL_KEY) -> bool,
    mut unregister: impl FnMut(i32) -> bool,
) -> Result<i32, String> {
    let (next, modifiers, key) = if let Some((index, &(_, mods, key))) =
        SHORTCUTS.iter().enumerate().find(|(_, s)| s.0 == shortcut)
    {
        (index as i32 + 1, mods, key)
    } else {
        let (flags, key) = crate::platform::hotkeys::parse(shortcut).ok_or("不支持此快捷键")?;
        let mut mods = 0;
        if flags & 1 != 0 {
            mods |= MOD_CONTROL;
        }
        if flags & 2 != 0 {
            mods |= MOD_ALT;
        }
        if flags & 4 != 0 {
            mods |= MOD_SHIFT;
        }
        (
            1000 + (flags as i32) * 128 + i32::from(key),
            mods,
            u16::from(key),
        )
    };
    if old == Some(next) {
        return Ok(next);
    }
    if !register(next, modifiers | MOD_NOREPEAT, key) {
        return Err(format!("{shortcut} 已被占用或不可用，请选择其他快捷键"));
    }
    if let Some(old) = old
        && !unregister(old)
    {
        unregister(next);
        return Err("无法释放原快捷键，请稍后重试".into());
    }
    Ok(next)
}

impl Drop for Resident {
    fn drop(&mut self) {
        let hwnd = self.endpoint.hwnd;
        unsafe {
            if let Some(id) = self.state.shortcut.take() {
                UnregisterHotKey(hwnd, id);
            }
            if self.state.tray.take() {
                Shell_NotifyIconW(NIM_DELETE, &icon_data(hwnd));
            }
        }
        // Endpoint destroys the HWND on the creating thread and releases the mutex.
    }
}

unsafe extern "system" fn dispatch(
    hwnd: HWND,
    message: u32,
    wp: usize,
    lp: isize,
    _: usize,
    data: usize,
) -> isize {
    // Hold a temporary reference through nested message loops, e.g. the menu.
    // WM_NCDESTROY consumes the registration's reference instead.
    let state = unsafe {
        let ptr = data as *const State;
        if message == WM_NCDESTROY {
            RemoveWindowSubclass(hwnd, Some(dispatch), 1);
        } else {
            Rc::increment_strong_count(ptr);
        }
        Rc::from_raw(ptr)
    };
    match message {
        SHOW => return state.command("show") as isize,
        QUIT_FOR_UPDATE => return state.command("quit-for-update") as isize,
        // The standalone Windows test batches VK_PACKET on the window thread.
        // Cross-thread PostMessage calls can race Winit's WM_CHAR lookahead.
        #[cfg(test)]
        msg if msg == WM_APP + 24 && state.shortcut.get() == Some(24) => unsafe {
            let panel = GetForegroundWindow();
            if !panel.is_null()
                && panel == GetActiveWindow()
                && panel == GetFocus()
                && IsWindowVisible(panel) != 0
            {
                PostMessageW(panel, WM_KEYDOWN, VK_PACKET as usize, 1);
                PostMessageW(panel, WM_CHAR, '微' as usize, 1);
                PostMessageW(panel, WM_KEYUP, VK_PACKET as usize, 0xc0000001u32 as isize);
            }
        },
        // This top-level window receives process activation transitions even
        // when Slint recreates the popup. Never hide from inside a Win32 callback.
        WM_ACTIVATEAPP | PANEL_INACTIVE if wp == 0 => {
            state.command("deactivate");
        }
        WM_HOTKEY if state.shortcut.get() == Some(wp as i32) => {
            state.command("toggle");
        }
        TRAY if wp == ICON_ID as usize => match lp as u32 {
            WM_LBUTTONUP => {
                state.command("show");
            }
            WM_RBUTTONUP => {
                if let Some(name) = menu(
                    hwnd,
                    state.ui.upgrade().is_some_and(|ui| ui.get_auto_index()),
                ) {
                    state.command(name);
                }
            }
            _ => {}
        },
        msg if msg != 0 && msg == state.taskbar_created => {
            state.tray.set(add_icon(hwnd));
            if !state.tray.get() && state.shortcut.get().is_none() {
                state.command("show");
            }
        }
        // The resident window is owned by the app; only Drop may destroy it.
        WM_CLOSE => {}
        _ => return unsafe { DefSubclassProc(hwnd, message, wp, lp) },
    }
    0
}

fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: ICON_ID,
        ..Default::default()
    }
}

fn add_icon(hwnd: HWND) -> bool {
    let mut data = icon_data(hwnd);
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    data.uCallbackMessage = TRAY;
    let mut tip = [0; 128];
    for (out, unit) in tip.iter_mut().zip("iGo".encode_utf16()) {
        *out = unit;
    }
    data.szTip = tip;
    let owned = super::icons::tray_icon();
    unsafe {
        data.hIcon = if owned.is_null() {
            LoadIconW(null_mut(), IDI_APPLICATION)
        } else {
            owned
        };
        let active = !data.hIcon.is_null()
            && (Shell_NotifyIconW(NIM_ADD, &data) != 0
                || Shell_NotifyIconW(NIM_MODIFY, &data) != 0);
        // Shell copies the icon. LoadIconW's shared fallback must not be destroyed.
        if !owned.is_null() {
            DestroyIcon(owned);
        }
        active
    }
}

fn menu(hwnd: HWND, auto_index: bool) -> Option<&'static str> {
    unsafe {
        let popup = CreatePopupMenu();
        if popup.is_null() {
            return None;
        }
        let mut point = POINT::default();
        let check = if auto_index { MF_CHECKED } else { MF_UNCHECKED };
        let ready = AppendMenuW(popup, MF_STRING, 1, w!("打开 iGo")) != 0
            && AppendMenuW(popup, MF_STRING, 2, w!("设置")) != 0
            && AppendMenuW(popup, MF_STRING | check, 4, w!("自动索引")) != 0
            && AppendMenuW(popup, MF_SEPARATOR, 0, null()) != 0
            && AppendMenuW(popup, MF_STRING, 3, w!("退出")) != 0
            && GetCursorPos(&mut point) != 0;
        let selection = if ready {
            SetForegroundWindow(hwnd);
            let result = TrackPopupMenu(
                popup,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                point.x,
                point.y,
                0,
                hwnd,
                null(),
            );
            PostMessageW(hwnd, WM_NULL, 0, 0);
            result
        } else {
            0
        };
        DestroyMenu(popup);
        match selection {
            1 => Some("show"),
            2 => Some("settings"),
            3 => Some("quit"),
            4 => Some("toggle-auto-index"),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_conflict_preserves_the_existing_registration() {
        let conflict = reserve_shortcut(
            Some(1),
            "Alt+Space",
            |id, flags, key| {
                assert_eq!((id, flags, key), (2, MOD_ALT | MOD_NOREPEAT, VK_SPACE));
                false
            },
            |_| panic!("must retain the existing registration"),
        );
        assert!(conflict.is_err());
        let kept = reserve_shortcut(
            Some(1),
            "Ctrl+Shift+Space",
            |_, _, _| unreachable!(),
            |_| unreachable!(),
        );
        assert_eq!(kept, Ok(1));
    }

    #[test]
    fn changes_reserve_before_release_and_roll_back_failed_switches() {
        let steps = std::cell::RefCell::new(Vec::new());
        for released in [true, false] {
            let result = reserve_shortcut(
                Some(1),
                "Ctrl+Alt+Space",
                |id, _, _| {
                    steps.borrow_mut().push(id);
                    true
                },
                |id| {
                    steps.borrow_mut().push(-id);
                    released || id == 3
                },
            );
            if released {
                assert_eq!(result, Ok(3));
                assert_eq!(steps.take(), [3, -1]);
            } else {
                assert!(result.is_err());
                assert_eq!(steps.take(), [3, -1, -3]);
            }
        }
    }
}
