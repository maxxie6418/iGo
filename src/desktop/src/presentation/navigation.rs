//! Settings, the favorite picker and a brief dismissal share one return format.
use super::{Page, State};
use crate::App;
use slint::{ComponentHandle, Model, SharedString};

pub(super) struct ReturnTo {
    pub(super) page: Page,
    pub(super) height: f32,
    query: SharedString,
    anchor: i32,
    cursor: i32,
    target: Option<(SharedString, i32)>,
    lost: bool,
    scroll: f32,
    stride: f32,
    preview: bool,
    apps_only: bool,
    scope: igo_core::files::FileScope,
    files: bool,
    choosing: bool,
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
        if ui.get_file_mode()
            && target.is_none()
            && let Some((path, wanted)) = self.files.suspend_target(scroll)
        {
            target = Some((path, 0));
            scroll = wanted;
        }
        ReturnTo {
            page: self.page,
            height: ui.get_desired(),
            query: ui.get_query(),
            anchor: ui.get_anchor(),
            cursor: ui.get_cursor(),
            target,
            lost: self.lost_selection,
            scroll,
            stride: ui.get_result_stride(),
            preview: ui.global::<crate::Preview>().get_expanded() || self.files.preview_pending(),
            apps_only: self.intent.apps_only,
            scope: self.files.scope,
            files: ui.get_file_mode(),
            choosing: self.choosing_result,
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
        self.intent.apps_only = r.apps_only;
        self.choosing_result = r.choosing;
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
            Page::Files | Page::Home if r.files && self.enabled(Page::Files) => {
                self.files.scope = r.scope;
                self.files.resume_preview(r.preview);
                let row = r.scroll / r.stride.max(1.);
                let stride = ui.get_file_row_height();
                self.files
                    .restore(r.target.map(|(id, _)| id.to_string()), row * stride);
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

    pub(super) fn return_from_tool(&mut self, ui: &App) {
        if let Some(saved) = self.tool_origin.take()
            && self.enabled(saved.page)
        {
            if saved.query == ui.get_query() {
                self.leave_mode(ui);
                self.restore_page(ui, saved);
            } else {
                self.switch(ui, saved.page);
            }
            return;
        }
        self.switch(ui, self.first_page());
    }
}
