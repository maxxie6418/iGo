//! A pin decorates the visible lines of one paragraph, never the RTF.
use super::*;
use windows_sys::Win32::UI::Controls::{EM_GETFIRSTVISIBLELINE, EM_LINEINDEX, EM_LINELENGTH};

impl Hooks {
    pub(in crate::platform::note) fn set_pin(&self, index: Option<usize>) {
        if self.pin.replace(index) != index
            && let Some(edit) = self.edit()
        {
            unsafe {
                InvalidateRect(edit.0, null_mut(), 0);
            }
        }
    }
}

// TOM reports the actual edges of a wrapped range, including the last
// glyph before a soft break. Do not move the user's caret to measure it.
fn lines(edit: Control, index: usize, mut draw: impl FnMut(RECT)) -> Option<()> {
    let doc = edit.document()?;
    let mut clip = RECT::default();
    edit.send(EM_GETRECT, 0, (&raw mut clip) as isize);
    // SAFETY: all TOM ranges and message buffers belong to this UI thread.
    unsafe {
        let paragraph = doc.Range(0, 0).ok()?;
        let ordinal = i32::try_from(index).ok()?.checked_add(1)?;
        paragraph
            .SetIndex(re::tomParagraph.0, ordinal, re::tomExtend.0)
            .ok()?;
        let start = paragraph.GetStart().ok()?;
        // TOM includes the paragraph terminator, even at end of document.
        let end = paragraph.GetEnd().ok()? - 1;
        let first = edit.send(re::EM_EXLINEFROMCHAR, 0, start as isize);
        let visible = edit.send(EM_GETFIRSTVISIBLELINE, 0, 0);
        let dpi = GetDpiForWindow(edit.0).max(96) as i32;
        let thickness = (3 * dpi + 96) / 192;
        let client = re::tomClientCoord.0 | re::tomAllowOffClient.0;
        for row in first.max(visible).. {
            let a = edit.send(EM_LINEINDEX, row as usize, 0);
            if a < 0 || a >= end as isize {
                break;
            }
            let length = edit.send(EM_LINELENGTH, a as usize, 0);
            let b = ((a + length) as i32).min(end);
            let range = doc.Range(a as i32, b).ok()?;
            let (mut x, mut y, mut right, mut bottom) = (0, 0, 0, 0);
            range
                .GetPoint(re::tomConstants(client | re::tomStart.0), &mut x, &mut y)
                .ok()?;
            if y >= clip.bottom {
                break;
            }
            range
                .GetPoint(
                    re::tomConstants(client | Gdi::TA_BOTTOM as i32),
                    &mut right,
                    &mut bottom,
                )
                .ok()?;
            bottom -= (dpi + 48) / 96;
            let rect = RECT {
                left: x.min(right).max(clip.left),
                right: x.max(right).min(clip.right),
                top: (bottom - thickness).max(clip.top),
                bottom: bottom.min(clip.bottom),
            };
            if rect.left < rect.right && rect.top < rect.bottom {
                draw(rect);
            }
        }
    }
    Some(())
}

pub(super) fn paint(edit: Control, index: usize, color: u32, supplied: Gdi::HDC) {
    // WM_PRINTCLIENT supplies its own DC; WM_PAINT needs a fresh DC after
    // the system control has completed BeginPaint/EndPaint.
    unsafe {
        let dc = if supplied.is_null() {
            Gdi::GetDC(edit.0)
        } else {
            supplied
        };
        if dc.is_null() {
            return;
        }
        let brush = Gdi::CreateSolidBrush(color);
        if !brush.is_null() {
            lines(edit, index, |rect| {
                Gdi::FillRect(dc, &rect, brush);
            });
            Gdi::DeleteObject(brush);
        }
        if supplied.is_null() {
            Gdi::ReleaseDC(edit.0, dc);
        }
    }
}
