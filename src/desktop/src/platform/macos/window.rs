//! AppKit uses logical points from the lower left. Keep the popup's top-left
//! anchor fixed, including when it moves between screens of different scales.
#[path = "window/endpoint.rs"]
mod endpoint;
#[path = "window/hotkey.rs"]
mod hotkey;
#[path = "window/resident.rs"]
mod resident;
#[path = "window/shadow.rs"]
mod shadow;
#[path = "window/status.rs"]
mod status;

pub use endpoint::Endpoint;
pub use hotkey::shortcut_names;
pub use resident::{Resident, run_until_quit};

use crate::App;
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{
    NSApplication, NSColor, NSEvent, NSScreen, NSView, NSWindow, NSWindowCollectionBehavior,
    NSWorkspace,
};
use objc2_foundation::{NSPoint, NSRect};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::{ComponentHandle, PhysicalSize};

#[cfg(test)]
pub fn secondary_test() -> bool {
    std::env::args_os().any(|arg| arg == "--secondary-screen")
}

#[cfg(test)]
pub fn test_screen() -> Option<NSRect> {
    let screens = NSScreen::screens(main_thread());
    (screens.count() > 1).then(|| screens.objectAtIndex(1).visibleFrame())
}

#[cfg(test)]
#[allow(dead_code)] // Invoked by the separate native acceptance executable.
pub fn check_secondary(ui: &App) {
    shadow::check(ui);
    let area = test_screen().expect("secondary display disconnected");
    let windows = application().windows();
    for i in 0..windows.count() {
        let win = windows.objectAtIndex(i);
        let frame = win.frame();
        // NSStatusItem briefly creates a zero-height system placeholder.
        if win.isVisible() && frame.size.height > 0. && frame.size.width > 0. {
            win.setIgnoresMouseEvents(true);
            let center = frame.origin.x + frame.size.width / 2.;
            assert!(
                (area.origin.x..area.origin.x + area.size.width).contains(&center),
                "window outside secondary screen {frame:?}"
            );
        }
    }
    assert!(!application().isActive(), "test process activated");
    if !ui.window().is_visible() {
        return;
    }
    let frame = window(ui).expect("window").frame();
    assert!(
        frame.origin.x >= area.origin.x
            && frame.origin.x + frame.size.width <= area.origin.x + area.size.width
            && frame.origin.y >= area.origin.y
            && frame.origin.y + frame.size.height <= area.origin.y + area.size.height,
        "window outside secondary display: {frame:?}"
    );
}

const WIDTH: f64 = 640.;
// Keep the search field visible. Slint supplies the fixed panel height.
const MIN_HEIGHT: f32 = 60.;
const ANCHOR_HEIGHT: f64 = 340.;

// Slint and the native window share a single transparency decision.
// bind_layout runs again after Winit has created the native peer.
pub fn set_material(host: &slint::Window, requested: bool) -> bool {
    use slint::winit_030::WinitWindowAccessor;
    let enabled = requested && frost_unavailable_reason().is_empty();
    host.with_winit_window(|window| {
        window.set_blur(enabled);
        enabled
    })
    .unwrap_or(false)
}

pub fn apply_frost(ui: &App, requested: bool) {
    // Whole-window blur also samples the transparent corners and lightens
    // the shadow. The launcher uses a clipped AppKit backdrop instead.
    ui.set_frost_active(requested && frost_unavailable_reason().is_empty());
    if ui.window().is_visible()
        && let Some(win) = window(ui)
    {
        shadow::sync(ui, &win);
    }
}

pub fn frost_unavailable_reason() -> &'static str {
    if NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceTransparency() {
        "系统已开启减少透明度"
    } else {
        ""
    }
}

fn main_thread() -> MainThreadMarker {
    MainThreadMarker::new().expect("AppKit requires the main thread")
}

fn application() -> Retained<NSApplication> {
    NSApplication::sharedApplication(main_thread())
}

pub(super) fn window(ui: &App) -> Option<Retained<NSWindow>> {
    host_window(ui.window())
}

pub(super) fn host_window(host: &slint::Window) -> Option<Retained<NSWindow>> {
    let _mtm = main_thread();
    let handle = host.window_handle();
    let RawWindowHandle::AppKit(raw) = handle.window_handle().ok()?.as_raw() else {
        return None;
    };
    // SAFETY: Winit lends its NSView through the live window handle on the
    // main thread. Only the retained NSWindow leaves this scope.
    let view: &NSView = unsafe { raw.ns_view.cast().as_ref() };
    view.window()
}

pub fn desk_area(host: &slint::Window) -> [i32; 4] {
    let Some(win) = host_window(host) else {
        return [0, 0, 1440, 900];
    };
    let Some(area) = work_area(&win, None) else {
        return [0, 0, 1440, 900];
    };
    let frame = win.frame();
    let scale = f64::from(host.scale_factor());
    let pos = host.position();
    let left = pos.x + ((area.origin.x - frame.origin.x) * scale).round() as i32;
    let top = pos.y
        + ((frame.origin.y + frame.size.height - area.origin.y - area.size.height) * scale).round()
            as i32;
    [
        left,
        top,
        left + (area.size.width * scale) as i32,
        top + (area.size.height * scale) as i32,
    ]
}
pub fn focus_desk(host: &slint::Window) {
    #[cfg(test)]
    if secondary_test() {
        if let Some(win) = host_window(host) {
            win.setIgnoresMouseEvents(true);
        }
        return;
    }
    if let Some(win) = host_window(host) {
        if win.isMiniaturized() {
            win.deminiaturize(None);
        }
        win.makeKeyAndOrderFront(None);
    }
}

pub fn reduced_motion() -> bool {
    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

pub fn choose_folder(_ui: &App) -> Result<Option<std::path::PathBuf>, String> {
    choose_from(_ui.window())
}
pub fn choose_from(_host: &slint::Window) -> Result<Option<std::path::PathBuf>, String> {
    super::files::choose(0)
}

// A local bundle has no installed login service. Never edit the user's
// login items, LaunchAgents or unrelated registrations from this build.
pub fn login_enabled() -> Result<Option<bool>, String> {
    Ok(None)
}

pub fn set_login_enabled(_enable: bool) -> Result<(), String> {
    Err("当前 Mac 版本未提供登录自启".into())
}

#[derive(Clone, Copy, Default)]
pub struct Grip(NSPoint);

// The primary display contains desktop coordinate (0, 0).
#[derive(Clone, Copy, Default)]
pub struct DisplayAnchor(NSPoint);

pub fn grip(ui: &App) -> Option<Grip> {
    let frame = window(ui)?.frame();
    let mouse = NSEvent::mouseLocation();
    Some(Grip(NSPoint::new(
        mouse.x - frame.origin.x,
        frame.origin.y + frame.size.height - mouse.y,
    )))
}

fn work_area(win: &NSWindow, hint: Option<DisplayAnchor>) -> Option<NSRect> {
    #[cfg(test)]
    if secondary_test() {
        return test_screen();
    }
    if let Some(DisplayAnchor(point)) = hint {
        let screens = NSScreen::screens(main_thread());
        for index in 0..screens.count() {
            let screen = screens.objectAtIndex(index);
            let rect = screen.frame();
            if (rect.origin.x..rect.origin.x + rect.size.width).contains(&point.x)
                && (rect.origin.y..rect.origin.y + rect.size.height).contains(&point.y)
            {
                return Some(screen.visibleFrame());
            }
        }
    }
    win.screen()
        .or_else(|| NSScreen::mainScreen(main_thread()))
        .map(|screen| screen.visibleFrame())
}

struct Anchors {
    left: f64,
    top: f64,
    dx: f64,
    dy: f64,
}

impl Anchors {
    fn new(area: NSRect) -> Self {
        Self {
            left: area.origin.x,
            top: area.origin.y + area.size.height,
            dx: (area.size.width - WIDTH).max(0.),
            dy: (area.size.height - ANCHOR_HEIGHT).max(0.),
        }
    }

    fn position(&self, x: f32, y: f32) -> NSPoint {
        NSPoint::new(
            self.left + (self.dx * x.clamp(0., 1.) as f64).round(),
            self.top - (self.dy * y.clamp(0., 1.) as f64).round(),
        )
    }

    fn ratios(&self, mouse: NSPoint, grip: Grip) -> (f32, f32) {
        let x = (mouse.x - grip.0.x - self.left).clamp(0., self.dx);
        let y = (self.top - mouse.y - grip.0.y).clamp(0., self.dy);
        ((x / self.dx.max(1.)) as f32, (y / self.dy.max(1.)) as f32)
    }
}

pub fn place_on(ui: &App, display: Option<DisplayAnchor>, x: f32, y: f32) {
    let place = move |win: &NSWindow| {
        if let Some(area) = work_area(win, display) {
            win.setFrameTopLeftPoint(Anchors::new(area).position(x, y));
        }
    };
    if let Some(win) = window(ui) {
        place(&win);
    } else {
        // Cold start: Winit may only have a native window after resuming.
        let _ = ui.as_weak().upgrade_in_event_loop(move |ui| {
            if ui.window().is_visible()
                && let Some(win) = window(&ui)
            {
                place(&win);
                resize(&ui, ui.get_desired(), true);
                focus(&ui);
            }
        });
    }
}

pub fn drag(ui: &App, grip: Grip) -> Option<((f32, f32), DisplayAnchor)> {
    let win = window(ui)?;
    let mouse = NSEvent::mouseLocation();
    let area = work_area(&win, Some(DisplayAnchor(mouse)))?;
    let anchors = Anchors::new(area);
    let ratios = anchors.ratios(mouse, grip);
    win.setFrameTopLeftPoint(anchors.position(ratios.0, ratios.1));
    let center = NSPoint::new(
        area.origin.x + area.size.width / 2.,
        area.origin.y + area.size.height / 2.,
    );
    Some((ratios, DisplayAnchor(center)))
}

fn panel_height(desired: f32, available: f64, scale: f32) -> u32 {
    let max = ((available * scale as f64).floor() - 4.).max(1.) as u32;
    ((desired.max(MIN_HEIGHT) * scale).round() as u32).min(max)
}

fn height(win: &NSWindow, desired: f32, scale: f32) -> u32 {
    let frame = win.frame();
    let top = frame.origin.y + frame.size.height;
    let space = work_area(win, None).map_or(f64::INFINITY, |area| top - area.origin.y);
    panel_height(desired, space, scale)
}

pub fn target_height(ui: &App) -> f32 {
    let scale = ui.window().scale_factor();
    let desired = ui.get_desired();
    window(ui).map_or(desired.max(MIN_HEIGHT), |win| {
        height(&win, desired, scale) as f32 / scale
    })
}

pub fn resize(ui: &App, desired: f32, force: bool) {
    if !ui.window().is_visible() {
        return;
    }
    let Some(win) = window(ui) else { return };
    let frame = win.frame();
    let top = frame.origin.y + frame.size.height;
    let scale = ui.window().scale_factor();
    let size = PhysicalSize::new(
        (WIDTH * scale as f64).round() as u32,
        height(&win, desired, scale),
    );
    // AppKit sees the new size synchronously; Slint may still report the
    // previous size before Winit delivers its queued resize notification.
    let native = PhysicalSize::new(
        (frame.size.width * win.backingScaleFactor()).round() as u32,
        (frame.size.height * win.backingScaleFactor()).round() as u32,
    );
    if force || native != size {
        ui.window().set_size(size);
        let after = win.frame();
        if (after.origin.y + after.size.height - top).abs() > 0.01 {
            win.setFrameTopLeftPoint(NSPoint::new(frame.origin.x, top));
        }
    }
    if force {
        win.setOpaque(false);
        win.setBackgroundColor(Some(&NSColor::clearColor()));
        win.setHasShadow(false);
        win.setCollectionBehavior(
            NSWindowCollectionBehavior::MoveToActiveSpace
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        if let Some(view) = win.contentView() {
            view.setWantsLayer(true);
            if let Some(layer) = view.layer() {
                layer.setCornerRadius(f64::from(ui.global::<crate::Metrics>().get_radius()));
                layer.setMasksToBounds(true);
            }
        }
    }
    shadow::sync(ui, &win);
}

pub fn foreground(ui: &App) -> bool {
    application().isActive()
        && window(ui).is_some_and(|win| win.isKeyWindow() && !win.isMiniaturized())
}

pub fn other_app_active(ui: &App) -> Option<bool> {
    let app = application();
    if app.isActive() || app.modalWindow().is_some() || window(ui)?.attachedSheet().is_some() {
        return Some(false);
    }
    NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .map(|front| front.processIdentifier() != std::process::id() as libc::pid_t)
}

pub fn unhide_for_reminder() {
    let app = application();
    if app.isHidden() {
        app.unhideWithoutActivation();
    }
}

pub fn hide_app() {
    #[cfg(test)]
    if secondary_test() {
        return;
    }
    let app = application();
    if !app.isHidden() {
        app.hide(None);
    }
}

pub fn focus(ui: &App) {
    #[cfg(test)]
    if secondary_test() {
        if let Some(win) = window(ui) {
            win.setIgnoresMouseEvents(true);
            win.orderFrontRegardless();
        }
        ui.invoke_activate();
        return;
    }
    let app = application();
    if app.isHidden() {
        app.unhide(None);
    }
    // An explicit global shortcut can arrive while another process is active.
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
    if let Some(win) = window(ui) {
        if win.isMiniaturized() {
            win.deminiaturize(None);
        }
        win.makeKeyAndOrderFront(None);
    }
    ui.invoke_activate();
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_foundation::NSSize;

    #[test]
    fn anchor_round_trips_on_an_external_display() {
        let area = NSRect::new(NSPoint::new(-1920., -200.), NSSize::new(1920., 1040.));
        let anchors = Anchors::new(area);
        let grip = Grip(NSPoint::new(16., 30.));
        let start = anchors.position(0.5, 0.46);
        let mouse = NSPoint::new(start.x + 16., start.y - 30.);
        let (x, y) = anchors.ratios(mouse, grip);
        assert_eq!(anchors.position(x, y), start);
        assert_eq!(anchors.position(1., 1.), NSPoint::new(-640., 140.));
    }

    #[test]
    fn logical_height_respects_a_four_physical_pixel_bottom_gap() {
        assert_eq!(panel_height(426., 340., 2.), 676);
        assert_eq!(panel_height(426., 1000., 1.), 426);
        assert_eq!(panel_height(0., 475., 1.5), 90);
        assert_eq!(panel_height(426., 475., 2.), 852);
    }
}
