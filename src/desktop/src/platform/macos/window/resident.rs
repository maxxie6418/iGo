//! Keep both the Dock and the menu bar available for recall. All
//! visibility decisions and the 30-second return point stay in presentation.
use super::{Endpoint, application, hide_app, hotkey::Shortcuts, status::StatusItem, window};
use crate::App;
use block2::RcBlock;
use objc2::{
    rc::Retained,
    runtime::{AnyObject, ProtocolObject},
};
use objc2_app_kit::{
    NSApplicationActivationPolicy, NSApplicationDidBecomeActiveNotification,
    NSApplicationDidHideNotification, NSApplicationDidResignActiveNotification,
    NSApplicationWillTerminateNotification, NSWindowDidResignKeyNotification,
};
use objc2_foundation::{
    NSNotification, NSNotificationCenter, NSNotificationName, NSObjectProtocol, NSOperationQueue,
};
use slint::ComponentHandle;
use std::{cell::RefCell, ptr::NonNull};

struct Observer(Retained<ProtocolObject<dyn NSObjectProtocol>>);

impl Drop for Observer {
    fn drop(&mut self) {
        // SAFETY: the token was registered on this center and remains retained.
        unsafe { NSNotificationCenter::defaultCenter().removeObserver((*self.0).as_ref()) }
    }
}

fn observe(
    name: &NSNotificationName,
    sender: &AnyObject,
    notify: impl Fn() + Send + Sync + 'static,
) -> Observer {
    let callback = RcBlock::new(move |_: NonNull<NSNotification>| notify());
    // SAFETY: only observe the named AppKit object on the main queue. The
    // callback is sendable and never borrows data from the notification.
    unsafe {
        Observer(
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(name),
                Some(sender),
                Some(&NSOperationQueue::mainQueue()),
                &callback,
            ),
        )
    }
}

fn defer(
    ui: &App,
    name: &NSNotificationName,
    sender: &AnyObject,
    command: &'static str,
) -> Observer {
    let weak = ui.as_weak();
    observe(name, sender, move || {
        let _ = weak.upgrade_in_event_loop(move |ui| {
            // Delayed notifications may refer to an earlier transition.
            // Never let a stale event reopen the panel or dismiss new input.
            let app = application();
            let deliver = match command {
                "show" => app.isActive() && !app.isHidden() && !ui.window().is_visible(),
                "native-hide" => app.isHidden() && ui.window().is_visible(),
                _ => true,
            };
            if deliver {
                ui.invoke_command(command.into());
            }
        });
    })
}

pub struct Resident {
    _endpoint: Endpoint,
    _notifications: [Observer; 3],
    status: Option<StatusItem>,
    panel: RefCell<Option<Observer>>,
    shortcuts: Shortcuts,
}

impl Resident {
    pub fn start(ui: &App, shortcut: &str, endpoint: Endpoint) -> Result<Self, String> {
        let app = application();
        // A bare Cargo executable starts as Prohibited until Winit enters
        // its event loop. Establish Dock recall before the first show/hide.
        if app.activationPolicy() != NSApplicationActivationPolicy::Regular {
            app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        }
        let shortcuts = Shortcuts::install(ui)?;
        // On a conflict the Dock remains available and settings can retry.
        let _ = shortcuts.change(shortcut);
        // SAFETY: these are static NSApplication notification names.
        let events = unsafe {
            [
                defer(ui, NSApplicationDidBecomeActiveNotification, &app, "show"),
                defer(ui, NSApplicationDidHideNotification, &app, "native-hide"),
                defer(
                    ui,
                    NSApplicationDidResignActiveNotification,
                    &app,
                    "deactivate",
                ),
            ]
        };
        if endpoint.login {
            let _ = ui.as_weak().upgrade_in_event_loop(|ui| {
                if !ui.window().is_visible() {
                    hide_app();
                }
            });
        }
        Ok(Self {
            _endpoint: endpoint,
            _notifications: events,
            status: StatusItem::install(ui),
            panel: RefCell::default(),
            shortcuts,
        })
    }

    pub fn watch_activation(&self, ui: &App) {
        self.panel.replace(window(ui).map(|win| {
            // SAFETY: the system notification is scoped to this panel only.
            let name = unsafe { NSWindowDidResignKeyNotification };
            defer(ui, name, &win, "deactivate")
        }));
    }

    pub fn shortcut_active(&self) -> bool {
        self.shortcuts.active()
    }

    pub fn tray_active(&self) -> bool {
        self.status.as_ref().is_some_and(StatusItem::is_visible)
            || application().activationPolicy() == NSApplicationActivationPolicy::Regular
    }

    pub fn change_shortcut(&self, shortcut: &str) -> Result<(), String> {
        self.shortcuts.change(shortcut)
    }
}

// AppKit terminates the process after its will-terminate notification, so
// Dock Quit and ⌘Q cannot rely on returning from Slint's event loop. The
// controller is !Send: keep it on the main thread and consume it once.
thread_local! {
    static SHUTDOWN: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
}

fn finish() {
    if let Some(shutdown) = SHUTDOWN.take() {
        shutdown();
    }
}

pub fn run_until_quit(shutdown: impl FnOnce() + 'static) -> Result<(), slint::PlatformError> {
    let app = application();
    SHUTDOWN.set(Some(Box::new(shutdown)));
    // SAFETY: the system name belongs to NSApplication. Unlike ordinary
    // activation events, termination must finish before the callback returns.
    let observer = unsafe { observe(NSApplicationWillTerminateNotification, &app, finish) };
    let result = slint::run_event_loop_until_quit();
    drop(observer);
    finish();
    result
}
