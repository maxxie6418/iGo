//! NSTextView owns editing, marked text and selection. All Slint callbacks are
//! queued so formatting a selection cannot re-enter the presentation state.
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
    NSAttributedStringNSStringDrawing, NSAutoresizingMaskOptions, NSColor, NSEvent,
    NSEventModifierFlags as Mods, NSPasteboard, NSPasteboardType, NSPasteboardTypeRTF,
    NSPasteboardTypeString, NSResponder, NSText, NSTextDelegate, NSTextInputClient, NSTextView,
    NSTextViewDelegate, NSView,
};
use objc2_foundation::{
    NSAttributedString, NSMutableAttributedString, NSNotification, NSObject, NSObjectProtocol,
    NSPoint, NSRange, NSRect, NSSize, NSString,
};
use slint::ComponentHandle;
use std::cell::{Cell, RefCell};

pub(super) struct Context {
    ui: slint::Weak<App>,
    length: Cell<Option<usize>>,
    // Preserve just the selected fragment, not a second copy of a long note.
    preedit: RefCell<Option<Retained<NSAttributedString>>>,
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
            // SAFETY: Forward the unmodified drawing request to NSTextView.
            let _: () = unsafe { msg_send![super(self), drawRect: rect] };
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
                // SAFETY: Forward all ordinary input and IME events unchanged.
                let _: () = unsafe { msg_send![super(self), keyDown: event] };
            }
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            // A native click bypasses the Slint toolbar's pointer handlers.
            // Leave F6 mode even when the click only toggles a checkbox.
            if let Some(ui) = self.ivars().ui.upgrade() && ui.get_tool_focus() >= 0 {
                ui.set_tool_focus(-1);
                if let Some(win) = self.window() { win.makeFirstResponder(Some(self)); }
            }
            if !self.composing() {
                let point = self.convertPoint_fromView(event.locationInWindow(), None);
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
            length: Cell::default(),
            preedit: RefCell::default(),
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
        let length = crate::platform::note_common::length(&self.string().to_string());
        cached.set(Some(length));
        length
    }

    pub(super) fn active(&self) -> i32 {
        let font = self.face();
        let marker = lines::current(&self.string(), self.selectedRange().location).1;
        font.heading as i32
            | ((font.bold as i32) << 1)
            | ((font.italic as i32) << 2)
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
        let selection = self.selectedRange();
        match op {
            "heading" | "bold" | "italic" => {
                let old = self.face();
                let change = |mut face: Face| {
                    match op {
                        "heading" => face.heading = !old.heading,
                        "bold" => face.bold = !old.bold,
                        _ => face.italic = !old.italic,
                    }
                    face
                };
                let span = if op == "heading" {
                    self.string().lineRangeForRange(selection)
                } else {
                    selection
                };
                if span.is_empty() {
                    self.set_face(change(old));
                    self.post("note-selection");
                    return true;
                }
                let fragment = self.contents().attributedSubstringFromRange(span);
                let styled = document::styled(&fragment, false, change);
                let applied = self.replace(span, &styled, selection);
                // Replacing a whole line leaves the previous typing attributes
                // at its end. Keep the next keystroke and the toolbar in sync.
                if applied && selection.is_empty() {
                    self.set_face(change(old));
                }
                applied
            }
            "task" | "bullet" | "number" => {
                let (range, value, updated) = lines::convert(&self.contents(), selection, op);
                self.replace(range, &value, updated)
            }
            "rule" => {
                let start = self.string().lineRangeForRange(selection).location;
                let before = if start == selection.location {
                    ""
                } else {
                    "\n"
                };
                self.insert(&Face::default().string(&format!("{before}{RULE}\n")))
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
        let action = match code {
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
            6 if flags == (Mods::Shift | Mods::Command) => {
                if let Some(undo) = self.undoManager()
                    && undo.canRedo()
                {
                    undo.redo()
                }
                return true;
            }
            6 if cmd => {
                if let Some(undo) = self.undoManager()
                    && undo.canUndo()
                {
                    undo.undo()
                }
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
