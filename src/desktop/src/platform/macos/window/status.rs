//! Native menu-bar recall and the Dock icon for unbundled development runs.
use super::{application, main_thread};
use crate::App;
use objc2::{AnyThread, DefinedClass, MainThreadOnly, define_class, msg_send, rc::Retained, sel};
use objc2_app_kit::{
    NSEventMask, NSEventModifierFlags, NSEventType, NSImage, NSMenu, NSMenuItem,
    NSSquareStatusItemLength, NSStatusBar, NSStatusBarButton, NSStatusItem,
};
use objc2_foundation::{NSBundle, NSCopying, NSData, NSObject, NSSize, NSString};
use slint::ComponentHandle;

type Ui = slint::Weak<App>;

define_class!(
    // SAFETY: AppKit dispatches the button's target action on the main thread.
    #[unsafe(super(NSObject))]
    #[name = "IGoStatusTarget"]
    #[thread_kind = MainThreadOnly]
    #[ivars = Ui]
    struct StatusTarget;

    impl StatusTarget {
        #[unsafe(method(showPanel:))]
        fn show_panel(&self, sender: &NSStatusBarButton) {
            if let Some(event) = application().currentEvent()
                && (event.r#type() == NSEventType::RightMouseUp || event.modifierFlags().contains(NSEventModifierFlags::Control))
            {
                let menu = NSMenu::new(main_thread());
                let automatic = self.ivars().upgrade().is_some_and(|ui| ui.get_auto_index());
                for (tag, title) in ["打开 iGo", "设置", "自动索引", "退出"].iter().enumerate() {
                    if tag == 3 {
                        menu.addItem(&NSMenuItem::separatorItem(main_thread()));
                    }
                    // SAFETY: the menu tracks synchronously and this target
                    // implements statusCommand: with an NSMenuItem argument.
                    let item = unsafe {
                        let item = menu.addItemWithTitle_action_keyEquivalent(
                            &NSString::from_str(title), Some(sel!(statusCommand:)), &NSString::from_str("")
                        );
                        item.setTarget(Some(self));
                        item
                    };
                    item.setTag(tag as isize);
                    if tag == 2 && automatic { item.setState(1); }
                }
                NSMenu::popUpContextMenu_withEvent_forView(&menu, &event, sender);
            } else {
                let _ = self.ivars().upgrade_in_event_loop(|ui| ui.invoke_command("show".into()));
            }
        }

        #[unsafe(method(statusCommand:))]
        fn status_command(&self, item: &NSMenuItem) {
            let command = match item.tag() {
                0 => "show",
                1 => "settings",
                2 => "toggle-auto-index",
                3 => "quit",
                _ => return,
            };
            let _ = self.ivars().upgrade_in_event_loop(move |ui| ui.invoke_command(command.into()));
        }
    }
);

pub(super) struct StatusItem {
    item: Retained<NSStatusItem>,
    // NSControl holds a weak reference to its target.
    _target: Retained<StatusTarget>,
}

impl StatusItem {
    pub(super) fn install(ui: &App) -> Option<Self> {
        let mtm = main_thread();
        let data = NSData::with_bytes(include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/iGo.png"
        )));
        let image = NSImage::initWithData(NSImage::alloc(), &data)?;
        // Preserve the packaged .icns and its Dock-specific margins.
        if NSBundle::mainBundle()
            .objectForInfoDictionaryKey(&NSString::from_str("CFBundleIconFile"))
            .is_none()
        {
            // SAFETY: pass a non-null, full-sized image on the main thread.
            unsafe { application().setApplicationIconImage(Some(&image.copy())) };
        }

        let bar = NSStatusBar::systemStatusBar();
        let item = bar.statusItemWithLength(NSSquareStatusItemLength);
        let Some(button) = item.button(mtm) else {
            bar.removeStatusItem(&item);
            return None;
        };
        let label = NSString::from_str("显示 iGo");
        image.setSize(NSSize::new(18., 18.));
        image.setTemplate(false);
        image.setAccessibilityDescription(Some(&label));
        button.setImage(Some(&image));
        button.setToolTip(Some(&label));
        button.sendActionOn(NSEventMask::LeftMouseUp | NSEventMask::RightMouseUp);
        let this = StatusTarget::alloc(mtm).set_ivars(ui.as_weak());
        // SAFETY: NSObject's init takes no arguments. The retained target
        // implements showPanel: with the signature expected by NSControl.
        let target: Retained<StatusTarget> = unsafe { msg_send![super(this), init] };
        unsafe {
            button.setTarget(Some(&target));
            button.setAction(Some(sel!(showPanel:)));
        }
        Some(Self {
            item,
            _target: target,
        })
    }

    pub(super) fn is_visible(&self) -> bool {
        self.item.isVisible()
    }
}

impl Drop for StatusItem {
    fn drop(&mut self) {
        NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
    }
}
