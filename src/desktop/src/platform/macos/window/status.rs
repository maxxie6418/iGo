//! Native menu-bar recall and the Dock icon for unbundled development runs.
use super::{application, main_thread};
use crate::App;
use objc2::{
    AnyThread, DefinedClass, MainThreadOnly, define_class, msg_send, rc::Retained,
    runtime::AnyObject, sel,
};
use objc2_app_kit::{NSImage, NSSquareStatusItemLength, NSStatusBar, NSStatusItem};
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
        fn show_panel(&self, _sender: &AnyObject) {
            let _ = self.ivars().upgrade_in_event_loop(|ui| ui.invoke_command("show".into()));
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
