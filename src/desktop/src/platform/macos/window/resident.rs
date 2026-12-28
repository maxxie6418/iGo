//! Dock and menu bar visibility are independent of the resident hotkey and reminders.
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

struct Observer(
    Retained<ProtocolObject<dyn NSObjectProtocol>>,
    Retained<NSNotificationCenter>,
);

impl Drop for Observer {
    fn drop(&mut self) {
        // SAFETY: the token was registered on this center and remains retained.
        unsafe { self.1.removeObserver((*self.0).as_ref()) }
    }
}

fn observe(
    name: &NSNotificationName,
    sender: &AnyObject,
    notify: impl Fn() + Send + Sync + 'static,
) -> Observer {
    observe_on(
        NSNotificationCenter::defaultCenter(),
        name,
        Some(sender),
        notify,
    )
}
fn observe_on(
    center: Retained<NSNotificationCenter>,
    name: &NSNotificationName,
    sender: Option<&AnyObject>,
    notify: impl Fn() + Send + Sync + 'static,
) -> Observer {
    let callback = RcBlock::new(move |_: NonNull<NSNotification>| notify());
    // SAFETY: only observe the named AppKit object on the main queue. The
    // callback is sendable and never borrows data from the notification.
    unsafe {
        Observer(
            center.addObserverForName_object_queue_usingBlock(
                Some(name),
                sender,
                Some(&NSOperationQueue::mainQueue()),
                &callback,
            ),
            center,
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
            #[cfg(test)]
            if super::secondary_test() {
                return;
            }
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
    endpoint: Endpoint,
    _notifications: [Observer; 4],
    status: Option<StatusItem>,
    panel: RefCell<Option<Observer>>,
    shortcuts: Option<Shortcuts>,
}

impl Resident {
    pub fn start(ui: &App, shortcut: &str, endpoint: Endpoint) -> Result<Self, String> {
        #[cfg(test)]
        let passive = super::secondary_test();
        #[cfg(not(test))]
        let passive = false;
        let app = application();
        let shortcuts = if passive {
            None
        } else {
            let shortcuts = Shortcuts::install(ui)?;
            // On a conflict the Dock remains available and settings can retry.
            let _ = shortcuts.change(shortcut);
            Some(shortcuts)
        };
        // SAFETY: these are static NSApplication notification names.
        let events = unsafe {
            [
                {
                    let weak = ui.as_weak();
                    observe_on(
                        objc2_app_kit::NSWorkspace::sharedWorkspace().notificationCenter(),
                        objc2_app_kit::NSWorkspaceDidWakeNotification,
                        None,
                        move || {
                            let _ = weak
                                .upgrade_in_event_loop(|ui| ui.invoke_command("alarm:tick".into()));
                        },
                    )
                },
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
        Ok(Self {
            endpoint,
            _notifications: events,
            status: None,
            panel: RefCell::default(),
            shortcuts,
        })
    }

    pub fn restore_icons(&mut self, ui: &App, dock: bool, menu: bool, warning: &mut String) {
        #[cfg(test)]
        if super::secondary_test() {
            return;
        }
        if self.endpoint.login {
            // Winit keeps background launches prohibited until didFinishLaunching.
            let weak = ui.as_weak();
            slint::Timer::single_shot(std::time::Duration::from_millis(50), move || {
                if let Some(ui) = weak.upgrade() {
                    ui.invoke_command("mac-restore-dock".into());
                    if !ui.window().is_visible() && !ui.get_detached() {
                        hide_app();
                    }
                }
            });
        } else if let Err(e) = self.set_dock(dock) {
            warning.push_str(e);
        }
        if let Err(e) = self.set_menu_bar(ui, menu) {
            warning.push_str(e);
        }
    }

    pub fn set_dock(&self, visible: bool) -> Result<(), &'static str> {
        // Accessory applications can still present the launcher and editor.
        let policy = if visible {
            NSApplicationActivationPolicy::Regular
        } else {
            NSApplicationActivationPolicy::Accessory
        };
        let app = application();
        if app.activationPolicy() == policy || app.setActivationPolicy(policy) {
            Ok(())
        } else {
            Err("无法更改 Dock 图标显示，请重试")
        }
    }

    pub fn set_menu_bar(&mut self, ui: &App, visible: bool) -> Result<(), &'static str> {
        if visible {
            if !self.status.as_ref().is_some_and(StatusItem::is_visible) {
                self.status = Some(StatusItem::install(ui).ok_or("无法创建菜单栏图标，请重试")?);
            }
        } else {
            // Drop removes just this NSStatusItem, including its action target.
            self.status = None;
        }
        Ok(())
    }

    pub fn watch_activation(&self, ui: &App) {
        self.panel.replace(window(ui).map(|win| {
            // SAFETY: the system notification is scoped to this panel only.
            let name = unsafe { NSWindowDidResignKeyNotification };
            defer(ui, name, &win, "deactivate")
        }));
    }

    pub fn shortcut_active(&self) -> bool {
        self.shortcuts.as_ref().is_some_and(Shortcuts::active)
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub fn icon_state(&self) -> (bool, bool) {
        (
            application().activationPolicy() == NSApplicationActivationPolicy::Regular,
            self.status.as_ref().is_some_and(StatusItem::is_visible),
        )
    }

    pub fn tray_active(&self) -> bool {
        self.status.as_ref().is_some_and(StatusItem::is_visible)
            || application().activationPolicy() == NSApplicationActivationPolicy::Regular
    }

    pub fn change_shortcut(&self, shortcut: &str) -> Result<(), String> {
        self.shortcuts
            .as_ref()
            .ok_or("测试未注册全局快捷键")?
            .change(shortcut)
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
