//! Keep AppKit as first responder for both native menus and slash completion.
//! The latter is drawn in the editor so searching can use the real input method.
use super::*;
use crate::platform::note_common::{markdown, slash_commands};
use objc2::sel;
use objc2_app_kit::NSImage;

fn item(menu: &NSMenu, title: &str, op: &str, key: &str, symbol: &str, enabled: bool) {
    let title = NSString::from_str(title);
    // SAFETY: igoNoteAction: accepts a single NSMenuItem sender. AppKit resolves
    // the first responder when invoked, without storing a raw view pointer.
    let entry = unsafe {
        let entry = menu.addItemWithTitle_action_keyEquivalent(
            &title,
            Some(sel!(igoNoteAction:)),
            &NSString::from_str(key),
        );
        entry.setRepresentedObject(Some(&NSString::from_str(op)));
        entry
    };
    entry.setEnabled(enabled);
    // Template images follow the menu's highlight, disabled and dark colors.
    if objc2::available!(macos = 11.0)
        && let Some(image) = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str(symbol),
            Some(&title),
        )
    {
        image.setTemplate(true);
        entry.setImage(Some(&image));
    }
}

impl NoteView {
    pub(super) fn context_menu(&self, event: Option<&NSEvent>) -> Option<Retained<NSMenu>> {
        self.close_slash();
        if self.composing() {
            return None;
        }
        let ui = self.ivars().ui.upgrade()?;
        ui.set_tool_focus(-1);
        self.window()?.makeFirstResponder(Some(self));
        if let Some(event) = event {
            let selection = self.selectedRange();
            let point = self.convertPoint_fromView(event.locationInWindow(), None);
            let at = self
                .characterIndexForInsertionAtPoint(point)
                .min(self.string().length());
            if at < selection.location || at > selection.end() {
                self.setSelectedRange(NSRange::new(at, 0));
            }
            // This is the native context click, outside a formatting callback.
            // Refresh paragraph actions before AppKit starts menu tracking.
            ui.invoke_command("note-selection".into());
        }
        let selected = !self.selectedRange().is_empty();
        let mtm = self.mtm();
        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        // SAFETY: Only inspect advertised pasteboard types, both immutable
        // framework constants. Decode clipboard content only on Paste.
        let types = unsafe { NSArray::from_slice(&[NSPasteboardTypeRTF, NSPasteboardTypeString]) };
        let can_paste = NSPasteboard::generalPasteboard()
            .availableTypeFromArray(&types)
            .is_some();
        let has_text = self.string().length() > 0;
        item(&menu, "复制", "selection", "c", "doc.on.doc", selected);
        item(&menu, "粘贴", "paste", "v", "doc.on.clipboard", can_paste);
        item(&menu, "全选", "all", "a", "square.dashed", has_text);
        item(&menu, "剪切", "cut", "x", "scissors", selected);
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        let (pin, pin_icon) = if ui.get_note_pinned() {
            ("取消置顶", "pin.slash")
        } else {
            ("置顶段落", "pin")
        };
        let (reminder, reminder_icon) = if ui.get_note_reminded() {
            ("管理提醒…", "bell.fill")
        } else {
            ("设置提醒…", "bell")
        };
        item(&menu, pin, "pin", "", pin_icon, has_text);
        item(&menu, reminder, "reminder", "", reminder_icon, has_text);
        Some(menu)
    }

    pub(super) fn run_menu_action(&self, item: &NSMenuItem) {
        let Some(name) = item
            .representedObject()
            .and_then(|o| o.downcast::<NSString>().ok())
        else {
            return;
        };
        if self.composing() {
            return;
        }
        let op = name.to_string();
        match op.as_str() {
            // SAFETY: A nil sender is allowed for standard edit actions.
            "selection" => unsafe { self.copy(None) },
            "cut" => unsafe { self.cut(None) },
            "all" => unsafe { self.selectAll(None) },
            "paste" => {
                self.read_board(&NSPasteboard::generalPasteboard(), true);
            }
            "pin" | "reminder" => {
                let _ = self.ivars().ui.upgrade_in_event_loop(move |ui| {
                    if ui.get_detached() {
                        ui.invoke_command(format!("desk-format-{op}").into());
                    } else {
                        ui.invoke_action("format".into(), op.into());
                    }
                });
            }
            _ => (),
        }
    }

    pub(super) fn undo_redo(&self, redo: bool) {
        if let Some(manager) = self.undoManager() {
            if redo && manager.canRedo() {
                manager.redo();
            } else if !redo && manager.canUndo() {
                manager.undo();
            }
        }
    }

    fn caret_rect(&self) -> Option<NSRect> {
        let window = self.window()?;
        let caret = NSRange::new(self.selectedRange().location, 0);
        // SAFETY: This range is in the current document. The actual range is optional.
        let screen =
            unsafe { self.firstRectForCharacterRange_actualRange(caret, std::ptr::null_mut()) };
        Some(self.convertRect_fromView(window.convertRectFromScreen(screen), None))
    }
}

#[derive(Clone, Copy)]
pub(super) struct Slash {
    start: usize,
    index: usize,
}

struct Matches {
    trigger: NSRange,
    choices: Vec<(&'static str, &'static str)>,
    index: usize,
}

const ROW: f64 = 24.;
const PAD: f64 = 4.;

impl NoteView {
    pub(in crate::platform::note) fn close_slash(&self) {
        if self.ivars().slash.take().is_some() {
            self.setNeedsDisplay(true);
        }
    }

    fn slash_text(&self) -> Option<(NSRange, String)> {
        let slash = self.ivars().slash.get()?;
        let caret = self.selectedRange();
        let len = caret.location.checked_sub(slash.start)?;
        if !caret.is_empty() || !(1..=32).contains(&len) || self.composing() {
            return None;
        }
        let trigger = NSRange::new(slash.start, len);
        let typed = self.string().substringWithRange(trigger).to_string();
        if !typed.strip_prefix('/')?.chars().all(char::is_alphanumeric) {
            return None;
        }
        Some((trigger, typed))
    }

    fn matches(&self) -> Option<Matches> {
        let (trigger, typed) = self.slash_text()?;
        let choices = slash_commands(&typed[1..]);
        let index = self
            .ivars()
            .slash
            .get()?
            .index
            .min(choices.len().checked_sub(1)?);
        Some(Matches {
            trigger,
            choices,
            index,
        })
    }

    pub(super) fn after_input(&self, before: NSRange, was_marked: bool, event: &NSEvent) {
        if self.composing() {
            return;
        }
        let after = self.selectedRange();
        if !was_marked
            && before.is_empty()
            && after.is_empty()
            && after.location == before.location + 1
        {
            // Only a freshly typed slash or space, never paste, cursor motion,
            // or a Chinese input method committing its candidate on Space.
            let text = self.string();
            let at = before.location;
            let ch = text.characterAtIndex(at);
            if ch == b' ' as u16 && event.keyCode() == 49 {
                let start = text.lineRangeForRange(before).location;
                if at - start <= 5 {
                    let prefix = text
                        .substringWithRange(NSRange::from(start..at))
                        .to_string();
                    if let Some(op) = markdown(&prefix) {
                        self.apply_format(op, Some(NSRange::from(start..after.location)));
                        return;
                    }
                }
            } else if ch == b'/' as u16
                && event.characters().is_some_and(|s| s.to_string() == "/")
                && (at == 0
                    || char::from_u32(text.characterAtIndex(at - 1) as u32)
                        .is_some_and(char::is_whitespace))
            {
                self.ivars().slash.set(Some(Slash {
                    start: at,
                    index: 0,
                }));
            }
        }
        if let Some(slash) = self.ivars().slash.get() {
            // A temporarily empty result set hides the list but keeps the
            // anchor so deleting a typo ("/hX" to "/h") can restore it.
            if self.slash_text().is_some() {
                self.ivars().slash.set(Some(Slash { index: 0, ..slash }));
                self.setNeedsDisplay(true);
            } else {
                self.close_slash();
            }
        }
    }

    pub(super) fn command_key(&self, code: u16) -> bool {
        if let Some(m) = self.matches() {
            match code {
                125 | 126 => {
                    let count = m.choices.len();
                    let step = if code == 125 { 1 } else { count - 1 };
                    self.ivars().slash.set(Some(Slash {
                        start: m.trigger.location,
                        index: (m.index + step) % count,
                    }));
                    self.setNeedsDisplay(true);
                    return true;
                }
                36 | 48 | 76 => return self.apply_format(m.choices[m.index].0, Some(m.trigger)),
                53 => {
                    self.close_slash();
                    return true;
                }
                _ => (),
            }
        }
        if matches!(
            code,
            36 | 48 | 53 | 76 | 97 | 115 | 116 | 119 | 121 | 123..=126
        ) {
            self.close_slash();
        }
        if matches!(code, 48 | 97)
            && self
                .ivars()
                .ui
                .upgrade()
                .is_some_and(|ui| ui.get_detached())
            && let Some(caret) = self.caret_rect()
            && let Some(menu) = self.context_menu(None)
        {
            let at = NSPoint::new(caret.origin.x, caret.origin.y + caret.size.height);
            menu.popUpMenuPositioningItem_atLocation_inView(None, at, Some(self));
            return true;
        }
        false
    }

    // In a small detached note, page the visible rows rather than clipping
    // commands off the bottom. Drawing and hit testing share the same layout.
    fn menu_rect(&self, m: &Matches) -> Option<(NSRect, usize)> {
        let caret = self.caret_rect()?;
        let visible = self.visibleRect();
        let below = caret.origin.y + caret.size.height + PAD;
        let bottom = visible.origin.y + visible.size.height;
        let room = bottom - below;
        let above = caret.origin.y - visible.origin.y - PAD;
        let count = m.choices.len();
        let up = room < count as f64 * ROW + 2. * PAD && above > room;
        let space = if up { above } else { room };
        let rows = count.min(((space - 2. * PAD) / ROW) as usize);
        if rows == 0 || visible.size.width < 120. {
            return None;
        }
        let h = rows as f64 * ROW + 2. * PAD;
        let w = 154f64.min(visible.size.width - 2. * PAD);
        let left = visible.origin.x + PAD;
        let x = caret.origin.x.clamp(
            left,
            (visible.origin.x + visible.size.width - w - PAD).max(left),
        );
        let y = if up { caret.origin.y - h - PAD } else { below };
        let first = m.index.saturating_sub(rows - 1);
        Some((NSRect::new(NSPoint::new(x, y), NSSize::new(w, h)), first))
    }

    pub(super) fn click_slash(&self, event: &NSEvent) -> bool {
        if let Some(m) = self.matches()
            && let Some((rect, first)) = self.menu_rect(&m)
        {
            let point = self.convertPoint_fromView(event.locationInWindow(), None);
            let y = point.y - rect.origin.y - PAD;
            if (rect.origin.x..rect.origin.x + rect.size.width).contains(&point.x)
                && (0.0..rect.size.height - 2. * PAD).contains(&y)
            {
                let index = first + (y / ROW) as usize;
                return self.apply_format(m.choices[index].0, Some(m.trigger));
            }
        }
        self.close_slash();
        false
    }

    pub(super) fn draw_slash(&self) {
        let Some(m) = self.matches() else { return };
        let Some((rect, first)) = self.menu_rect(&m) else {
            return;
        };
        let background = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect, 8., 8.);
        NSColor::controlBackgroundColor().setFill();
        background.fill();
        NSColor::separatorColor().setStroke();
        background.stroke();
        let mut y = rect.origin.y + PAD;
        let x = rect.origin.x + PAD;
        let rows = ((rect.size.height - 2. * PAD) / ROW) as usize;
        for (index, (_, title)) in m.choices.iter().enumerate().skip(first).take(rows) {
            let ink = if index == m.index {
                let r = NSRect::new(
                    NSPoint::new(x, y),
                    NSSize::new(rect.size.width - 2. * PAD, ROW),
                );
                NSColor::selectedContentBackgroundColor().setFill();
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, 5., 5.).fill();
                NSColor::selectedMenuItemTextColor()
            } else {
                NSColor::labelColor()
            };
            // SAFETY: Face builds a dictionary of supported AppKit attributes.
            let label = unsafe {
                NSAttributedString::initWithString_attributes(
                    NSAttributedString::alloc(),
                    &NSString::from_str(title),
                    Some(&Face::default().attributes(&ink)),
                )
            };
            label.drawAtPoint(NSPoint::new(x + 8., y + (ROW - label.size().height) / 2.));
            y += ROW;
        }
    }
}
