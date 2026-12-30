//! Start AppKit's native file drag from the original left-drag event.
//! Only the drag pasteboard receives a file URL. Never move or delete the source.
use crate::{App, platform::window};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained, runtime::ProtocolObject,
};
use objc2_app_kit::{
    NSDragOperation, NSDraggingContext, NSDraggingItem, NSDraggingSession, NSDraggingSource,
    NSEvent, NSEventType, NSWorkspace,
};
use objc2_foundation::{
    NSArray, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSURL,
};
use slint::{ComponentHandle, platform::WindowEvent};
use std::cell::{Cell, OnceCell};

// The drag outlives the mouse callback. Keep one main-thread source alive,
// with a weak reference to the launcher only for the current gesture.
thread_local! {
    static SOURCE: OnceCell<Retained<DragSource>> = const { OnceCell::new() };
}

define_class!(
    // SAFETY: AppKit calls NSDraggingSource on the main thread. Its methods
    // below implement the signatures of the corresponding protocol selectors.
    #[unsafe(super(NSObject))]
    #[name = "IGoFileDragSource"]
    #[thread_kind = MainThreadOnly]
    #[ivars = Cell<Option<slint::Weak<App>>>]
    struct DragSource;

    unsafe impl NSObjectProtocol for DragSource {}

    unsafe impl NSDraggingSource for DragSource {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn operations(&self, _session: &NSDraggingSession, context: NSDraggingContext) -> NSDragOperation {
            if context == NSDraggingContext::OutsideApplication {
                NSDragOperation::Copy
            } else {
                NSDragOperation::None
            }
        }

        #[unsafe(method(ignoreModifierKeysForDraggingSession:))]
        fn ignore_modifiers(&self, _session: &NSDraggingSession) -> bool { true }

        #[unsafe(method(draggingSession:endedAtPoint:operation:))]
        fn ended(&self, _session: &NSDraggingSession, _point: NSPoint, _operation: NSDragOperation) {
            // AppKit consumes mouseUp even on cancellation. Release Slint's
            // pointer grab without synthesizing a click or reentering its UI.
            if let Some(ui) = self.ivars().take() {
                let _ = ui.upgrade_in_event_loop(|ui| {
                    ui.window().dispatch_event(WindowEvent::PointerExited);
                    ui.invoke_command("file-drag-end".into());
                });
            }
        }
    }
);

pub fn start(ui: &App, path: &str) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("拖放需要在主线程开始")?;
    let host = window::window(ui).ok_or("搜索窗口不可用")?;
    let view = host.contentView().ok_or("搜索视图不可用")?;
    let event = host.currentEvent().ok_or("拖动已结束")?;
    if event.r#type() != NSEventType::LeftMouseDragged
        || event.windowNumber() != host.windowNumber()
        || NSEvent::pressedMouseButtons() & 1 == 0
    {
        return Err("拖动已结束".into());
    }

    let path = NSString::from_str(path);
    let url = NSURL::fileURLWithPath(&path);
    let item = NSDraggingItem::initWithPasteboardWriter(
        NSDraggingItem::alloc(),
        ProtocolObject::from_ref(&*url),
    );
    let point = view.convertPoint_fromView(event.locationInWindow(), None);
    let frame = NSRect::new(
        NSPoint::new(point.x - 16., point.y - 16.),
        NSSize::new(32., 32.),
    );
    let icon = NSWorkspace::sharedWorkspace().iconForFile(&path);
    // SAFETY: NSImage is a supported dragging image, and frame uses the
    // initiating view's logical coordinate system (including Retina screens).
    unsafe { item.setDraggingFrame_contents(frame, Some(&icon)) };
    let items = NSArray::from_slice(&[&*item]);
    SOURCE.with(|cell| {
        let source = cell.get_or_init(|| {
            let this = DragSource::alloc(mtm).set_ivars(Cell::new(None));
            // SAFETY: The only superclass is NSObject; the ivar is initialized.
            unsafe { msg_send![super(this), init] }
        });
        source.ivars().set(Some(ui.as_weak()));
        let session = view.beginDraggingSessionWithItems_event_source(
            &items,
            &event,
            ProtocolObject::from_ref(&**source),
        );
        session.setAnimatesToStartingPositionsOnCancelOrFail(true);
    });
    Ok(())
}
