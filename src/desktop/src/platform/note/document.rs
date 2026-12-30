//! All selection offsets are RichEdit UTF-16 positions with one CR per
//! paragraph. Edit just the markers, leaving inline formatting untouched.
use super::{
    Control,
    lines::{list_changes, marker, paragraph, selected_lines},
    re, stream,
};
use crate::platform::note_common::{Marker, RULE};
use std::{mem::size_of, ops::Range};
use windows::core::Interface;
use windows_sys::Win32::{
    Foundation::POINT,
    Graphics::Gdi::{ClientToScreen, TA_BOTTOM},
    System::DataExchange::GetClipboardSequenceNumber,
    UI::{
        Controls::{EM_REPLACESEL, EM_SCROLLCARET},
        WindowsAndMessaging::WM_COPY,
    },
};

const BODY: i32 = 15 * 15; // RichEdit uses twips, at 96 logical dpi
// RTF uses half-points. Round down 19 logical pixels to keep the
// heading identity stable when a saved document is loaded again.
const HEADING: i32 = 28 * 10;

// Command, active-state bit, native mask and effect. Paragraph formatting
// deliberately leaves these independent inline styles intact.
const INLINE: [(&str, i32, re::CFM_MASK, re::CFE_EFFECTS); 4] = [
    ("bold", 2, re::CFM_BOLD, re::CFE_BOLD),
    ("italic", 4, re::CFM_ITALIC, re::CFE_ITALIC),
    ("underline", 128, re::CFM_UNDERLINE, re::CFE_UNDERLINE),
    ("strike", 256, re::CFM_STRIKEOUT, re::CFE_STRIKEOUT),
];

fn inline_mask() -> re::CFM_MASK {
    re::CFM_BOLD | re::CFM_ITALIC | re::CFM_UNDERLINE | re::CFM_STRIKEOUT
}

impl Control {
    pub(super) fn document(self) -> Option<re::ITextDocument> {
        let mut ole = std::ptr::null_mut::<std::ffi::c_void>();
        self.send(re::EM_GETOLEINTERFACE, 0, (&raw mut ole) as isize);
        if ole.is_null() {
            return None;
        }
        // SAFETY: RichEdit returned one owned IRichEditOle reference on
        // its UI thread. QueryInterface and Release stay on that thread.
        unsafe { re::IRichEditOle::from_raw(ole) }.cast().ok()
    }

    fn size(self) -> usize {
        let len = re::GETTEXTLENGTHEX {
            flags: re::GTL_NUMCHARS | re::GTL_PRECISE,
            codepage: 1200,
        };
        self.send(re::EM_GETTEXTLENGTHEX, (&raw const len) as usize, 0)
            .max(0) as usize
    }

    pub(super) fn text(self) -> Vec<u16> {
        let mut buf = vec![0u16; self.size() + 1];
        let query = re::GETTEXTEX {
            cb: (buf.len() * 2) as u32,
            flags: re::GT_DEFAULT,
            codepage: 1200,
            ..Default::default()
        };
        let n = self.send(
            re::EM_GETTEXTEX,
            (&raw const query) as usize,
            buf.as_mut_ptr() as isize,
        );
        buf.truncate(n.max(0) as usize);
        buf
    }

    pub(super) fn text_range(self, range: Range<usize>) -> Option<String> {
        // TOM preserves the requested end when the start splits an emoji or
        // a variation sequence. EM_GETTEXTRANGE can drop the final unit.
        let doc = self.document()?;
        let text = unsafe {
            doc.Range(range.start as i32, range.end as i32)
                .ok()?
                .GetText()
                .ok()?
        };
        Some(String::from_utf16_lossy(&text))
    }

    pub(super) fn selection(self) -> Range<usize> {
        let mut range = re::CHARRANGE::default();
        self.send(re::EM_EXGETSEL, 0, (&raw mut range) as isize);
        range.cpMin.max(0) as usize..range.cpMax.max(0) as usize
    }

    pub(super) fn select(self, range: Range<usize>) {
        let span = re::CHARRANGE {
            cpMin: range.start as i32,
            cpMax: range.end as i32,
        };
        self.send(re::EM_EXSETSEL, 0, (&raw const span) as isize);
    }

    pub(super) fn replace(self, value: &str) {
        let terminated: Vec<_> = value.encode_utf16().chain([0]).collect();
        self.send(EM_REPLACESEL, 1, terminated.as_ptr() as isize);
    }

    pub(super) fn paste(self) -> Result<(), String> {
        let mut value = arboard::Clipboard::new()
            .and_then(|mut c| c.get_text())
            .map_err(|_| "剪贴板没有可粘贴的文字")?;
        value.retain(|c| c != '\0' && c != '\u{fffc}');
        if value.is_empty() {
            return Ok(());
        }
        let value = value.replace("\r\n", "\r").replace('\n', "\r");
        let unchanged = self.size().saturating_sub(self.selection().len());
        if unchanged + value.encode_utf16().count() > stream::MAX {
            return Err(stream::TOO_LARGE.into());
        }
        self.replace(&value);
        Ok(())
    }

    fn copy_all(self) -> Result<(), String> {
        let count = self.size();
        if count == 0 {
            return Err("便签为空".into());
        }
        let sequence = unsafe { GetClipboardSequenceNumber() };
        let mut scroll = POINT::default();
        self.send(re::EM_GETSCROLLPOS, 0, (&raw mut scroll) as isize);
        let old = self.selection();
        self.select(0..count);
        self.send(WM_COPY, 0, 0);
        self.select(old);
        self.send(re::EM_SETSCROLLPOS, 0, (&raw const scroll) as isize);
        if unsafe { GetClipboardSequenceNumber() } == sequence {
            // WM_COPY has no result. If the native write was unavailable,
            // try the exact same text as Unicode and propagate any error.
            let text = String::from_utf16_lossy(&self.text()).replace('\r', "\r\n");
            arboard::Clipboard::new()
                .and_then(|mut board| board.set_text(text))
                .map_err(|_| "复制便签失败，请重试")?;
        }
        Ok(())
    }

    fn format(self) -> re::CHARFORMATW {
        let mut f = re::CHARFORMATW {
            cbSize: size_of::<re::CHARFORMATW>() as u32,
            ..Default::default()
        };
        self.send(
            re::EM_GETCHARFORMAT,
            re::SCF_SELECTION as usize,
            (&raw mut f) as isize,
        );
        f
    }

    fn apply(self, target: u32, mut f: re::CHARFORMATW) {
        f.cbSize = size_of::<re::CHARFORMATW>() as u32;
        self.send(
            re::EM_SETCHARFORMAT,
            target as usize,
            (&raw const f) as isize,
        );
    }

    pub(super) fn defaults(self) {
        let mut f = re::CHARFORMATW {
            dwMask: re::CFM_FACE | re::CFM_SIZE,
            yHeight: BODY,
            ..Default::default()
        };
        for (slot, ch) in f
            .szFaceName
            .iter_mut()
            .zip("Microsoft YaHei UI".encode_utf16())
        {
            *slot = ch;
        }
        self.apply(re::SCF_DEFAULT, f);
        let p = re::PARAFORMAT2 {
            Base: re::PARAFORMAT {
                cbSize: size_of::<re::PARAFORMAT2>() as u32,
                dwMask: re::PFM_LINESPACING | re::PFM_SPACEAFTER,
                ..Default::default()
            },
            // A minimum line height keeps tall glyphs and imported text unclipped.
            bLineSpacingRule: 3,
            dyLineSpacing: 26 * 15,
            dySpaceAfter: 0,
            ..Default::default()
        };
        self.send(re::EM_SETPARAFORMAT, 0, (&raw const p) as isize);
    }

    pub(super) fn colors(self, foreground: u32, background: u32) {
        let doc = self.document();
        // Theme changes must not occupy a step in the user's undo history.
        let suspended = doc.filter(|doc| unsafe { doc.Undo(re::tomSuspend.0) }.is_ok());
        self.send(re::EM_SETBKGNDCOLOR, 0, background as isize);
        let f = re::CHARFORMATW {
            dwMask: re::CFM_COLOR,
            crTextColor: windows::Win32::Foundation::COLORREF(foreground),
            ..Default::default()
        };
        self.apply(re::SCF_DEFAULT, f);
        self.apply(re::SCF_ALL, f);
        if let Some(doc) = suspended {
            let _ = unsafe { doc.Undo(re::tomResume.0) };
        }
    }

    pub(super) fn active(self) -> i32 {
        let f = self.format();
        let text = self.text();
        let current = marker(&text[paragraph(&text, self.selection().start)]);
        let mut active =
            current.mask() | i32::from(f.dwMask.contains(re::CFM_SIZE) && f.yHeight >= HEADING);
        for (_, bit, mask, effect) in INLINE {
            if f.dwMask.contains(mask) && f.dwEffects.contains(effect) {
                active |= bit;
            }
        }
        active
    }

    pub(super) fn command(self, op: &str) -> Result<(), String> {
        if op == "copy" {
            return self.copy_all();
        }
        self.style(op, None)
    }

    pub(super) fn apply_prefix(self, trigger: Range<usize>, op: &str) -> Result<(), String> {
        if trigger.is_empty() || trigger.end > self.size() {
            return Err("便签指令已失效".into());
        }
        self.style(op, Some(trigger))
    }

    fn style(self, op: &str, trigger: Option<Range<usize>>) -> Result<(), String> {
        self.send(re::EM_STOPGROUPTYPING, 0, 0);
        match op {
            "heading" => self.group(trigger, || {
                let on = self.format().yHeight < HEADING;
                self.paragraph_height(if on { HEADING } else { BODY });
            }),
            "plain" | "bullet" | "number" | "task" | "quote" => self.list(op, trigger)?,
            "rule" => self.rule(trigger.unwrap_or_else(|| self.selection()))?,
            "clear" => self.group(trigger, || {
                self.apply(
                    re::SCF_SELECTION,
                    re::CHARFORMATW {
                        dwMask: inline_mask(),
                        ..Default::default()
                    },
                );
            }),
            _ => {
                let (_, _, mask, effect) = INLINE
                    .into_iter()
                    .find(|&(name, ..)| name == op)
                    .ok_or("未知便签操作")?;
                self.group(trigger, || {
                    let old = self.format();
                    let mut f = re::CHARFORMATW {
                        dwMask: mask,
                        ..Default::default()
                    };
                    if !old.dwMask.contains(mask) || !old.dwEffects.contains(effect) {
                        f.dwEffects = effect;
                    }
                    self.apply(re::SCF_SELECTION, f);
                });
            }
        }
        self.send(EM_SCROLLCARET, 0, 0);
        Ok(())
    }

    fn rule(self, sel: Range<usize>) -> Result<(), String> {
        let text = self.text();
        let line = paragraph(&text, sel.start);
        let lead = if sel.start == line.start { "" } else { "\r" };
        let rule = format!("{lead}{RULE}\r");
        if text.len().saturating_sub(sel.len()) + rule.encode_utf16().count() > stream::MAX {
            return Err(stream::TOO_LARGE.into());
        }
        self.group(None, || {
            self.select(sel.clone());
            self.replace(&rule);
            let caret = self.selection().end;
            self.select(sel.start + lead.len()..caret.saturating_sub(1));
            // Keep the forty glyphs on one line even with a vertical
            // scrollbar or a heading immediately before the rule.
            self.regular(13 * 15);
            self.select(caret..caret);
            self.regular(BODY);
        });
        Ok(())
    }

    fn list(self, op: &str, trigger: Option<Range<usize>>) -> Result<(), String> {
        // Preflight the resulting text before editing so even a full
        // document keeps the typed command on failure.
        let mut text = self.text();
        let mut sel = if let Some(range) = &trigger {
            text.drain(range.clone());
            range.start..range.start
        } else {
            self.selection()
        };
        let changes = list_changes(&text, &sel, op, stream::MAX).ok_or(stream::TOO_LARGE)?;
        self.group(trigger, || {
            for change in changes.into_iter().rev() {
                change.adjust(&mut sel);
                self.select(change.range);
                self.replace(&change.prefix);
            }
            self.select(sel);
            if op == "plain" {
                self.paragraph_height(BODY);
            }
        });
        Ok(())
    }

    fn paragraph_height(self, height: i32) {
        let sel = self.selection();
        let span = selected_lines(&self.text(), &sel);
        if span != sel {
            self.select(span.clone());
        }
        self.apply(
            re::SCF_SELECTION,
            re::CHARFORMATW {
                dwMask: re::CFM_SIZE,
                yHeight: height,
                ..Default::default()
            },
        );
        if span != sel {
            self.select(sel);
        }
    }

    fn regular(self, height: i32) {
        self.apply(
            re::SCF_SELECTION,
            re::CHARFORMATW {
                dwMask: re::CFM_SIZE | inline_mask(),
                yHeight: height,
                ..Default::default()
            },
        );
    }

    // Prefix removal and the command form one native undo/redo step.
    fn group(self, trigger: Option<Range<usize>>, change: impl FnOnce()) {
        let group = self
            .document()
            .filter(|doc| unsafe { doc.BeginEditCollection() }.is_ok());
        if let Some(range) = trigger {
            self.select(range);
            self.replace("");
        }
        change();
        if let Some(doc) = group {
            let _ = unsafe { doc.EndEditCollection() };
        }
    }

    pub(super) fn enter(self, ctrl: bool) -> bool {
        let sel = self.selection();
        let text = self.text();
        let span = paragraph(&text, sel.start);
        let current = marker(&text[span.clone()]);
        if ctrl {
            if let Marker::Task(done) = current {
                self.check(span.start, done);
                return true;
            }
            return false;
        }
        if current == Marker::None
            && sel.start == span.end
            && sel.end == span.end
            && self.format().yHeight >= HEADING
        {
            self.replace("\r");
            self.regular(BODY);
            return true;
        }
        if current == Marker::None || sel.end > span.end {
            return false;
        }
        let content = span.start + current.prefix().encode_utf16().count();
        if content == span.end {
            self.select(span);
            self.replace("");
        } else if sel.start < content {
            self.select(span.start..span.start);
            let prefix = current.next().prefix();
            let caret = span.start + prefix.encode_utf16().count();
            self.replace(&format!("{prefix}\r"));
            self.select(caret..caret);
        } else {
            self.replace(&format!("\r{}", current.next().prefix()));
        }
        true
    }

    fn check(self, at: usize, done: bool) {
        let old = self.selection();
        self.select(at..at + 1);
        self.replace(if done { "☐" } else { "☑" });
        self.select(old);
    }

    pub(super) fn click(self, mut point: POINT) -> Option<()> {
        let doc = self.document()?;
        // SAFETY: TOM expects screen coordinates. Check both caret bounds
        // before toggling, since RangeFromPoint gives the nearest position.
        unsafe {
            if ClientToScreen(self.0, &mut point) == 0 {
                return None;
            }
            let hit = doc.RangeFromPoint(point.x, point.y).ok()?.GetStart().ok()? as usize;
            let text = self.text();
            let span = paragraph(&text, hit);
            let Marker::Task(done) = marker(&text[span.clone()]) else {
                return None;
            };
            let task = doc.Range(span.start as i32, span.start as i32 + 1).ok()?;
            let (mut x, mut y, mut right, mut bottom) = (0, 0, 0, 0);
            task.GetPoint(re::tomStart, &mut x, &mut y).ok()?;
            task.GetPoint(re::tomConstants(TA_BOTTOM as i32), &mut right, &mut bottom)
                .ok()?;
            if !(x..right).contains(&point.x) || !(y..bottom).contains(&point.y) {
                return None;
            }
            self.check(span.start, done);
            Some(())
        }
    }
}
