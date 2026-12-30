//! NSTextView owns editing, marked text and selection. Text notifications are
//! queued so formatting a selection cannot re-enter the presentation state.
#[path = "commands.rs"]
mod commands;

use super::{
    document::{self, Face},
    lines,
};
use crate::{
    App,
    platform::note_common::{Marker, RULE},
};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, ProtocolObject},
};
use objc2_app_kit::{
    NSAttributedStringNSStringDrawing, NSAutoresizingMaskOptions, NSBezierPath, NSColor, NSEvent,
    NSEventModifierFlags as Mods, NSFont, NSMenu, NSMenuItem, NSPasteboard, NSPasteboardType,
    NSPasteboardTypeRTF, NSPasteboardTypeString, NSResponder, NSText, NSTextDelegate,
    NSTextInputClient, NSTextView, NSTextViewDelegate, NSView,
};
use objc2_foundation::{
    NSArray, NSAttributedString, NSMutableAttributedString, NSNotification, NSObject,
    NSObjectProtocol, NSPoint, NSRange, NSRect, NSSize, NSString,
};
use slint::ComponentHandle;
use std::cell::{Cell, RefCell};

pub(super) struct Context {
    ui: slint::Weak<App>,
    tasks: RefCell<Vec<(usize, bool)>>,
    pin: Cell<Option<(usize, NSRange)>>,
    clocks: RefCell<Vec<(usize, String, String)>>,
    layout_width: Cell<f64>,
    length: Cell<Option<usize>>,
    // Preserve just the selected fragment, not a second copy of a long note.
    preedit: RefCell<Option<Retained<NSAttributedString>>>,
    slash: Cell<Option<commands::Slash>>,
}

define_class!(
    // SAFETY: This is an ordinary main-thread NSTextView subclass. AppKit owns
    // the text system. The delegate and Slint callback references are weak.
    #[unsafe(super(NSTextView, NSText, NSView, NSResponder, NSObject))]
    #[name = "IGoNoteView"]
    #[thread_kind = MainThreadOnly]
    #[ivars = Context]
    pub(super) struct NoteView;

    unsafe impl NSObjectProtocol for NoteView {}

    unsafe impl NSTextDelegate for NoteView {
        #[unsafe(method(textDidChange:))]
        fn changed(&self, _notification: &NSNotification) {
            self.setNeedsDisplay(true);
            if !self.composing() {
                self.ivars().length.set(None);
                self.ivars().pin.set(None);
                self.ivars().layout_width.set(0.);
                self.ivars().preedit.take();
                self.post("note-changed");
            }
        }
    }

    unsafe impl NSTextViewDelegate for NoteView {
        #[unsafe(method(textViewDidChangeSelection:))]
        fn selection_changed(&self, _notification: &NSNotification) {
            if !self.composing() { self.post("note-selection") }
        }
    }

    impl NoteView {
        #[unsafe(method_id(menuForEvent:))]
        fn menu_for_event(&self, event: &NSEvent) -> Option<Retained<NSMenu>> {
            self.context_menu(Some(event))
        }

        #[unsafe(method(igoNoteAction:))]
        fn menu_action(&self, item: &NSMenuItem) {
            self.run_menu_action(item);
        }

        #[unsafe(method(resignFirstResponder))]
        fn resign(&self) -> bool {
            self.close_slash();
            // SAFETY: Forward the responder change to NSTextView.
            unsafe { msg_send![super(self), resignFirstResponder] }
        }

        #[unsafe(method(setMarkedText:selectedRange:replacementRange:))]
        fn set_marked(&self, text: &AnyObject, selected: NSRange, replacement: NSRange) {
            if !self.composing() {
                let original = if replacement.location > self.string().length() {
                    self.selectedRange()
                } else { replacement };
                let fragment = self.contents().attributedSubstringFromRange(original);
                self.ivars().preedit.replace(Some(fragment));
            }
            // SAFETY: Forward the unchanged NSTextInputClient arguments.
            let _: () = unsafe { msg_send![super(self), setMarkedText:text, selectedRange:selected, replacementRange:replacement] };
        }

        #[unsafe(method(drawRect:))]
        fn draw(&self, rect: NSRect) {
            // NSTextView clips drawing to the text container. Restore the
            // original graphics state before painting the reminder margin.
            objc2_app_kit::NSGraphicsContext::saveGraphicsState_class();
            // SAFETY: Forward the unmodified drawing request to NSTextView.
            let _: () = unsafe { msg_send![super(self), drawRect: rect] };
            objc2_app_kit::NSGraphicsContext::restoreGraphicsState_class();
            if !self.composing() {
                self.draw_tasks(rect);
                self.draw_pin(rect);
                for (offset, _, caption) in self.ivars().clocks.borrow().iter() {
                    let Some(y) = self.clock_y(*offset) else { continue };
                    if y + 22. >= rect.origin.y && y <= rect.origin.y + rect.size.height {
                        self.draw_clock(y, caption);
                    }
                }
            }
            if self.string().length() == 0 && !self.composing() {
                let origin = self.textContainerOrigin();
                let attrs = Face::default().attributes(&NSColor::secondaryLabelColor());
                // SAFETY: The only attributes are the supported AppKit values.
                unsafe {
                    NSAttributedString::initWithString_attributes(
                        objc2::AnyThread::alloc(), &NSString::from_str("写点什么…"), Some(&attrs)
                    )
                }.drawAtPoint(NSPoint::new(origin.x + 5., origin.y + 1.));
            }
            if !self.composing() {
                self.draw_slash();
            }
        }

        #[unsafe(method(performKeyEquivalent:))]
        fn equivalent(&self, event: &NSEvent) -> bool {
            if self.is_focused() && self.shortcut(event) {
                true
            } else {
                // SAFETY: Preserve the native key-equivalent routing for other keys.
                unsafe { msg_send![super(self), performKeyEquivalent: event] }
            }
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if !self.shortcut(event) {
                let before = self.selectedRange();
                let composing = self.composing();
                // SAFETY: Forward all ordinary input and IME events unchanged.
                let _: () = unsafe { msg_send![super(self), keyDown: event] };
                self.after_input(before, composing, event);
            }
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            if self.click_slash(event) {
                return;
            }
            // A native click bypasses the Slint toolbar's pointer handlers.
            // Leave F6 mode even when the click only toggles a checkbox.
            if let Some(ui) = self.ivars().ui.upgrade() && ui.get_tool_focus() >= 0 {
                ui.set_tool_focus(-1);
                if let Some(win) = self.window() { win.makeFirstResponder(Some(self)); }
            }
            if !self.composing() {
                let point = self.convertPoint_fromView(event.locationInWindow(), None);
                if (self.clock_x()..self.clock_x()+92.).contains(&point.x) {
                    for (offset,id,_) in self.ivars().clocks.borrow().iter(){
                        if self.clock_y(*offset).is_some_and(|y|(y..y+22.).contains(&point.y)){
                            let op=format!("alarm:edit:{id}");
                            let _=self.ivars().ui.upgrade_in_event_loop(move |ui|ui.invoke_command(op.into()));
                            return;
                        }
                    }
                }
                let x = point.x - self.textContainerOrigin().x;
                if (3.0..=24.0).contains(&x) {
                    let index = self.characterIndexForInsertionAtPoint(point).min(self.string().length());
                    let (line, marker) = lines::current(&self.string(), index);
                    if index <= line.location + 1 && self.toggle_task(line.location, marker) {
                        return;
                    }
                }
            }
            // SAFETY: All clicks outside task marks retain standard selection.
            let _: () = unsafe { msg_send![super(self), mouseDown: event] };
        }

        #[unsafe(method(scrollWheel:))]
        fn wheel(&self, event: &NSEvent) {
            self.close_slash();
            // SAFETY: Forward the original scroll event to NSTextView.
            let _: () = unsafe { msg_send![super(self), scrollWheel: event] };
        }

        #[unsafe(method(paste:))]
        fn paste_text(&self, _sender: Option<&AnyObject>) {
            self.read_board(&NSPasteboard::generalPasteboard(), true);
        }

        #[unsafe(method(readSelectionFromPasteboard:))]
        fn read_selection(&self, board: &NSPasteboard) -> bool {
            self.read_board(board, true)
        }
        #[unsafe(method(readSelectionFromPasteboard:type:))]
        fn read_type(&self, board: &NSPasteboard, kind: &NSPasteboardType) -> bool {
            // SAFETY: This constant is a process-lifetime AppKit string.
            self.read_board(board, kind.isEqualToString(unsafe { NSPasteboardTypeRTF }))
        }
    }
);

impl NoteView {
    pub(super) fn create(
        ui: &App,
        size: NSSize,
        initial: &[u8],
        mtm: MainThreadMarker,
    ) -> Result<Retained<Self>, String> {
        let this = Self::alloc(mtm).set_ivars(Context {
            ui: ui.as_weak(),
            tasks: RefCell::default(),
            pin: Cell::default(),
            clocks: RefCell::default(),
            layout_width: Cell::default(),
            length: Cell::default(),
            preedit: RefCell::default(),
            slash: Cell::default(),
        });
        let frame = NSRect::new(NSPoint::default(), size);
        // SAFETY: initWithFrame: creates and retains the standard NSTextView
        // text system. The Rust ivars are installed before initialization.
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        view.setRichText(true);
        view.setEditable(true);
        view.setSelectable(true);
        view.setDrawsBackground(false);
        view.setImportsGraphics(false);
        view.setAllowsImageEditing(false);
        view.setUsesFontPanel(false);
        view.setUsesRuler(false);
        view.setAutomaticLinkDetectionEnabled(false);
        view.setAutomaticDataDetectionEnabled(false);
        view.setAutomaticQuoteSubstitutionEnabled(false);
        view.setAutomaticDashSubstitutionEnabled(false);
        view.setAutomaticTextReplacementEnabled(false);
        view.setContinuousSpellCheckingEnabled(false);
        view.setAutomaticSpellingCorrectionEnabled(false);
        view.setUsesAdaptiveColorMappingForDarkAppearance(false);
        view.setInsertionPointColor(Some(&NSColor::systemBlueColor()));
        view.setHorizontallyResizable(false);
        view.setVerticallyResizable(true);
        view.setMinSize(NSSize::new(0., size.height));
        view.setMaxSize(NSSize::new(f64::MAX, f64::MAX));
        view.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        view.setTextContainerInset(NSSize::new(15., 14.));
        // SAFETY: The original text container and storage belong to the
        // unmodified text system constructed by initWithFrame: above.
        let container = unsafe { view.textContainer() }.ok_or("无法创建便签排版区域")?;
        container.setSize(NSSize::new((size.width - 30.).max(1.), f64::MAX));
        container.setWidthTracksTextView(true);
        if !initial.is_empty() {
            let text = document::decode(initial)?;
            unsafe { view.textStorage() }
                .ok_or("无法创建便签正文")?
                .setAttributedString(&text);
        }
        view.setSelectedRange(NSRange::default());
        view.set_face(if view.string().length() == 0 {
            Face::default()
        } else {
            view.face_at(0)
        });
        view.setAllowsUndo(true);
        view.setDelegate(Some(ProtocolObject::from_ref(&*view)));
        view.unregisterDraggedTypes();
        Ok(view)
    }

    // Keep the accessible plain-text checkbox in the RTF. TextKit's temporary
    // attributes affect display only and do not create undo transactions.
    fn style_tasks(&self, text: &str) {
        use objc2_app_kit::{NSForegroundColorAttributeName, NSStrikethroughStyleAttributeName};
        use objc2_foundation::NSNumber;
        if self.composing() {
            return;
        }
        let mut tasks = self.ivars().tasks.borrow_mut();
        if tasks.is_empty() && !text.contains(['☑', '☐']) {
            return;
        }
        // SAFETY: Original TextKit layout manager, immutable system keys.
        let Some(layout) = (unsafe { self.layoutManager() }) else {
            return;
        };
        let (fg, strike) = unsafe {
            (
                NSForegroundColorAttributeName,
                NSStrikethroughStyleAttributeName,
            )
        };
        let all = NSRange::new(0, self.string().length());
        layout.removeTemporaryAttribute_forCharacterRange(fg, all);
        layout.removeTemporaryAttribute_forCharacterRange(strike, all);
        tasks.clear();
        let mut pos = 0;
        for line in text.split('\n') {
            let len = line.encode_utf16().count();
            if let Marker::Task(done) = Marker::parse(line) {
                tasks.push((pos, done));
                // SAFETY: The two-character task prefix and remaining range
                // were measured in UTF-16 on this same unmodified string.
                unsafe {
                    layout.addTemporaryAttribute_value_forCharacterRange(
                        fg,
                        &NSColor::clearColor(),
                        NSRange::new(pos, 1),
                    );
                    if done && len > 2 {
                        let body = NSRange::new(pos + 2, len - 2);
                        layout.addTemporaryAttribute_value_forCharacterRange(
                            strike,
                            &NSNumber::new_i32(1),
                            body,
                        );
                        layout.addTemporaryAttribute_value_forCharacterRange(
                            fg,
                            &NSColor::secondaryLabelColor(),
                            body,
                        );
                    }
                }
            }
            pos += len + 1;
        }
        self.setNeedsDisplay(true);
    }

    fn draw_tasks(&self, rect: NSRect) {
        let x = self.textContainerOrigin().x + 5.;
        if rect.origin.x > x + 15. {
            return;
        }
        let Ok(tasks) = self.ivars().tasks.try_borrow() else {
            return;
        };
        if tasks.is_empty() {
            return;
        }
        // SAFETY: Both components belong to this view's native text system.
        let (Some(layout), Some(container)) =
            (unsafe { (self.layoutManager(), self.textContainer()) })
        else {
            return;
        };
        let mut visible = rect;
        visible.origin.y -= self.textContainerOrigin().y;
        visible.origin.x = 0.;
        visible.size.width = container.size().width;
        let glyphs = layout.glyphRangeForBoundingRect_inTextContainer(visible, &container);
        // SAFETY: The range comes from this layout manager. No output range needed.
        let range = unsafe {
            layout.characterRangeForGlyphRange_actualGlyphRange(glyphs, std::ptr::null_mut())
        };
        for &(offset, done) in &tasks[tasks.partition_point(|t| t.0 < range.location)..] {
            if offset >= range.end() {
                break;
            }
            let Some(top) = self.clock_y(offset) else {
                continue;
            };
            let y = top + 4.;
            let bounds = NSRect::new(NSPoint::new(x + 0.75, y + 0.75), NSSize::new(13.5, 13.5));
            let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(bounds, 3.25, 3.25);
            path.setLineWidth(1.5);
            if done {
                NSColor::systemBlueColor().setFill();
                path.fill();
                NSColor::systemBlueColor().setStroke();
                path.stroke();
                NSColor::whiteColor().setStroke();
                let tick = NSBezierPath::bezierPath();
                tick.setLineWidth(1.6);
                tick.moveToPoint(NSPoint::new(x + 3.5, y + 7.5));
                tick.lineToPoint(NSPoint::new(x + 6.5, y + 10.5));
                tick.lineToPoint(NSPoint::new(x + 11.5, y + 4.5));
                tick.stroke();
            } else {
                NSColor::secondaryLabelColor().setStroke();
                path.stroke();
            }
        }
    }

    pub(super) fn set_pin(&self, index: Option<usize>) {
        let cached = &self.ivars().pin;
        // Committed edits invalidate the range in textDidChange. Moving the
        // caret, reparenting and reflow do not change character offsets.
        if cached.get().map(|(i, _)| i) == index {
            return;
        }
        cached.set(
            index.and_then(|i| {
                lines::pin_range(&self.string().to_string(), i).map(|range| (i, range))
            }),
        );
        self.setNeedsDisplay(true);
    }

    #[cfg(test)]
    pub(super) fn test_pin_range(&self) -> bool {
        let label = self.ivars().ui.unwrap().get_pin_label();
        if label.is_empty() {
            return false;
        }
        let (_, range) = self.ivars().pin.get().expect("missing native pin range");
        let text = self.string();
        assert!(range.end() <= text.length());
        let pinned = text.substringWithRange(range).to_string();
        assert_eq!(pinned.chars().take(240).collect::<String>(), label.as_str());
        true
    }

    // Draw over TextKit rather than modifying the document or the underline
    // attributes used by marked text. Resolve wrapping at every paint so a
    // reminder, a resize or detaching the editor cannot leave a stale line.
    fn draw_pin(&self, mut rect: NSRect) {
        let Some((_, range)) = self.ivars().pin.get() else {
            return;
        };
        let Some(ui) = self.ivars().ui.upgrade() else {
            return;
        };
        if range.end() > self.string().length() {
            return;
        }
        // SAFETY: Both objects belong to this view's original text system.
        let (Some(layout), Some(container)) =
            (unsafe { (self.layoutManager(), self.textContainer()) })
        else {
            return;
        };
        let origin = self.textContainerOrigin();
        rect.origin.y -= origin.y;
        rect.origin.x = 0.;
        rect.size.width = container.size().width;
        let visible = layout.glyphRangeForBoundingRect_inTextContainer(rect, &container);
        // SAFETY: This UTF-16 range belongs to the unmodified native string.
        let glyphs = unsafe {
            layout.glyphRangeForCharacterRange_actualCharacterRange(range, std::ptr::null_mut())
        };
        let mut start = glyphs.location.max(visible.location);
        let end = glyphs.end().min(visible.end());
        let red = ui.global::<crate::Palette>().get_pin_red();
        let c = |v: u8| f64::from(v) / 255.;
        NSColor::colorWithSRGBRed_green_blue_alpha(c(red.red()), c(red.green()), c(red.blue()), 1.)
            .setStroke();
        let path = NSBezierPath::bezierPath();
        path.setLineWidth(1.5);
        while start < end {
            let mut line = NSRange::default();
            // SAFETY: start is a valid character glyph and line is writable.
            let fragment =
                unsafe { layout.lineFragmentRectForGlyphAtIndex_effectiveRange(start, &mut line) };
            let next = end.min(line.end());
            if next <= start {
                break;
            }
            let bounds = layout
                .boundingRectForGlyphRange_inTextContainer(NSRange::from(start..next), &container);
            let baseline = fragment.origin.y + layout.locationForGlyphAtIndex(start).y;
            let y = origin.y + (baseline + 3.5).min(fragment.origin.y + fragment.size.height - 1.);
            let x = origin.x + bounds.origin.x;
            path.moveToPoint(NSPoint::new(x, y));
            path.lineToPoint(NSPoint::new(x + bounds.size.width, y));
            start = next;
        }
        path.stroke();
    }

    fn clock_y(&self, offset: usize) -> Option<f64> {
        if offset >= self.string().length() {
            return None;
        }
        // SAFETY: The view owns its original text system. Use document
        // coordinates even while reparenting the editor or drawing off screen.
        let layout = unsafe { self.layoutManager() }?;
        let glyph = layout.glyphIndexForCharacterAtIndex(offset);
        if glyph >= layout.numberOfGlyphs() {
            return None;
        }
        // SAFETY: The glyph exists and the output range is optional.
        let line = unsafe {
            layout.lineFragmentRectForGlyphAtIndex_effectiveRange(glyph, std::ptr::null_mut())
        };
        Some(self.textContainerOrigin().y + line.origin.y + 1.)
    }

    fn clock_x(&self) -> f64 {
        self.bounds().size.width - self.textContainerOrigin().x - 5. - 92.
    }

    fn draw_clock(&self, y: f64, caption: &str) {
        use objc2_app_kit::{NSFontAttributeName, NSForegroundColorAttributeName};
        let x = self.clock_x();
        let chip = NSRect::new(NSPoint::new(x, y), NSSize::new(92., 22.));
        let ink = if caption == "已到时" {
            NSColor::systemRedColor()
        } else {
            NSColor::systemBlueColor()
        };
        let dark = self
            .ivars()
            .ui
            .upgrade()
            .is_some_and(|ui| ui.global::<crate::Palette>().get_dark());
        if dark {
            NSColor::colorWithSRGBRed_green_blue_alpha(0.16, 0.23, 0.32, 1.).setFill();
        } else {
            NSColor::colorWithSRGBRed_green_blue_alpha(0.906, 0.961, 1., 1.).setFill();
        }
        NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(chip, 6., 6.).fill();
        let font = NSFont::monospacedDigitSystemFontOfSize_weight(
            if caption.chars().count() > 8 {
                10.
            } else {
                12.
            },
            0.23,
        );
        // SAFETY: Immutable AppKit keys and values, used for display only.
        let label = unsafe {
            let attrs = document::Attributes::from_slices(
                &[NSFontAttributeName, NSForegroundColorAttributeName],
                &[&font, &ink],
            );
            NSAttributedString::initWithString_attributes(
                NSAttributedString::alloc(),
                &NSString::from_str(caption),
                Some(&attrs),
            )
        };
        let size = label.size();
        label.drawAtPoint(NSPoint::new(
            x + 47. - size.width / 2.,
            y + 11. - size.height / 2.,
        ));
        ink.setStroke();
        let path = NSBezierPath::bezierPath();
        path.appendBezierPathWithOvalInRect(NSRect::new(
            NSPoint::new(x + 7., y + 6.),
            NSSize::new(10., 10.),
        ));
        path.moveToPoint(NSPoint::new(x + 12., y + 8.));
        path.lineToPoint(NSPoint::new(x + 12., y + 11.));
        path.lineToPoint(NSPoint::new(x + 14., y + 12.));
        path.moveToPoint(NSPoint::new(x + 79., y + 10.));
        path.lineToPoint(NSPoint::new(x + 82., y + 13.));
        path.lineToPoint(NSPoint::new(x + 85., y + 10.));
        path.stroke();
    }

    pub(super) fn update_layout(&self, detached: bool) {
        let inset = if detached {
            NSSize::new(13., 11.)
        } else {
            NSSize::new(14., 15.)
        };
        if self.textContainerInset() != inset {
            self.setTextContainerInset(inset);
            self.ivars().layout_width.set(0.);
        }
        self.reserve_clocks();
    }

    // Exclude only the first line alongside each reminder. Never mutate the
    // stored paragraph attributes, undo history or selection for a countdown.
    fn reserve_clocks(&self) {
        let width = self.bounds().size.width;
        if self.composing() || self.ivars().layout_width.replace(width) == width {
            return;
        }
        // SAFETY: This view owns its original TextKit container.
        let Some(container) = (unsafe { self.textContainer() }) else {
            return;
        };
        let origin = self.textContainerOrigin();
        let mut paths = Vec::new();
        container.setExclusionPaths(&NSArray::new());
        for (offset, _, _) in self.ivars().clocks.borrow().iter() {
            if let Some(y) = self.clock_y(*offset) {
                let rect = NSRect::new(
                    NSPoint::new(self.clock_x() - origin.x - 2., y - origin.y),
                    NSSize::new(104., 16.),
                );
                paths.push(NSBezierPath::bezierPathWithRect(rect));
                // Earlier paragraphs may wrap, so resolve the next offset
                // after TextKit has applied the preceding exclusion.
                container.setExclusionPaths(&NSArray::from_retained_slice(&paths));
            }
        }
    }
    pub(super) fn set_clocks(&self, values: Vec<(usize, String, String)>) {
        let old = self.ivars().clocks.borrow();
        let moved = !old.iter().map(|c| c.0).eq(values.iter().map(|c| c.0));
        let changed = *old != values;
        drop(old);
        if changed {
            self.ivars().clocks.replace(values);
            self.setNeedsDisplay(true);
        }
        if moved {
            self.ivars().layout_width.set(0.);
        }
        self.reserve_clocks();
    }
    fn post(&self, name: &'static str) {
        let _ = self
            .ivars()
            .ui
            .upgrade_in_event_loop(move |ui| ui.invoke_command(name.into()));
    }

    pub(super) fn is_focused(&self) -> bool {
        self.window()
            .and_then(|w| w.firstResponder())
            .is_some_and(|r| std::ptr::eq::<NSResponder>(&*r, std::ptr::from_ref(self).cast()))
    }

    pub(super) fn composing(&self) -> bool {
        self.hasMarkedText()
    }

    pub(super) fn cancel_marked(&self) {
        if self.composing() {
            let range = self.markedRange();
            let original = self.ivars().preedit.take();
            self.unmarkText();
            if let Some(original) = original
                && range.location <= self.string().length() && range.end() <= self.string().length()
                // SAFETY: AppKit owns this view's original text system.
                && let Some(storage) = unsafe { self.textStorage() }
            {
                storage.replaceCharactersInRange_withAttributedString(range, &original);
                self.setSelectedRange(NSRange::new(range.location, original.length()));
            }
            if let Some(context) = self.inputContext() {
                context.discardMarkedText();
            }
        }
    }

    pub(super) fn snapshot(&self) -> Result<Vec<u8>, String> {
        let source = self.contents();
        if self.composing() {
            let text = NSMutableAttributedString::initWithAttributedString(
                NSMutableAttributedString::alloc(),
                &source,
            );
            let original = self.ivars().preedit.borrow();
            let original = original.as_ref().ok_or("正在组字，稍后再保存便签")?;
            text.replaceCharactersInRange_withAttributedString(self.markedRange(), original);
            return Ok(document::encode(&text)?.to_vec());
        }
        Ok(document::encode(&source)?.to_vec())
    }

    pub(super) fn contents(&self) -> Retained<NSAttributedString> {
        self.attributedString()
    }

    fn face_at(&self, offset: usize) -> Face {
        Face::at(&self.contents(), offset, &mut NSRange::default())
    }

    fn face(&self) -> Face {
        let range = self.selectedRange();
        if range.is_empty() {
            Face::typing(&self.typingAttributes())
        } else {
            self.face_at(range.location)
        }
    }

    fn set_face(&self, face: Face) {
        // SAFETY: The dictionary contains only our supported AppKit attributes.
        unsafe { self.setTypingAttributes(&face.attributes(&NSColor::labelColor())) }
    }

    pub(super) fn length(&self) -> usize {
        let cached = &self.ivars().length;
        if let Some(length) = cached.get() {
            return length;
        }
        let text = self.string().to_string();
        self.style_tasks(&text);
        let length = crate::platform::note_common::length(&text);
        cached.set(Some(length));
        length
    }

    pub(super) fn active(&self) -> i32 {
        let font = self.face();
        let marker = lines::current(&self.string(), self.selectedRange().location).1;
        font.heading as i32
            | ((font.bold as i32) << 1)
            | ((font.italic as i32) << 2)
            | ((font.underline as i32) << 7)
            | ((font.strike as i32) << 8)
            | marker.mask()
    }

    fn replace(&self, span: NSRange, value: &NSAttributedString, selection: NSRange) -> bool {
        // Validated replacement lets AppKit register one undo transaction
        // and notify observers just as it does for normal keyboard input.
        if !self.performValidatedReplacementInRange_withAttributedString(span, value) {
            return false;
        }
        self.setSelectedRange(selection);
        self.scrollRangeToVisible(selection);
        true
    }

    pub(super) fn insert(&self, text: &NSAttributedString) -> bool {
        let range = self.selectedRange();
        self.replace(range, text, NSRange::new(range.location + text.length(), 0))
    }

    fn toggle_task(&self, at: usize, marker: Marker) -> bool {
        let Marker::Task(done) = marker else {
            return false;
        };
        let mark = Face::default().string(if done { "☐" } else { "☑" });
        self.replace(NSRange::new(at, 1), &mark, self.selectedRange())
    }

    fn newline(&self) -> bool {
        let selected = self.selectedRange();
        if !selected.is_empty() {
            return false;
        }
        let text = self.string();
        let (range, marker) = lines::current(&text, selected.location);
        if marker == Marker::None {
            if self.face().heading
                && text
                    .substringWithRange(NSRange::from(selected.location..range.end()))
                    .to_string()
                    .trim_end_matches(['\r', '\n'])
                    .is_empty()
            {
                let inserted = self.insert(&Face::default().string("\n"));
                if inserted {
                    self.set_face(Face::default())
                }
                return inserted;
            }
            return false;
        }
        let prefix = marker.prefix();
        if selected.location < range.location + prefix.encode_utf16().count() {
            return false;
        }
        if text.substringWithRange(range).to_string().trim_end() == prefix.trim_end() {
            return self.replace(
                NSRange::new(range.location, prefix.encode_utf16().count()),
                &Face::default().string(""),
                NSRange::new(range.location, 0),
            );
        }
        self.insert(&Face::default().string(&format!("\n{}", marker.next().prefix())))
    }

    pub(super) fn format(&self, op: &str) -> bool {
        self.apply_format(op, None)
    }

    fn apply_format(&self, op: &str, trigger: Option<NSRange>) -> bool {
        self.close_slash();
        let selection = trigger.unwrap_or_else(|| self.selectedRange());
        match op {
            "bold" | "italic" | "underline" | "strike" | "clear" => {
                let old = self.face();
                let change = |mut face: Face| {
                    match op {
                        "bold" => face.bold = !old.bold,
                        "italic" => face.italic = !old.italic,
                        "underline" => face.underline = !old.underline,
                        "strike" => face.strike = !old.strike,
                        _ => {
                            face = Face {
                                heading: face.heading,
                                ..Face::default()
                            }
                        }
                    }
                    face
                };
                if selection.is_empty() {
                    self.set_face(change(old));
                    self.post("note-selection");
                    return true;
                }
                let fragment = self.contents().attributedSubstringFromRange(selection);
                let styled = document::styled(&fragment, false, change);
                self.replace(selection, &styled, selection)
            }
            "plain" | "heading" | "task" | "bullet" | "number" | "quote" => {
                let old = self.face();
                let heading = op == "heading" && !old.heading;
                let (range, value, updated) =
                    lines::convert(&self.contents(), selection, op, trigger.is_some(), heading);
                if (!range.is_empty() || value.length() > 0)
                    && !self.replace(range, &value, updated)
                {
                    return false;
                }
                if updated.is_empty() && matches!(op, "plain" | "heading") {
                    // TextKit loses typing attributes when removing the last
                    // characters of an empty heading, e.g. after "## ".
                    self.set_face(Face { heading, ..old });
                    self.post("note-selection");
                }
                true
            }
            "rule" => {
                // Only a recognized shortcut may replace text with a divider.
                if trigger.is_none() && !selection.is_empty() {
                    return false;
                }
                let start = self.string().lineRangeForRange(selection).location;
                let before = if start == selection.location {
                    ""
                } else {
                    "\n"
                };
                let line = Face::default().string(&format!("{before}{RULE}\n"));
                self.replace(
                    selection,
                    &line,
                    NSRange::new(selection.location + line.length(), 0),
                )
            }
            _ => false,
        }
    }

    fn read_board(&self, board: &NSPasteboard, rich: bool) -> bool {
        if self.composing() {
            return false;
        }
        // SAFETY: Immutable AppKit pasteboard type constants.
        if rich
            && let Some(data) = board.dataForType(unsafe { NSPasteboardTypeRTF })
            && data.length() <= 16 * 1024 * 1024
            && let Ok(content) = document::decode(&data.to_vec())
        {
            return self.insert(&content);
        }
        if let Some(value) = board.stringForType(unsafe { NSPasteboardTypeString }) {
            let plain = value.to_string().replace("\r\n", "\n").replace('\r', "\n");
            return self.insert(&self.face().string(&plain));
        }
        false
    }

    fn shortcut(&self, event: &NSEvent) -> bool {
        if self.composing() {
            return false;
        }
        let flags =
            event.modifierFlags() & (Mods::Control | Mods::Command | Mods::Shift | Mods::Option);
        let code = event.keyCode();
        let cmd = flags == Mods::Command;
        let plain = flags.is_empty();
        if plain && self.command_key(code) {
            return true;
        }
        if flags.intersects(Mods::Command | Mods::Control) {
            self.close_slash();
        }
        let action = match code {
            48 if flags == Mods::Shift
                && self
                    .ivars()
                    .ui
                    .upgrade()
                    .is_some_and(|ui| !ui.get_detached()) =>
            {
                if let Some(win) = self.window()
                    && let Some(parent) = win.contentView()
                {
                    win.makeFirstResponder(Some(&parent));
                }
                "note-input"
            }
            48 if plain => "note-next",
            97 if plain => "note-tools",
            122 if plain => "settings",
            53 if plain => "back",
            43 if cmd => "settings",
            49 if flags == (Mods::Control | Mods::Shift) => "toggle",
            13 if cmd => "native-hide",
            12 if cmd => "quit",
            36 | 76 if cmd || flags == Mods::Control => {
                let (line, marker) = lines::current(&self.string(), self.selectedRange().location);
                return self.toggle_task(line.location, marker);
            }
            36 | 76 if plain => return self.newline(),
            11 if cmd => return self.format("bold"),
            34 if cmd => return self.format("italic"),
            32 if cmd => return self.format("underline"),
            7 if flags == (Mods::Shift | Mods::Command) => return self.format("strike"),
            42 if cmd => return self.format("clear"),
            // SAFETY: A nil sender is allowed for standard edit actions.
            0 if cmd => {
                unsafe { self.selectAll(None) };
                return true;
            }
            8 if cmd => {
                unsafe { self.copy(None) };
                return true;
            }
            7 if cmd => {
                unsafe { self.cut(None) };
                return true;
            }
            9 if cmd => {
                self.read_board(&NSPasteboard::generalPasteboard(), true);
                return true;
            }
            6 if cmd || flags == (Mods::Shift | Mods::Command) => {
                self.undo_redo(!cmd);
                return true;
            }
            _ => return false,
        };
        if !event.isARepeat() {
            if self
                .ivars()
                .ui
                .upgrade()
                .is_some_and(|ui| ui.get_detached())
            {
                self.post(match action {
                    "back" | "native-hide" => "desk-close",
                    "note-next" | "note-tools" => "desk-tools",
                    _ => action,
                })
            } else {
                self.post(action)
            }
        }
        true
    }
}
