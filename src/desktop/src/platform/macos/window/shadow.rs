//! AppKit can add a one-pixel rectangular rim outside a transparent Metal
//! window. Draw the two V2 shadows on a non-interactive surface below it,
//! keeping the launcher bounds, hit testing and editor coordinates unchanged.
use crate::{App, Metrics, Palette};
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send, rc::Retained};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSBackingStoreType, NSBezierPath, NSColor, NSGraphicsContext, NSResponder, NSShadow, NSView,
    NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView,
    NSWindingRule, NSWindow, NSWindowAnimationBehavior, NSWindowCollectionBehavior,
    NSWindowOrderingMode, NSWindowStyleMask,
};
use objc2_foundation::{NSObject, NSPoint, NSRect, NSSize};
use slint::{Color, ComponentHandle};
use std::cell::Cell;

const PAD: f64 = 24.;

#[derive(Clone, Copy, PartialEq)]
struct Shape {
    radius: f64,
    depth: Color,
    contact: Color,
    dark: bool,
    frost: bool,
    pin_space: f64,
    pin: NSRect,
    pin_radius: f64,
    tab: bool,
    pin_color: Color,
}

impl Shape {
    fn new(ui: &App) -> Self {
        let metrics = ui.global::<Metrics>();
        let palette = ui.global::<Palette>();
        let tab = ui.get_pin_tab();
        Self {
            radius: metrics.get_radius().into(),
            depth: palette.get_frost_depth(),
            contact: palette.get_frost_contact(),
            dark: palette.get_dark(),
            frost: ui.get_frost_active(),
            pin_space: ui.get_pin_space().into(),
            pin: NSRect::new(
                NSPoint::new(ui.get_pin_x().into(), 0.),
                NSSize::new(ui.get_pin_width().into(), metrics.get_pin_height().into()),
            ),
            pin_radius: ui.get_pin_radius().into(),
            tab,
            pin_color: if tab {
                palette.get_frost_tab_shadow()
            } else {
                palette.get_frost_pin_shadow()
            },
        }
    }

    fn backdrop(self, view: &ShadowView, size: NSSize) {
        let existing = view.subviews();
        if !self.frost {
            for i in 0..existing.count() {
                existing.objectAtIndex(i).removeFromSuperview();
            }
            return;
        }
        // Keep both glass surfaces inside the matching plates. A one-point
        // inset keeps the system material out of the anti-aliased fringe.
        let body = NSRect::new(
            NSPoint::new(PAD, PAD),
            NSSize::new(
                size.width - 2. * PAD,
                (size.height - 2. * PAD - self.pin_space).max(0.),
            ),
        );
        let mut pin = self.pin;
        pin.origin = NSPoint::new(PAD + pin.origin.x, size.height - PAD - pin.size.height);
        for (i, (mut rect, radius)) in [(body, self.radius), (pin, self.pin_radius)]
            .into_iter()
            .enumerate()
        {
            if i == 1 && self.pin_space == 0. {
                if existing.count() > 1 {
                    existing.objectAtIndex(1).removeFromSuperview();
                }
                break;
            }
            let effect = if i < existing.count() {
                existing.objectAtIndex(i)
            } else {
                let glass = NSVisualEffectView::initWithFrame(
                    NSVisualEffectView::alloc(super::main_thread()),
                    rect,
                );
                glass.setMaterial(NSVisualEffectMaterial::Popover);
                glass.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
                glass.setState(NSVisualEffectState::Active);
                glass.setWantsLayer(true);
                view.addSubview(&glass);
                Retained::into_super(glass)
            };
            // SAFETY: Both names are immutable framework constants.
            let appearance = unsafe {
                if self.dark {
                    NSAppearanceNameDarkAqua
                } else {
                    NSAppearanceNameAqua
                }
            };
            effect.setAppearance(NSAppearance::appearanceNamed(appearance).as_deref());
            rect.origin.x += 1.;
            rect.origin.y += 1.;
            rect.size.width -= 2.;
            rect.size.height = (rect.size.height - 2.).max(0.);
            effect.setFrame(rect);
            if let Some(layer) = effect.layer() {
                layer.setCornerRadius(radius - 1.);
                layer.setMasksToBounds(true);
            }
        }
    }

    fn paint(self, bounds: NSRect) {
        // AppKit coordinates start at the lower left.
        let h = bounds.size.height - 2. * PAD - self.pin_space;
        if h <= 0. {
            return;
        }
        let rect = NSRect::new(
            NSPoint::new(PAD, PAD),
            NSSize::new(bounds.size.width - 2. * PAD, h),
        );
        let body =
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect, self.radius, self.radius);
        // Exclude the plates themselves, so a translucent tint never reveals
        // an opaque shadow source underneath it.
        NSGraphicsContext::saveGraphicsState_class();
        let exclude = |path: &NSBezierPath| {
            let outside = NSBezierPath::bezierPathWithRect(bounds);
            outside.setWindingRule(NSWindingRule::EvenOdd);
            outside.appendBezierPath(path);
            outside.addClip();
        };
        exclude(&body);
        let pin = (self.pin_space > 0.).then(|| {
            let mut r = self.pin;
            r.origin.x += PAD;
            r.origin.y = bounds.size.height - PAD - r.size.height;
            let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                r,
                self.pin_radius,
                self.pin_radius,
            );
            exclude(&path);
            if self.tab {
                // Clip the square base separately so even-odd fill cannot
                // reopen the overlap between it and the rounded tab.
                r.size.height *= 0.5;
                exclude(&NSBezierPath::bezierPathWithRect(r));
                path.appendBezierPathWithRect(r);
            }
            path
        });
        NSColor::blackColor().setFill();
        let draw = |path: &NSBezierPath, color: Color, dy: f64, blur: f64| {
            let shade = NSShadow::new();
            let c = |v: u8| f64::from(v) / 255.;
            let tint = NSColor::colorWithSRGBRed_green_blue_alpha(
                c(color.red()),
                c(color.green()),
                c(color.blue()),
                c(color.alpha()),
            );
            shade.setShadowColor(Some(&tint));
            shade.setShadowOffset(NSSize::new(0., -dy));
            shade.setShadowBlurRadius(blur);
            shade.set();
            path.fill();
        };
        draw(&body, self.depth, 5., if self.dark { 14. } else { 13. });
        draw(&body, self.contact, 1., if self.dark { 2. } else { 3. });
        if let Some(pin) = pin {
            let (y, blur) = if self.tab { (-2., 8.) } else { (3., 9.) };
            draw(&pin, self.pin_color, y, blur);
        }
        NSGraphicsContext::restoreGraphicsState_class();
    }
}

define_class!(
    // SAFETY: Main-thread NSView with value-only drawing state.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[name = "IGoLauncherShadow"]
    #[thread_kind = MainThreadOnly]
    #[ivars = Cell<Shape>]
    struct ShadowView;

    impl ShadowView {
        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) {
            self.ivars().get().paint(self.bounds());
        }
    }
);

pub(super) fn sync(ui: &App, parent: &NSWindow) {
    let mut frame = parent.frame();
    frame.origin.x -= PAD;
    frame.origin.y -= PAD;
    frame.size.width += PAD * 2.;
    frame.size.height += PAD * 2.;
    let shape = Shape::new(ui);
    if let Some(children) = parent.childWindows() {
        for i in 0..children.count() {
            let child = children.objectAtIndex(i);
            if let Some(view) = child
                .contentView()
                .and_then(|v| v.downcast::<ShadowView>().ok())
            {
                let changed = view.ivars().replace(shape) != shape;
                if child.frame() != frame || changed {
                    shape.backdrop(&view, frame.size);
                    view.setNeedsDisplay(true);
                    child.setFrame_display(frame, true);
                }
                return;
            }
        }
    }
    let mtm = super::main_thread();
    // SAFETY: Own this borderless window via Retained and the parent's
    // child list only. Disable the implicit release on close before use.
    let child = unsafe {
        let w = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            frame,
            NSWindowStyleMask::Borderless,
            NSBackingStoreType::Buffered,
            false,
        );
        w.setReleasedWhenClosed(false);
        w
    };
    child.setHasShadow(false);
    child.setOpaque(false);
    child.setBackgroundColor(Some(&NSColor::clearColor()));
    child.setIgnoresMouseEvents(true);
    child.setExcludedFromWindowsMenu(true);
    child.setAnimationBehavior(NSWindowAnimationBehavior::None);
    child.setCollectionBehavior(
        NSWindowCollectionBehavior::IgnoresCycle | NSWindowCollectionBehavior::Transient,
    );
    let view = ShadowView::alloc(mtm).set_ivars(Cell::new(shape));
    let rect = NSRect::new(NSPoint::default(), frame.size);
    // SAFETY: All ivars are initialized before calling NSView's initializer.
    let view: Retained<ShadowView> = unsafe { msg_send![super(view), initWithFrame:rect] };
    child.setContentView(Some(&view));
    shape.backdrop(&view, frame.size);
    // SAFETY: This is a new, independent child. AppKit tracks the parent's
    // movement and ordering, including hide, recall and Spaces transitions.
    unsafe { parent.addChildWindow_ordered(&child, NSWindowOrderingMode::Below) };
}

#[cfg(test)]
pub(super) fn check(ui: &App) {
    let launcher = super::window(ui);
    // During first presentation Slint's requested visibility can precede
    // AppKit ordering the window on screen. Compare native peers directly.
    let windows = super::application().windows();
    let mut count = 0;
    for i in 0..windows.count() {
        let win = windows.objectAtIndex(i);
        if win.isVisible()
            && win
                .contentView()
                .is_some_and(|view| view.downcast::<ShadowView>().is_ok())
        {
            count += 1;
            assert!(win.ignoresMouseEvents() && !win.hasShadow());
            let owner = win.parentWindow().expect("orphan launcher shadow");
            assert!(owner.isVisible() && !owner.hasShadow());
            let f = owner.frame();
            let shadow = win.frame();
            assert_eq!(shadow.origin.x, f.origin.x - PAD);
            assert_eq!(shadow.origin.y, f.origin.y - PAD);
            assert_eq!(shadow.size.width, f.size.width + 2. * PAD);
            assert_eq!(shadow.size.height, f.size.height + 2. * PAD);
        }
    }
    assert_eq!(
        count,
        usize::from(launcher.is_some_and(|win| win.isVisible())),
        "shadow must follow native launcher visibility"
    );
}
