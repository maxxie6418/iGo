//! Timers live in the RichEdit margin. Use the same client rectangles for
//! paint and hit testing, without touching document formatting or selection.
use super::*;
use Gdi::*;
use windows_sys::Win32::UI::Controls::EM_SETRECT;

type Rows = Rc<[(usize, String, String)]>;
pub(super) type Clocks = std::cell::RefCell<Rows>;

fn px(edit: Control) -> impl Fn(i32) -> i32 {
    let dpi = unsafe { GetDpiForWindow(edit.0) }.max(96) as i32;
    move |n| (n * dpi + 48) / 96
}
fn bounds(edit: Control) -> RECT {
    let mut r = RECT::default();
    edit.send(EM_GETRECT, 0, (&raw mut r) as isize);
    r
}

impl Hooks {
    pub(in crate::platform::note) fn set_clocks(&self, rows: Rows) {
        let prev = self.clocks.replace(rows.clone());
        let Some(edit) = self.edit() else { return };
        if rows.is_empty() && prev.is_empty() {
            return;
        }
        let mut r = bounds(edit);
        let mut client = RECT::default();
        unsafe {
            GetClientRect(edit.0, &mut client);
        }
        // Control::layout resets the symmetric margins on each resize.
        let reserve = if rows.is_empty() { 0 } else { px(edit)(98) };
        let right = (client.right - r.left - reserve).max(r.left + 1);
        if r.right != right {
            r.right = right;
            edit.send(EM_SETRECT, 0, (&raw const r) as isize);
            unsafe {
                InvalidateRect(edit.0, null_mut(), 1);
            }
        } else if !Rc::ptr_eq(&prev, &rows) {
            client.left = r.right;
            unsafe {
                InvalidateRect(edit.0, &client, 1);
            }
        }
    }

    fn visible_clocks(&self, edit: Control, mut visit: impl FnMut(RECT, &str, &str)) {
        let rows = self.clocks.borrow();
        if rows.is_empty() {
            return;
        }
        let Some(doc) = edit.document() else { return };
        let r = bounds(edit);
        let p = px(edit);
        let flags =
            re::tomConstants(re::tomClientCoord.0 | re::tomAllowOffClient.0 | re::tomStart.0);
        for (offset, id, caption) in rows.iter() {
            let (mut x, mut y) = (0, 0);
            // TOM positions are UTF-16 offsets with one CR per paragraph.
            unsafe {
                let Ok(range) = doc.Range(*offset as i32, *offset as i32) else {
                    continue;
                };
                if range.GetPoint(flags, &mut x, &mut y).is_err() {
                    continue;
                }
            }
            if y >= r.bottom {
                break;
            }
            if y < r.top || y + p(20) > r.bottom {
                continue;
            }
            visit(
                RECT {
                    left: r.right + p(6),
                    right: r.right + p(98),
                    top: y,
                    bottom: y + p(20),
                },
                id,
                caption,
            );
        }
    }

    pub(in crate::platform::note) fn clock_at(&self, edit: Control, pt: POINT) -> Option<String> {
        let mut hit = None;
        self.visible_clocks(edit, |r, id, _| {
            if (r.left..r.right).contains(&pt.x) && (r.top..r.bottom).contains(&pt.y) {
                hit = Some(id.to_owned());
            }
        });
        hit
    }

    pub(super) fn paint_clocks(&self, edit: Control, supplied: HDC) {
        if self.clocks.borrow().is_empty() {
            return;
        }
        let p = px(edit);
        let dark = self.dark.get();
        // Restore all DC state, including when printing into a caller's bitmap.
        unsafe {
            let dc = if supplied.is_null() {
                GetDC(edit.0)
            } else {
                supplied
            };
            if dc.is_null() {
                return;
            }
            let saved = SaveDC(dc);
            if saved != 0 {
                let font = CreateFontW(
                    -p(12),
                    0,
                    0,
                    0,
                    FW_NORMAL as i32,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET as u32,
                    0,
                    0,
                    CLEARTYPE_QUALITY as u32,
                    0,
                    windows_sys::w!("Microsoft YaHei UI"),
                );
                SelectObject(dc, font);
                SetBkMode(dc, TRANSPARENT as i32);
                SelectObject(dc, GetStockObject(DC_BRUSH));
                SelectObject(dc, GetStockObject(DC_PEN));
                let bg = if dark { 0x523b29 } else { 0xfff5e7 };
                SetDCBrushColor(dc, bg);
                self.visible_clocks(edit, |mut r, _, label| {
                    let ink = if label == "已到时" {
                        self.pin_color.get()
                    } else if dark {
                        0xffbf77
                    } else {
                        0xc86705
                    };
                    SetDCPenColor(dc, bg);
                    RoundRect(dc, r.left, r.top, r.right, r.bottom, p(10), p(10));
                    SetDCPenColor(dc, ink);
                    let x = r.left + p(12);
                    let y = r.top + p(10);
                    Ellipse(dc, x - p(5), y - p(5), x + p(5) + 1, y + p(5) + 1);
                    MoveToEx(dc, x, y - p(3), null_mut());
                    LineTo(dc, x, y);
                    LineTo(dc, x + p(3), y + p(2));
                    SetTextColor(dc, ink);
                    r.left += p(19);
                    let text: Vec<u16> = label.encode_utf16().collect();
                    DrawTextW(
                        dc,
                        text.as_ptr(),
                        text.len() as i32,
                        &mut r,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );
                });
                RestoreDC(dc, saved);
                DeleteObject(font);
            }
            if supplied.is_null() {
                ReleaseDC(edit.0, dc);
            }
        }
    }
}
