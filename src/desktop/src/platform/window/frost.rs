//! Native backdrops for the launcher and independent reminders. Keep the preference
//! separate from the result: the HWND may not exist yet, or can be recreated.
use super::{glass::Frame, handle};
use crate::App;
use slint::ComponentHandle;
use std::{cell::Cell, ptr::null_mut};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_SUCCESS, HWND},
        System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
    },
    core::w,
};

// Settings filtering must not call the registry or DWM on every keystroke.
thread_local!(static REASON: Cell<&'static str> = const { Cell::new("") });

pub fn frost_unavailable_reason() -> &'static str {
    REASON.get()
}

fn transparency() -> Result<(), &'static str> {
    let mut enabled = 0u32;
    let mut size = size_of_val(&enabled) as u32;
    // SAFETY: names are terminated and the destination is one DWORD.
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("EnableTransparency"),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&mut enabled as *mut u32).cast(),
            &mut size,
        )
    };
    if result != ERROR_SUCCESS {
        Err("无法读取系统透明设置，使用实色")
    } else if enabled == 0 {
        Err("系统透明效果已关闭，使用实色")
    } else {
        Ok(())
    }
}

const UNAVAILABLE: &str = "合成效果不可用，使用实色";

pub(super) fn reshape(hwnd: HWND, frame: Frame) -> bool {
    if super::backdrop::attach(hwnd, frame).is_ok() {
        return true;
    }
    super::backdrop::remove(hwnd);
    false
}

fn apply(hwnd: HWND, requested: bool, frame: Frame) -> Result<bool, &'static str> {
    if !requested {
        super::backdrop::remove(hwnd);
        return Ok(false);
    }
    if let Err(reason) = transparency() {
        super::backdrop::remove(hwnd);
        return Err(reason);
    }
    reshape(hwnd, frame).then_some(true).ok_or(UNAVAILABLE)
}

pub fn popup_frost(sheet: &crate::ReminderSheet, requested: bool) -> bool {
    super::host_handle(sheet.window())
        .is_some_and(|hwnd| apply(hwnd, requested, Frame::sheet(sheet)).unwrap_or(false))
}

pub fn apply_frost(ui: &App, requested: bool) {
    let Some(hwnd) = handle(ui) else {
        ui.set_frost_active(false);
        return;
    };
    let size = super::client_size(hwnd, ui.window().size());
    let result = apply(hwnd, requested, Frame::launcher(ui, size));
    ui.set_frost_active(result.unwrap_or(false));
    REASON.set(result.err().unwrap_or_default());
}
