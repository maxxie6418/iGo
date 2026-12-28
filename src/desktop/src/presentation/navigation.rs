//! Settings, the favorite picker and a brief dismissal share one return format.
use super::{Page, State};
use crate::App;
use slint::{Model, SharedString};

pub(super) struct ReturnTo {
    pub(super) page: Page,
    query: SharedString,
    anchor: i32,
    cursor: i32,
    target: Option<(SharedString, i32)>,
    lost: bool,
    scroll: f32,
    editing: bool,
}
impl State {
    pub(super) fn reading_position(&self, ui: &App) -> ReturnTo {
        let mut target = ui
            .get_rows()
            .row_data(ui.get_selected() as usize)
            .map(|r| (r.id, r.slot));
        let mut scroll = ui.get_scroll();
        // A second dismissal can precede the first verified file batch.
        if self.page == Page::Files
            && target.is_none()
            && let Some((path, wanted)) = self.files.suspend_target(scroll)
        {
            target = Some((path, 0));
            scroll = wanted;
        }
        ReturnTo {
            page: self.page,
            query: ui.get_query(),
            anchor: ui.get_anchor(),
            cursor: ui.get_cursor(),
            target,
            lost: self.lost_selection,
            scroll,
            editing: ui.get_editing(),
        }
    }
    pub(super) fn finish_adding(&mut self, ui: &App) {
        if let Some(origin) = self.add_origin.take() {
            self.restore_page(ui, origin);
        } else {
            self.return_to_apps(ui);
        }
    }
    pub(super) fn suspend_page(&mut self, ui: &App) {
        self.previous = Some(self.reading_position(ui));
        if matches!(self.page, Page::Translation | Page::Chat) {
            self.stash_draft(ui);
            self.suspend_language(ui);
        } else {
            self.leave_mode(ui);
        }
    }
    pub(super) fn restore_page(&mut self, ui: &App, r: ReturnTo) {
        if !self.enabled(r.page) {
            self.language.leave(ui);
            self.change(ui, Page::Home);
            return;
        }
        self.page = r.page;
        ui.set_query(r.query);
        ui.invoke_select_text(r.anchor, r.cursor);
        ui.set_editing(r.editing);
        match self.page {
            Page::Translation | Page::Chat => {
                if self.page == Page::Chat {
                    self.language.discard_draft();
                }
                self.resume_language(ui);
                self.render(ui, true);
            }
            Page::Note => {
                self.render(ui, false);
            }
            Page::Files => {
                self.files
                    .restore(r.target.map(|(id, _)| id.to_string()), r.scroll);
                self.render(ui, false);
            }
            _ => {
                self.render(ui, false);
                if r.lost || r.target.is_some() {
                    let rows = ui.get_rows();
                    let selected = r.target.and_then(|(id, slot)| {
                        rows.iter()
                            .position(|e| e.id == id && e.slot == slot)
                            .or_else(|| rows.iter().position(|e| e.id == id))
                    });
                    self.lost_selection = selected.is_none();
                    ui.set_selected(selected.map_or(-1, |i| i as i32));
                }
                self.restore_scroll(ui, r.scroll);
                self.update_icons(ui);
            }
        }
        ui.invoke_activate();
    }
}
