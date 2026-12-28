//! One multi-resolution icon group for the notification area and all Slint windows.
use slint::winit_030::{
    EventResult, WinitWindowAccessor,
    winit::{
        dpi::PhysicalSize,
        event::WindowEvent,
        platform::windows::{IconExtWindows, WindowExtWindows},
        window::{Icon, WindowId},
    },
};
use std::{cell::Cell, ptr::null};
use windows_sys::Win32::{
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::{GetDpiForSystem, GetSystemMetricsForDpi},
        WindowsAndMessaging::{
            HICON, IMAGE_ICON, LoadImageW, SM_CXICON, SM_CXSMICON, SYSTEM_METRICS_INDEX,
            USER_DEFAULT_SCREEN_DPI,
        },
    },
};

const APP_ICON: u16 = 101;

fn icon_size(metric: SYSTEM_METRICS_INDEX, dpi: u32) -> u32 {
    // SAFETY: Windows scales the requested system metric for the supplied DPI.
    unsafe { GetSystemMetricsForDpi(metric, dpi) as u32 }
}

fn window_icon(metric: SYSTEM_METRICS_INDEX, dpi: u32) -> Option<Icon> {
    let px = icon_size(metric, dpi);
    Icon::from_resource(APP_ICON, Some(PhysicalSize::new(px, px))).ok()
}

// Explorer broadcasts TaskbarCreated again when the primary display's DPI changes.
// The caller destroys this private handle once Shell_NotifyIconW has copied it.
pub(super) fn tray_icon() -> HICON {
    // SAFETY: the current executable owns the icon group. Its numeric ordinal
    // is passed as MAKEINTRESOURCEW. LR_SHARED would cache the first size.
    unsafe {
        let px = icon_size(SM_CXSMICON, GetDpiForSystem()) as i32;
        LoadImageW(
            GetModuleHandleW(null()),
            APP_ICON as *const u16,
            IMAGE_ICON,
            px,
            px,
            0,
        )
    }
}

// Slint provides the initial SVG. Once a native peer exists, winit owns the
// two independently sized icons and releases them on replacement/destruction.
#[derive(Default)]
pub(crate) struct WindowIcons(Cell<Option<(WindowId, u32)>>);

impl WindowIcons {
    pub(crate) fn sync(&self, window: &slint::Window, event: &WindowEvent) {
        if matches!(event, WindowEvent::Destroyed) {
            self.0.set(None);
        }
        if !matches!(event, WindowEvent::RedrawRequested) {
            return;
        }
        window.with_winit_window(|native| {
            let dpi = (native.scale_factor() * f64::from(USER_DEFAULT_SCREEN_DPI)).round() as u32;
            let key = Some((native.id(), dpi));
            if self.0.replace(key) == key {
                return;
            }
            if let Some(small) = window_icon(SM_CXSMICON, dpi) {
                native.set_window_icon(Some(small));
            }
            if let Some(large) = window_icon(SM_CXICON, dpi) {
                native.set_taskbar_icon(Some(large));
            }
        });
    }
}

pub(crate) fn watch_desk_icon(window: &slint::Window) {
    let icons = WindowIcons::default();
    window.on_winit_window_event(move |window, event| {
        icons.sync(window, event);
        if matches!(event, WindowEvent::RedrawRequested) {
            super::desk_frame(window);
        }
        EventResult::Propagate
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::{
        Graphics::Gdi::{BITMAP, DeleteObject, GetObjectW},
        UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, ICONINFO},
    };

    #[test]
    fn embedded_logo_loads_for_both_window_metrics_at_common_scales() {
        for dpi in [96, 120, 144, 168, 192, 240, 288] {
            assert!(window_icon(SM_CXSMICON, dpi).is_some(), "small, {dpi} DPI");
            assert!(window_icon(SM_CXICON, dpi).is_some(), "large, {dpi} DPI");
        }
    }

    #[test]
    fn tray_logo_matches_the_system_small_icon_size() {
        let handle = tray_icon();
        assert!(!handle.is_null());
        // SAFETY: read our private HICON without registering a live tray entry.
        // GetIconInfo returns two bitmap copies owned by this test.
        unsafe {
            let mut info = ICONINFO::default();
            let ok = GetIconInfo(handle, &mut info);
            DestroyIcon(handle);
            assert_ne!(ok, 0);
            let mut image = BITMAP::default();
            let read = GetObjectW(
                info.hbmColor,
                size_of::<BITMAP>() as i32,
                (&raw mut image).cast(),
            );
            DeleteObject(info.hbmColor);
            DeleteObject(info.hbmMask);
            assert_ne!(read, 0);
            let px = icon_size(SM_CXSMICON, GetDpiForSystem()) as i32;
            assert_eq!((image.bmWidth, image.bmHeight), (px, px));
        }
    }
}
