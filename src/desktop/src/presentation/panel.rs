//! Window presentation preferences are independent of service configuration.
use super::{Page, State};
use crate::App;

impl State {
    pub(super) fn bind_layout(&self, ui: &App) {
        ui.set_auto_index(self.prefs.files.auto_index);
        ui.set_notes_enabled(self.panel.note);
        ui.set_bottom(self.panel.bottom);
        ui.set_split(self.panel.status);
        ui.set_search_hints(self.v2.search_hints);
        ui.set_compact_files(self.v2.compact_files);
        ui.set_show_paths(self.v2.show_paths);
        crate::platform::window::apply_frost(ui, self.v2.frost);
        self.reminders.material(ui, self.v2.frost);
        ui.set_engine(self.panel.engine.label().into());
        let web = &self.v2.keys[5];
        let hint = if cfg!(target_os = "macos") {
            web.replace("Alt+", "⌥ ").replace("Ctrl+", "⌘ ")
        } else {
            web.clone()
        };
        let pretty = |key: &str| {
            if cfg!(target_os = "macos") {
                key.replace("Alt+", "⌥ ")
                    .replace("Ctrl+", "⌘ ")
                    .replace("Shift+", "⇧ ")
            } else {
                key.replace('+', " + ")
            }
        };
        ui.set_cycle_shortcut(pretty(&self.v2.keys[2]).into());
        ui.set_web_key(pretty(web).into());
        ui.set_web_shortcut(hint.into());
    }
    pub(super) fn browse(&mut self, ui: &App) {
        if !self.panel.apps {
            self.hide(ui);
        } else if self.page == Page::Home {
            self.browsing = !self.browsing;
            self.dismiss(ui);
            ui.set_tool_focus(-1);
            self.render(ui, true);
            if ui.get_selected() >= 0 {
                self.reveal_selection(ui, ui.get_selected());
            }
            ui.invoke_activate();
        } else if matches!(self.page, Page::Files | Page::Translation | Page::Note)
            && !ui.get_query().is_empty()
        {
            self.switch(ui, Page::Home);
        } else {
            if self.page == Page::Chat {
                self.stash_draft(ui);
            }
            self.previous = None;
            self.change(ui, Page::Home);
        }
    }

    pub(super) fn web(&mut self, ui: &App) {
        if !ui.get_web_visible()
            || ui.get_tool_focus() >= 0
            || !ui.get_menu().is_empty()
            || !ui.get_inspection().is_empty()
            || !ui.get_connection().is_empty()
            || matches!(self.page, Page::Note | Page::Settings)
        {
            return;
        }
        if let Err(e) = crate::platform::web::search(self.panel.engine, ui.get_query().trim()) {
            self.toast(ui, &e);
        }
    }
    pub(super) fn panel_option(&mut self, ui: &App, key: &str) -> bool {
        if matches!(key, "search-hints" | "frost") {
            if key == "frost" {
                self.v2.frost = !self.v2.frost;
            } else {
                self.v2.search_hints = !self.v2.search_hints;
            }
            self.bind_layout(ui);
            if key == "frost" && ui.get_detached() {
                self.show_note(ui, false);
            }
            let reason = crate::platform::window::frost_unavailable_reason();
            if key == "frost" && self.v2.frost && !reason.is_empty() {
                self.toast(ui, reason);
            }
            self.persist_interaction();
            self.settings_rows(ui);
            return true;
        }
        let prior = self.panel.clone();
        let p = &mut self.panel;
        match key {
            "page-apps" => p.apps = !p.apps,
            "page-files" => p.files = !p.files,
            "page-translation" => p.translation = !p.translation,
            "page-chat" if self.chat_available => p.chat = !p.chat,
            "page-note" => p.note = !p.note,
            _ => return false,
        }
        if self.mode_pages().next().is_none() {
            self.panel = prior;
            self.toast(ui, "请至少保留一个可用功能");
            return true;
        }
        if !self.panel.note && ui.get_detached() {
            self.desk_command(ui, "desk-close");
            if ui.get_detached() {
                self.panel = prior;
                return true;
            }
        }
        if !prior.apps && self.panel.apps {
            self.refresh(false);
        }
        if !self.panel.files {
            self.files.stop();
        }
        // This is an explicit edit to the set of modes shown in settings.
        self.temporary_apps = false;
        self.bind_layout(ui);
        self.persist_panel();
        self.reconcile_enabled(ui);
        self.settings_rows(ui);
        ui.invoke_activate();
        true
    }
}
