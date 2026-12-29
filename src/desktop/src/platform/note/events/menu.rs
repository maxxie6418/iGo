//! Native context menu. RichEdit keeps its selection while the menu tracks.
use super::*;
use slint::ComponentHandle;
use windows_sys::Win32::UI::Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODS_SELECTED, ODT_MENU};

pub(super) fn caret(edit: Control) -> POINT {
    let mut point = POINT::default();
    unsafe {
        GetCaretPos(&mut point);
        Gdi::ClientToScreen(edit.0, &mut point);
    }
    point
}

fn menu_point(edit: Control, msg: u32, lp: isize) -> POINT {
    if msg == WM_CONTEXTMENU && lp == -1 {
        return caret(edit);
    }
    let mut point = POINT {
        x: lp as i16 as i32,
        y: (lp >> 16) as i16 as i32,
    };
    if msg == WM_CONTEXTMENU {
        unsafe {
            Gdi::ScreenToClient(edit.0, &mut point);
        }
    }
    // RichEdit's EM_CHARFROMPOS takes a POINTL pointer, unlike EDIT.
    const RICH_CHAR_FROM_POS: u32 = WM_USER + 39;
    let pos = edit.send(RICH_CHAR_FROM_POS, 0, (&raw const point) as isize);
    let sel = edit.selection();
    if let Ok(i) = usize::try_from(pos)
        && (sel.is_empty() || i < sel.start || i > sel.end)
    {
        edit.select(i..i);
    }
    unsafe {
        Gdi::ClientToScreen(edit.0, &mut point);
    }
    point
}

#[derive(Clone, Copy)]
pub(super) struct Menu {
    dpi: i32,
    dark: bool,
    pinned: bool,
    reminded: bool,
    selected: bool,
    can_paste: bool,
    nonempty: bool,
}

type Row = (&'static str, &'static str, &'static str, &'static str, bool);

impl Menu {
    // Keep native menu tracking and keyboard navigation. Only the six
    // visible rows are owner-drawn, with a gap before paragraph actions.
    fn rows(self) -> [Row; 6] {
        [
            ("selection", "复制", "Ctrl+C", "\u{e8c8}", self.selected),
            ("paste", "粘贴", "Ctrl+V", "\u{e77f}", self.can_paste),
            ("all", "全选", "Ctrl+A", "\u{e8b3}", self.nonempty),
            ("cut", "剪切", "Ctrl+X", "\u{e8c6}", self.selected),
            (
                "pin",
                if self.pinned {
                    "取消置顶"
                } else {
                    "置顶段落"
                },
                "",
                "\u{e718}",
                self.nonempty,
            ),
            (
                "reminder",
                if self.reminded {
                    "管理提醒…"
                } else {
                    "设置提醒…"
                },
                "",
                "\u{e823}",
                self.nonempty,
            ),
        ]
    }

    fn px(self, n: i32) -> i32 {
        (n * self.dpi + 48) / 96
    }

    fn color(self, light: u32, dark: u32) -> u32 {
        let rgb = if self.dark { dark } else { light };
        rgb.swap_bytes() >> 8
    }

    fn background(self) -> u32 {
        self.color(0xffffff, 0x242830)
    }

    // SAFETY: called only for synchronous WM_MEASUREITEM / WM_DRAWITEM
    // notifications from the editor while its own context menu is tracking.
    pub(super) unsafe fn paint_message(self, msg: u32, lp: isize) -> bool {
        if msg == WM_MEASUREITEM {
            let info = unsafe { &mut *(lp as *mut MEASUREITEMSTRUCT) };
            if info.CtlType != ODT_MENU || !(1..=6).contains(&info.itemID) {
                return false;
            }
            info.itemWidth = self.px(176) as u32;
            let extra = match info.itemID {
                1 | 6 => 4,
                5 => 9,
                _ => 0,
            };
            info.itemHeight = self.px(31 + extra) as u32;
        } else {
            let info = unsafe { &*(lp as *const DRAWITEMSTRUCT) };
            if info.CtlType != ODT_MENU || !(1..=6).contains(&info.itemID) {
                return false;
            }
            self.draw(info);
        }
        true
    }

    fn draw(self, info: &DRAWITEMSTRUCT) {
        use Gdi::*;
        let (op, label, keys, icon, enabled) = self.rows()[info.itemID as usize - 1];
        let dc = info.hDC;
        let mut row = info.rcItem;
        let px = |n| self.px(n);
        let hot = enabled && info.itemState & ODS_SELECTED != 0;
        let normal = self.color(0x263443, 0xe7eaf0);
        let muted = self.color(0x69798a, 0xadb8c6);
        let disabled = self.color(0xa6afba, 0x767f8c);
        let accent = self.color(0x1971c2, 0x74c0fc);
        let ink = if !enabled {
            disabled
        } else if hot {
            accent
        } else {
            normal
        };
        let icon_color = if !enabled || hot {
            ink
        } else if op == "pin" && self.pinned {
            self.color(0xe35158, 0xff737a)
        } else if op == "reminder" && self.reminded {
            accent
        } else {
            muted
        };
        // SAFETY: the menu supplies a borrowed DC. Restore its state and
        // release temporary fonts only after they have been deselected.
        unsafe {
            let saved = SaveDC(dc);
            if saved == 0 {
                return;
            }
            let brush = GetStockObject(DC_BRUSH);
            SetDCBrushColor(dc, self.background());
            FillRect(dc, &row, brush);
            match info.itemID {
                1 => row.top += px(4),
                5 => {
                    let y = row.top + px(4);
                    let line = RECT {
                        left: row.left + px(12),
                        right: row.right - px(12),
                        top: y,
                        bottom: y + 1,
                    };
                    SetDCBrushColor(dc, self.color(0xe6ebf0, 0x3b424c));
                    FillRect(dc, &line, brush);
                    row.top += px(9);
                }
                6 => row.bottom -= px(4),
                _ => (),
            }
            if hot {
                SelectObject(dc, brush);
                SelectObject(dc, GetStockObject(NULL_PEN));
                SetDCBrushColor(dc, self.color(0xeaf3fd, 0x303e50));
                RoundRect(
                    dc,
                    row.left + px(4),
                    row.top,
                    row.right - px(4),
                    row.bottom,
                    px(12),
                    px(12),
                );
            }
            SetBkMode(dc, TRANSPARENT as i32);
            let text = |value: &str, face, size, color, left, align| {
                let font = CreateFontW(
                    -px(size),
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
                    face,
                );
                if font.is_null() {
                    return;
                }
                let previous = SelectObject(dc, font);
                let mut bounds = RECT {
                    left: row.left + px(left),
                    right: row.right - px(15),
                    ..row
                };
                let units: Vec<_> = value.encode_utf16().collect();
                SetTextColor(dc, color);
                DrawTextW(
                    dc,
                    units.as_ptr(),
                    units.len() as i32,
                    &mut bounds,
                    DT_SINGLELINE | DT_NOPREFIX | DT_VCENTER | align,
                );
                SelectObject(dc, previous);
                DeleteObject(font);
            };
            text(
                icon,
                windows_sys::w!("Segoe MDL2 Assets"),
                14,
                icon_color,
                14,
                DT_LEFT,
            );
            text(
                label,
                windows_sys::w!("Microsoft YaHei UI"),
                13,
                ink,
                39,
                DT_LEFT,
            );
            if !keys.is_empty() {
                text(
                    keys,
                    windows_sys::w!("Segoe UI"),
                    12,
                    if enabled { muted } else { disabled },
                    76,
                    DT_RIGHT,
                );
            }
            RestoreDC(dc, saved);
        }
    }

    fn track(self, edit: Control, point: POINT) -> Option<&'static str> {
        // SAFETY: InsertMenuItemW copies each accessible string. Menu
        // measurement and painting are synchronous on the editor thread.
        unsafe {
            let popup = CreatePopupMenu();
            if popup.is_null() {
                return None;
            }
            let background = Gdi::CreateSolidBrush(self.background());
            let style = MENUINFO {
                cbSize: size_of::<MENUINFO>() as u32,
                fMask: MIM_BACKGROUND | MIM_STYLE,
                dwStyle: MNS_NOCHECK,
                hbrBack: background,
                ..Default::default()
            };
            SetMenuInfo(popup, &style);
            for (index, &(_, label, _, _, enabled)) in self.rows().iter().enumerate() {
                let mut name: Vec<_> = label.encode_utf16().chain([0]).collect();
                let item = MENUITEMINFOW {
                    cbSize: size_of::<MENUITEMINFOW>() as u32,
                    fMask: MIIM_FTYPE | MIIM_ID | MIIM_STRING | MIIM_STATE,
                    fType: MFT_OWNERDRAW,
                    fState: if enabled { MFS_ENABLED } else { MFS_DISABLED },
                    wID: index as u32 + 1,
                    dwTypeData: name.as_mut_ptr(),
                    ..Default::default()
                };
                InsertMenuItemW(popup, index as u32, 1, &item);
            }
            let id = TrackPopupMenu(
                popup,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                point.x,
                point.y,
                0,
                edit.0,
                null_mut(),
            );
            DestroyMenu(popup);
            Gdi::DeleteObject(background);
            self.rows()
                .get((id - 1) as usize)
                .filter(|row| row.4)
                .map(|row| row.0)
        }
    }
}

impl Hooks {
    pub(super) fn context_menu(&self, edit: Control, msg: u32, lp: isize) {
        if self.menu.get().is_some() {
            return;
        }
        unsafe {
            SetFocus(edit.0);
        }
        let point = menu_point(edit, msg, lp);
        let Some(ui) = self.ui.upgrade() else { return };
        ui.invoke_command("note-selection".into());
        const CF_UNICODETEXT: usize = 13;
        let menu = Menu {
            dpi: unsafe { GetDpiForWindow(edit.0) as i32 },
            dark: ui.global::<crate::Palette>().get_dark(),
            pinned: ui.get_note_pinned(),
            reminded: ui.get_note_reminded(),
            selected: !edit.selection().is_empty(),
            nonempty: unsafe { GetWindowTextLengthW(edit.0) } > 0,
            can_paste: edit.send(re::EM_CANPASTE, CF_UNICODETEXT, 0) != 0,
        };
        self.menu.set(Some(menu));
        let op = menu.track(edit, point);
        self.menu.set(None);
        if let Some(op) = op
            && self.child.get() == edit.0
            && !self.composing.get()
        {
            self.run_menu_item(edit, op);
        }
    }

    pub(super) fn run_menu_item(&self, edit: Control, op: &'static str) {
        match op {
            "pin" | "reminder" => {
                let paper = self.paper.get();
                let _ = self.ui.upgrade_in_event_loop(move |ui| {
                    if paper {
                        ui.invoke_command(format!("desk-format-{op}").into());
                    } else {
                        ui.invoke_action("format".into(), op.into());
                    }
                });
            }
            "all" => edit.select(0..edit.text().len()),
            "selection" => {
                edit.send(WM_COPY, 0, 0);
            }
            "paste" => self.paste(edit),
            "cut" => {
                edit.send(WM_CUT, 0, 0);
                self.refresh(true);
            }
            _ => match edit.command(op) {
                Ok(()) => self.refresh(true),
                Err(message) => self.error(message),
            },
        }
    }
}
