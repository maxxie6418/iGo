//! Win32 frame, physical dimensions and positioning for the Slint popup.
mod backdrop;
mod endpoint;
mod frost;
mod glass;
mod icons;
mod login;
mod resident;
mod saturation;
pub use endpoint::Endpoint;
pub use frost::{apply_frost, frost_unavailable_reason, popup_frost};
pub(crate) use icons::WindowIcons;
pub(crate) use login::installed_command;
pub use login::{login_enabled, set_login_enabled};
pub use resident::{Resident, shortcut_names};

use crate::App;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::{ComponentHandle, PhysicalPosition, PhysicalSize};
use std::{mem::size_of, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::{Dwm::*, Gdi::*},
    UI::{
        Input::KeyboardAndMouse::*,
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

pub fn reduced_motion() -> bool {
    let mut enabled: i32 = 1;
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes a single BOOL to enabled.
    unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            (&mut enabled as *mut i32).cast(),
            0,
        ) != 0
            && enabled == 0
    }
}

const WIDTH: f32 = 640.;
// Keep the search field visible. Slint supplies the fixed panel height.
const MIN_HEIGHT: f32 = 60.;
// A constant reference height keeps the anchor independent of the active pane.
const ANCHOR_HEIGHT: f32 = 340.;

const DESK_FRAME: usize = 1;

fn desk_ex_style(style: u32) -> u32 {
    // Remain activatable for RichEdit and IME, including when the launcher hides.
    (style | WS_EX_TOOLWINDOW) & !WS_EX_APPWINDOW
}

// Preserve Winit's activation events while telling Win32
// not to paint a caption into an undecorated client surface.
unsafe extern "system" fn client_frame(
    hwnd: HWND,
    msg: u32,
    wp: usize,
    lp: isize,
    id: usize,
    frame: usize,
) -> isize {
    unsafe {
        match msg {
            WM_STYLECHANGING if frame == DESK_FRAME && wp as i32 == GWL_EXSTYLE && lp != 0 => {
                let style = &mut *(lp as *mut STYLESTRUCT);
                style.styleNew = desk_ex_style(style.styleNew);
            }
            WM_STYLECHANGING if wp as i32 == GWL_STYLE && lp != 0 => {
                // Winit re-applies its window style when always-on-top changes.
                let style = &mut *(lp as *mut STYLESTRUCT);
                style.styleNew =
                    (style.styleNew & !(WS_CAPTION | WS_THICKFRAME | WS_MAXIMIZEBOX)) | WS_POPUP;
            }
            WM_NCACTIVATE if IsIconic(hwnd) == 0 => return DefSubclassProc(hwnd, msg, wp, -1),
            WM_NCPAINT if IsIconic(hwnd) == 0 => return 0,
            WM_NCDESTROY => {
                RemoveWindowSubclass(hwnd, Some(client_frame), id);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

pub(super) fn handle(ui: &App) -> Option<HWND> {
    host_handle(ui.window())
}

pub fn desk_area(host: &slint::Window) -> [i32; 4] {
    let monitor = unsafe {
        MonitorFromWindow(
            host_handle(host).unwrap_or(null_mut()),
            MONITOR_DEFAULTTONEAREST,
        )
    };
    let r = monitor_area(monitor);
    [r.left, r.top, r.right, r.bottom]
}
pub(crate) fn watch_desk(host: &slint::Window) {
    use slint::winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent};
    // The native window can be created after show(). Install the subclass once
    // per HWND, including a replacement after a renderer restart.
    let mut current = None;
    host.on_winit_window_event(move |window, event| {
        if matches!(event, WindowEvent::Destroyed) {
            current = None;
        } else if let Some(hwnd) = host_handle(window)
            && current != Some(hwnd)
            && desk_frame(hwnd)
        {
            current = Some(hwnd);
        }
        EventResult::Propagate
    });
}

fn desk_frame(hwnd: HWND) -> bool {
    // SAFETY: the desk HWND and subclass live on this UI thread.
    unsafe {
        let installed = SetWindowSubclass(hwnd, Some(client_frame), 1, DESK_FRAME) != 0;
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let desired = desk_ex_style(ex_style);
        if ex_style != desired {
            SetWindowLongW(hwnd, GWL_EXSTYLE, desired as i32);
        }
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        if style & (WS_CAPTION | WS_THICKFRAME) != 0 {
            SetWindowLongW(
                hwnd,
                GWL_STYLE,
                ((style & !(WS_CAPTION | WS_THICKFRAME | WS_MAXIMIZEBOX)) | WS_POPUP) as i32,
            );
        }
        if ex_style != desired || style & (WS_CAPTION | WS_THICKFRAME) != 0 {
            SetWindowPos(
                hwnd,
                null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE | SWP_NOZORDER | SWP_FRAMECHANGED,
            );
        }
        installed
    }
}
pub fn focus_desk(host: &slint::Window) {
    if let Some(hwnd) = host_handle(host) {
        // The handle belongs to our independent Slint window.
        unsafe {
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
            SetForegroundWindow(hwnd);
        }
    }
}
fn host_handle(host: &slint::Window) -> Option<HWND> {
    let window = host.window_handle();
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(raw) => Some(raw.hwnd.get() as HWND),
        _ => None,
    }
}

pub fn choose_folder(ui: &App) -> Result<Option<std::path::PathBuf>, String> {
    choose_from(ui.window())
}
pub fn choose_from(host: &slint::Window) -> Result<Option<std::path::PathBuf>, String> {
    let hwnd = host_handle(host).ok_or("无法获取窗口")?;
    super::files::choose(hwnd as isize)
}

fn work_area(ui: &App) -> RECT {
    let monitor =
        unsafe { MonitorFromWindow(handle(ui).unwrap_or(null_mut()), MONITOR_DEFAULTTONEAREST) };
    monitor_area(monitor)
}

pub(super) fn monitor_area(monitor: HMONITOR) -> RECT {
    unsafe {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut info) != 0 {
            return info.rcWork;
        }
        RECT {
            left: 0,
            top: 0,
            right: GetSystemMetrics(SM_CXSCREEN),
            bottom: GetSystemMetrics(SM_CYSCREEN),
        }
    }
}

fn cursor() -> Option<POINT> {
    let mut point = POINT::default();
    // A desktop switch can temporarily make the pointer unavailable.
    (unsafe { GetCursorPos(&mut point) } != 0).then_some(point)
}

/// The grip has a fixed position in logical pixels. Reusing its physical
/// offset after a DPI change can move the pointer outside the grip.
#[derive(Clone, Copy)]
#[cfg_attr(test, derive(Default))]
pub struct Grip(slint::LogicalPosition);

impl Grip {
    fn at(pointer: POINT, window: PhysicalPosition, scale: f32) -> Self {
        Self(slint::LogicalPosition::new(
            (pointer.x - window.x) as f32 / scale,
            (pointer.y - window.y) as f32 / scale,
        ))
    }

    fn origin(self, pointer: POINT, scale: f32) -> PhysicalPosition {
        PhysicalPosition::new(
            pointer.x - (self.0.x * scale).round() as i32,
            pointer.y - (self.0.y * scale).round() as i32,
        )
    }
}

pub fn grip(ui: &App) -> Option<Grip> {
    let window = ui.window();
    Some(Grip::at(
        cursor()?,
        window.position(),
        window.scale_factor(),
    ))
}

struct Anchors {
    left: i32,
    top: i32,
    dx: i32,
    dy: i32,
}

impl Anchors {
    fn new(work: RECT, scale: f32) -> Self {
        Self {
            left: work.left,
            top: work.top,
            dx: (work.right - work.left - (WIDTH * scale).round() as i32).max(0),
            dy: (work.bottom - work.top - (ANCHOR_HEIGHT * scale).round() as i32).max(0),
        }
    }

    fn position(&self, x: f32, y: f32) -> PhysicalPosition {
        PhysicalPosition::new(
            self.left + (self.dx as f32 * x.clamp(0., 1.)).round() as i32,
            self.top + (self.dy as f32 * y.clamp(0., 1.)).round() as i32,
        )
    }

    fn ratios(&self, x: i32, y: i32) -> (f32, f32) {
        let x = (x - self.left).clamp(0, self.dx);
        let y = (y - self.top).clamp(0, self.dy);
        (
            x as f32 / self.dx.max(1) as f32,
            y as f32 / self.dy.max(1) as f32,
        )
    }
}

// Session-only monitor hint. Never persist a stale HMONITOR or virtual desktop position.
// The primary display contains desktop coordinate (0, 0).
#[derive(Clone, Copy, Default)]
pub struct DisplayAnchor(POINT);

pub fn place_on(ui: &App, display: Option<DisplayAnchor>, x: f32, y: f32) {
    let work = match display {
        Some(DisplayAnchor(point)) => {
            monitor_area(unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) })
        }
        None => work_area(ui),
    };
    let anchors = Anchors::new(work, ui.window().scale_factor());
    ui.set_pin_lift(0);
    ui.window().set_position(anchors.position(x, y));
}

pub fn drag(ui: &App, grip: Grip) -> Option<((f32, f32), DisplayAnchor)> {
    let pointer = cursor()?;
    // Clamp to the pointer's monitor, so the old monitor cannot trap the popup.
    let monitor = unsafe { MonitorFromPoint(pointer, MONITOR_DEFAULTTONEAREST) };
    let area = monitor_area(monitor);
    let scale = ui.window().scale_factor();
    let anchors = Anchors::new(area, scale);
    let pos = grip.origin(pointer, scale);
    let ratios = anchors.ratios(pos.x, pos.y);
    ui.window()
        .set_position(anchors.position(ratios.0, ratios.1));
    Some((
        ratios,
        DisplayAnchor(POINT {
            x: area.left + (area.right - area.left) / 2,
            y: area.top + (area.bottom - area.top) / 2,
        }),
    ))
}

// Fallback only. DWMWCP_ROUND cannot specify the V2 radius.
fn compositor_frame(hwnd: HWND) -> bool {
    let set = |attribute: i32, value: u32| unsafe {
        // Both attributes take a single 32-bit value, copied by DWM.
        DwmSetWindowAttribute(
            hwnd,
            attribute as u32,
            (&value as *const u32).cast(),
            size_of::<u32>() as u32,
        ) >= 0
    };
    if !set(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND as u32) {
        return false;
    }
    // The native 1px stroke overlaps the antialiased curve at 96 DPI.
    // Keep the compositor's shadow and coverage even if this hint is ignored.
    set(DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE);
    true
}

// Pixel centres define the hard outside edge. Reflect one inset across
// both axes, including when the logical radius maps to fractional pixels.
fn row_inset(radius: f64, y: i32) -> i32 {
    let dy = (radius - (y as f64 + 0.5)).max(0.);
    (radius - (radius * radius - dy * dy).sqrt()).round() as i32
}

pub(super) fn frame_region(width: i32, height: i32, radius: f32) -> HRGN {
    if width <= 0 || height <= 0 {
        return null_mut();
    }
    let r = (radius as f64).clamp(0., width.min(height) as f64 / 2.);
    // Each wider band is shorter at both ends. Only combine distinct
    // widths, reusing a single temporary GDI region for all four corners.
    unsafe {
        let mut inset = row_inset(r, 0);
        let frame = CreateRectRgn(inset, 0, width - inset, height);
        if frame.is_null() || inset == 0 {
            return frame;
        }
        let band = CreateRectRgn(0, 0, 0, 0);
        if band.is_null() {
            DeleteObject(frame);
            return null_mut();
        }
        for y in 1..=r.ceil() as i32 {
            let next = row_inset(r, y);
            if next == inset {
                continue;
            }
            if SetRectRgn(band, next, y, width - next, height - y) == 0
                || CombineRgn(frame, frame, band, RGN_OR) == RGN_ERROR
            {
                DeleteObject(band);
                DeleteObject(frame);
                return null_mut();
            }
            inset = next;
            if inset == 0 {
                break;
            }
        }
        DeleteObject(band);
        frame
    }
}

// Takes ownership of the shape, including when Windows rejects it.
pub(super) fn apply_region(hwnd: HWND, region: HRGN) -> bool {
    if region.is_null() {
        return false;
    }
    // SAFETY: both handles belong to this UI thread. On success Windows
    // assumes ownership and deletes the region on replacement or close.
    unsafe {
        // Reapplying even an identical HRGN invalidates the entire window,
        // including the transparent fringe above the composition layer.
        let current = CreateRectRgn(0, 0, 0, 0);
        if !current.is_null() {
            let same = GetWindowRgn(hwnd, current) != RGN_ERROR && EqualRgn(current, region) != 0;
            DeleteObject(current);
            if same {
                DeleteObject(region);
                return true;
            }
        }
        if SetWindowRgn(hwnd, region, 1) != 0 {
            return true;
        }
        DeleteObject(region);
    }
    false
}

fn square_part(region: HRGN, rect: [i32; 4]) -> bool {
    let [l, t, r, b] = rect;
    // SAFETY: the temporary band is copied, never transferred to the region.
    unsafe {
        let band = CreateRectRgn(l, t, r, b);
        if band.is_null() {
            return false;
        }
        let ok = CombineRgn(region, region, band, RGN_OR) != RGN_ERROR;
        DeleteObject(band);
        ok
    }
}

// Win32 may still be creating the peer during show(). Apply the sheet's
// material and mask once per actual size, including on a DPI change.
pub fn watch_sheet(sheet: &crate::ReminderSheet) {
    use slint::winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent};
    let icons = icons::WindowIcons::default();
    let weak = sheet.as_weak();
    let last = std::cell::Cell::new(None);
    sheet.window().on_winit_window_event(move |window, event| {
        icons.sync(window, event);
        if matches!(event, WindowEvent::RedrawRequested)
            && let Some(hwnd) = host_handle(window)
        {
            let shape = (hwnd, window.size(), window.scale_factor());
            if last.replace(Some(shape)) != Some(shape)
                && let Some(sheet) = weak.upgrade()
            {
                sheet.invoke_action("frame".into());
            }
        }
        EventResult::Propagate
    });
}

pub fn round_sheet(sheet: &crate::ReminderSheet) {
    let window = sheet.window();
    let Some(hwnd) = host_handle(window) else {
        return;
    };
    let frame = glass::Frame::sheet(sheet);
    apply_region(hwnd, frame.region());
    if sheet.global::<crate::Palette>().get_frost() && !frost::reshape(hwnd, frame) {
        sheet.global::<crate::Palette>().set_frost(false);
    }
}

pub fn round_desk_tab(desk: &crate::DeskWindow, left: bool) {
    let window = desk.window();
    let Some(hwnd) = host_handle(window) else {
        return;
    };
    // Slint may still report the old paper size in the folding callback.
    let mut client = RECT::default();
    // SAFETY: the HWND belongs to the desk window on this UI thread.
    if unsafe { GetClientRect(hwnd, &mut client) } == 0 {
        return;
    }
    let (w, h) = (client.right, client.bottom);
    let radius = desk.global::<crate::Metrics>().get_paper_tab_radius() * window.scale_factor();
    let region = frame_region(w, h, radius);
    if !region.is_null() {
        square_part(
            region,
            if left {
                [0, 0, w / 2, h]
            } else {
                [w / 2, 0, w, h]
            },
        );
        apply_region(hwnd, region);
    }
}

fn panel_size(scale: f32, desired: f32, top: i32, bottom: i32) -> PhysicalSize {
    let available = (bottom - top - 4).max(1);
    let height = (desired.max(MIN_HEIGHT) * scale).round() as i32;
    PhysicalSize::new((WIDTH * scale).round() as u32, height.min(available) as u32)
}

// Slint can report the old HWND height until the frame after the rows changed.
pub fn target_height(ui: &App) -> f32 {
    let window = ui.window();
    let scale = window.scale_factor();
    panel_size(
        scale,
        ui.get_desired(),
        window.position().y,
        work_area(ui).bottom,
    )
    .height as f32
        / scale
}

// Winit can report the previous size until the next event. Both resize and
// material refresh must use the same physical dimensions in the current frame.
fn client_size(hwnd: HWND, fallback: PhysicalSize) -> PhysicalSize {
    let mut client = RECT::default();
    // SAFETY: the caller obtained this UI thread's host window handle.
    if unsafe { GetClientRect(hwnd, &mut client) } != 0 && client.right > 0 && client.bottom > 0 {
        PhysicalSize::new(client.right as u32, client.bottom as u32)
    } else {
        fallback
    }
}

pub fn resize(ui: &App, desired: f32, force: bool) {
    let window = ui.window();
    if !window.is_visible() {
        return;
    }
    let scale = window.scale_factor();
    // Keep the input field at its previous screen position when the tab appears.
    let area = work_area(ui);
    let mut pos = window.position();
    let inset = (ui.get_pin_space() * scale).round() as i32;
    let lift = inset.min((pos.y + ui.get_pin_lift() - area.top).max(0));
    if lift != ui.get_pin_lift() {
        pos.y += ui.get_pin_lift() - lift;
        ui.set_pin_lift(lift);
        window.set_position(pos);
    }
    let size = panel_size(scale, desired, pos.y, area.bottom);
    if !force && window.size() == size {
        return;
    }
    if let Some(hwnd) = handle(ui) {
        unsafe {
            // Also check after a show that recreates the HWND. On failure retain the standard V1 fallback.
            let _ = SetWindowSubclass(hwnd, Some(client_frame), 1, 0);
        }
    }
    if window.size() != size {
        window.set_size(size);
    }
    if let Some(hwnd) = handle(ui) {
        let actual = client_size(hwnd, size);
        let frame = glass::Frame::launcher(ui, actual);
        unsafe {
            // Winit's undecorated top-level HWND still carries WS_CAPTION for
            // snapping. The non-client redraw after a region change can paint
            // its title over our first 30 pixels. Keep the popup client-only.
            let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
            if style & (WS_CAPTION | WS_THICKFRAME) != 0 {
                SetWindowLongW(
                    hwnd,
                    GWL_STYLE,
                    ((style & !(WS_CAPTION | WS_THICKFRAME | WS_MAXIMIZEBOX)) | WS_POPUP) as i32,
                );
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE | SWP_NOZORDER | SWP_FRAMECHANGED,
                );
            }
            // Clip the real HWND, not just its border. Use the same arc for
            // ordinary and pinned states, even during animated height changes.
            if apply_region(hwnd, frame.region()) {
                ui.set_native_frame(false);
            } else {
                // Never retain a stale smaller mask when the window grows.
                SetWindowRgn(hwnd, null_mut(), 1);
                ui.set_native_frame(compositor_frame(hwnd));
            }
            if ui.get_frost_active() && !frost::reshape(hwnd, frame) {
                ui.set_frost_active(false);
            }
        }
    }
}

pub fn foreground(ui: &App) -> bool {
    handle(ui).is_some_and(|hwnd| unsafe { IsIconic(hwnd) == 0 && GetForegroundWindow() == hwnd })
}

pub fn other_app_active(ui: &App) -> Option<bool> {
    let panel = handle(ui)?;
    unsafe {
        let mut pid = 0;
        let front = GetForegroundWindow();
        if front.is_null() || GetWindowThreadProcessId(front, &mut pid) == 0 {
            return None;
        }
        // Owned pickers may use a separate process. Do not dismiss their parent.
        Some(
            pid != std::process::id()
                && IsWindowEnabled(panel) != 0
                && GetAncestor(front, GA_ROOTOWNER) != panel,
        )
    }
}

pub fn focus(ui: &App) {
    if let Some(hwnd) = handle(ui) {
        unsafe {
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
            SetForegroundWindow(hwnd);
            // Restore keyboard focus only on our own active foreground window.
            if GetForegroundWindow() == hwnd && GetActiveWindow() == hwnd && GetFocus().is_null() {
                SetFocus(hwnd);
            }
        }
    }
    ui.invoke_activate();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desk_is_an_activatable_tool_window_even_after_topmost_changes() {
        for flags in [WS_EX_ACCEPTFILES, WS_EX_ACCEPTFILES | WS_EX_TOPMOST] {
            let style = desk_ex_style(flags | WS_EX_APPWINDOW);
            assert_eq!(style, flags | WS_EX_TOOLWINDOW);
            assert_eq!(style & WS_EX_NOACTIVATE, 0);
            assert_eq!(desk_ex_style(style), style);
        }
    }

    #[test]
    fn mixed_dpi_drag_keeps_the_logical_grip_under_the_pointer() {
        let from = PhysicalPosition::new(-1050, -350);
        let start = POINT { x: -1034, y: -320 };
        let grip = Grip::at(start, from, 1.);
        let to = POINT { x: 443, y: 259 };
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            let origin = grip.origin(to, scale);
            assert_eq!(to.x - origin.x, (16. * scale).round() as i32);
            assert_eq!(to.y - origin.y, (30. * scale).round() as i32);
            let return_grip = Grip::at(to, origin, scale);
            assert_eq!(return_grip.origin(start, 1.), from);
        }
    }

    #[test]
    fn dragging_round_trips_on_a_negative_origin_monitor() {
        let area = RECT {
            left: -1920,
            top: -200,
            right: 0,
            bottom: 840,
        };
        for scale in [1., 1.25, 1.5, 2.] {
            let anchors = Anchors::new(area, scale);
            let pos = anchors.position(0.5, 0.46);
            let (x, y) = anchors.ratios(pos.x, pos.y);
            assert_eq!(anchors.position(x, y), pos);
            assert_eq!(anchors.ratios(100, -500), (1., 0.));
            let bottom = anchors.position(1., 1.);
            assert_eq!(bottom.x + (WIDTH * scale) as i32, area.right);
            let size = panel_size(scale, 426., bottom.y, area.bottom);
            assert_eq!(bottom.y + size.height as i32, area.bottom - 4);
        }
    }

    #[test]
    fn fixed_panel_scales_and_fits_the_available_space() {
        assert_eq!(
            panel_size(1.25, 426., 10, 1000),
            PhysicalSize::new(800, 533)
        );
        assert_eq!(panel_size(1.5, 0., 0, 1000), PhysicalSize::new(960, 90));
        assert_eq!(panel_size(1.25, 92., 0, 1000), PhysicalSize::new(800, 115));
        assert_eq!(panel_size(1., 426., 100, 200), PhysicalSize::new(640, 96));
        let tiny = Anchors::new(
            RECT {
                left: 0,
                top: 0,
                right: 600,
                bottom: 300,
            },
            1.,
        );
        assert_eq!(tiny.ratios(100, 100), (0., 0.));
        assert_eq!(tiny.position(1., 1.), PhysicalPosition::new(0, 0));
    }

    #[test]
    fn physical_corners_follow_one_circle_in_all_four_quadrants() {
        for (w, h, r) in [
            (640, 151, 15.),
            (800, 594, 18.75),
            (960, 713, 22.5),
            (1280, 866, 30.),
            (640, 475, 0.),
        ] {
            let region = frame_region(w, h, r);
            assert!(!region.is_null());
            let mut bounds = RECT::default();
            unsafe {
                assert_ne!(GetRgnBox(region, &mut bounds), RGN_ERROR);
                assert_eq!(
                    (bounds.left, bounds.top, bounds.right, bounds.bottom),
                    (0, 0, w, h)
                );
                for x in 0..=r.ceil() as i32 {
                    for y in 0..=r.ceil() as i32 {
                        let dx = (r - x as f32 - 0.5).max(0.);
                        let dy = (r - y as f32 - 0.5).max(0.);
                        let inside = dx * dx + dy * dy <= r * r;
                        for px in [x, w - 1 - x] {
                            for py in [y, h - 1 - y] {
                                assert_eq!(
                                    PtInRegion(region, px, py) != 0,
                                    inside,
                                    "radius {r}, ({px}, {py})"
                                );
                            }
                        }
                    }
                }
                assert_ne!(DeleteObject(region), 0);
            }
        }
    }
}
