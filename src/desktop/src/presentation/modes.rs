use super::{Page, State};
use crate::{App, Translation};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel, platform::Key};

impl State {
    pub(super) fn enabled(&self, page: Page) -> bool {
        match page {
            Page::Files => self.panel.files && self.prefs.files.enabled,
            Page::Translation => self.panel.translation && self.prefs.tools.translate(),
            Page::Chat => self.chat_available && self.panel.chat && self.prefs.tools.chat,
            Page::Note => self.panel.note,
            Page::Settings => true,
            _ => self.panel.apps,
        }
    }
    pub(super) fn first_page(&self) -> Page {
        self.mode_pages().next().unwrap_or(Page::Home)
    }
    pub(super) fn mode_pages(&self) -> impl Iterator<Item = Page> + '_ {
        [
            Page::Home,
            Page::Files,
            Page::Translation,
            Page::Chat,
            Page::Note,
        ]
        .into_iter()
        .filter(|&p| self.enabled(p))
    }
    pub(super) fn render_modes(&mut self, ui: &App) {
        fn name(p: Page) -> &'static str {
            match p {
                Page::Files => "files",
                Page::Translation => "translation",
                Page::Chat => "chat",
                Page::Note => "note",
                _ => "apps",
            }
        }
        ui.set_has_apps(self.panel.apps);
        ui.set_noting(self.page == Page::Note);
        self.pin_display(ui);
        let pin = self.panel.note
            && self.page == Page::Home
            && ui
                .get_query()
                .trim_start()
                .chars()
                .next()
                .is_some_and(|ch| {
                    super::shortcuts::normalize(ch).to_string() == self.v2.prefixes[4]
                });
        ui.set_pin_writing(pin);
        // Keep the toolbar and row origin stable when a query changes category.
        ui.set_minimal(
            self.page == Page::Home
                && ((!self.browsing && ui.get_query().trim().is_empty()) || pin),
        );
        ui.set_translating(self.page == Page::Translation);
        ui.set_chatting(self.page == Page::Chat);
        ui.set_mode(name(self.page).into());
        // Replacing an unchanged model rebuilds every toolbar button on each edit.
        if !ui.get_modes().iter().eq(self.mode_pages().map(name)) {
            let modes = self
                .mode_pages()
                .map(|p| SharedString::from(name(p)))
                .collect::<Vec<_>>();
            ui.set_modes(ModelRc::new(VecModel::from(modes)));
        }
        self.media.sync(
            ui,
            self.prefs.tools.media && self.page != Page::Settings && ui.window().is_visible(),
        );
        self.input_state(ui);
    }
    pub(super) fn input_state(&self, ui: &App) {
        ui.set_note_pin_input(
            self.page == Page::Note
                && ui
                    .get_query()
                    .trim_start()
                    .chars()
                    .next()
                    .is_some_and(|ch| {
                        super::shortcuts::normalize(ch).to_string() == self.v2.prefixes[4]
                    }),
        );

        let q = ui.get_query();
        ui.set_has_lines(q.contains(['\r', '\n']));
        ui.set_blank(q.trim().is_empty());
    }
    pub(super) fn replace_input(&self, ui: &App, text: &str) {
        let end = text.len();
        ui.set_query(text.into());
        ui.invoke_select_text(end as i32, end as i32);
        self.input_state(ui);
    }
    pub(super) fn next_mode(&mut self, ui: &App) {
        // The collapsed search field precedes the first visible mode.
        if ui.get_home() && ui.get_collapsed() {
            self.browse(ui);
            return;
        }
        let pages = self.mode_pages().collect::<Vec<_>>();
        if pages.len() > 1 {
            // All apps and favorites share the first toolbar slot with Home.
            let current = pages.iter().position(|&p| p == self.page).unwrap_or(0);
            self.switch(ui, pages[(current + 1) % pages.len()]);
        }
    }
    pub(super) fn leave_mode(&mut self, ui: &App) {
        self.cancel_probe();
        if self.page == Page::Note {
            self.hide_note(ui);
        }
        if ui.get_file_mode() {
            self.close_preview(ui);
            self.files.suspend(
                (self.prefs.files.all_local
                    || self.prefs.files.auto_index
                    || self.workspace.active())
                    && self.prefs.files.enabled
                    && self.panel.files,
            );
        }
        if matches!(self.page, Page::Translation | Page::Chat) {
            self.language.leave(ui);
        }
    }
    pub(super) fn switch(&mut self, ui: &App, page: Page) {
        if ui.get_composing() || self.page == Page::Settings || !self.enabled(page) {
            return;
        }
        ui.set_tool_focus(-1);
        ui.set_inspection("".into());
        self.files.pending_slash = false;
        self.dismiss(ui);
        if page == Page::Files && self.page == page {
            ui.invoke_activate();
            return;
        }
        if self.page != page {
            self.tool_origin = (matches!(self.page, Page::Home | Page::Files)
                && matches!(page, Page::Note | Page::Translation)
                && !ui.get_query().is_empty())
            .then(|| self.reading_position(ui));
        }
        self.choosing_result = false;
        let (a, b) = (ui.get_anchor(), ui.get_cursor());
        let same = page == self.page;
        if !same {
            self.leave_mode(ui);
        }
        self.browsing = true;
        self.page = page;
        self.intent.apps_only = page == Page::Home && !ui.get_query().trim().is_empty();
        self.files.clear_scope();
        if !same && page == Page::Translation {
            self.language.provider = self.prefs.tools.initial().unwrap_or_default();
        }
        ui.set_notice("".into());
        ui.set_editing(false);
        if page == Page::Chat && ui.get_query().is_empty() {
            self.resume_draft(ui);
        } else {
            ui.invoke_select_text(a, b);
        }
        self.render(ui, same && !matches!(page, Page::Files | Page::Note));
        ui.invoke_activate();
    }
    pub(super) fn prefix(&mut self, ui: &App) {
        let consecutive = std::mem::take(&mut self.files.pending_slash);
        if matches!(self.page, Page::Chat | Page::Settings | Page::Note) {
            return;
        }
        let input = ui.get_query();
        let trimmed = input.trim_start();
        let Some(first) = trimmed.chars().next() else {
            return;
        };
        let prefixes = &self.v2.prefixes;
        // Pasted absolute macOS paths already contain their root separator.
        // A typed, standalone slash still enters the explicit file mode.
        if cfg!(target_os = "macos")
            && self.enabled(Page::Files)
            && matches!(
                trimmed
                    .strip_prefix('/')
                    .and_then(|path| path.split('/').next()),
                Some(
                    "Users"
                        | "Volumes"
                        | "Applications"
                        | "Library"
                        | "System"
                        | "private"
                        | "usr"
                        | "opt"
                        | "tmp"
                )
            )
        {
            if self.page != Page::Files {
                self.leave_mode(ui);
            }
            self.page = Page::Files;
            self.browsing = true;
            self.files.clear_scope();
            return;
        }
        let file = prefixes[0].clone();
        let repeated = prefixes[1] == file.repeat(2);
        let slash = |c: char| {
            let c = super::shortcuts::normalize(c);
            file == c.to_string() || (file == "/" && c == '\\')
        };
        let symbol = super::shortcuts::normalize(first).to_string();
        let folder = prefixes[1] == symbol;
        let page = if prefixes[2] == symbol {
            Page::Translation
        } else if self.note_prefix() == symbol {
            Page::Note
        } else if self.chat_available && prefixes[3] == symbol {
            Page::Chat
        } else if slash(first) || folder {
            Page::Files
        } else {
            return;
        };
        if !self.enabled(page) || (page == self.page && page != Page::Files) {
            return;
        }
        let mut rest = &trimmed[first.len_utf8()..];
        let (a, b) = (ui.get_anchor(), ui.get_cursor());
        if page != self.page {
            self.leave_mode(ui);
        }
        if page == Page::Files {
            let second = if repeated {
                rest.strip_prefix(slash)
            } else {
                None
            };
            let folders =
                folder || second.is_some() || (repeated && consecutive && input == trimmed);
            self.files.scope = folders.into();
            rest = second.unwrap_or(rest);
            self.files.pending_slash = !folders && rest.is_empty();
        }
        let removed = (input.len() - rest.len()) as i32;
        ui.set_query(rest.into());
        ui.invoke_select_text((a - removed).max(0), (b - removed).max(0));
        self.browsing = true;
        self.page = page;
        if page == Page::Translation {
            self.language.provider = self.prefs.tools.initial().unwrap_or_default();
        }
        if page == Page::Chat {
            self.resume_draft(ui);
        }
    }
    // Only an actual space key at the end confirms an instruction. Pasting
    // content, committing preedit text or replacing a selection never does.
    pub(super) fn suffix(&mut self, ui: &App) -> bool {
        let input = ui.get_query();
        if ui.get_anchor() != ui.get_cursor()
            || ui.get_cursor() != input.len() as i32
            || input.eq_ignore_ascii_case("c#")
        {
            return false;
        }
        let prefix = &self.v2.prefixes;
        let action = [
            (prefix[1].as_str(), Page::Files, true),
            (prefix[0].as_str(), Page::Files, false),
            (prefix[2].as_str(), Page::Translation, false),
            (self.note_prefix(), Page::Note, false),
            (prefix[3].as_str(), Page::Chat, false),
        ]
        .into_iter()
        .find_map(|(symbol, page, folders)| {
            if symbol.is_empty() {
                return None;
            }
            let mut text = input.as_str();
            if !symbol.chars().rev().all(|expected| {
                let Some((pos, ch)) = text.char_indices().next_back() else {
                    return false;
                };
                text = &text[..pos];
                super::shortcuts::normalize(ch) == expected
            }) {
                return None;
            }
            Some((text, page, folders))
        });
        if let Some((text, page, folders)) = action {
            let text = text.strip_suffix(' ').unwrap_or(text);
            if !self.enabled(page) || text.trim().is_empty() {
                return false;
            }
            self.replace_input(ui, text);
            if page == Page::Files {
                if self.page != page {
                    self.leave_mode(ui);
                }
                self.change_file_scope(ui, if folders { "folders" } else { "mixed" });
            } else if page == self.page {
                self.render(ui, false);
            } else {
                self.switch(ui, page);
            }
            return true;
        }
        false
    }
    pub(super) fn language_key(
        &mut self,
        ui: &App,
        ch: char,
        ctrl: bool,
        shift: bool,
        repeat: bool,
    ) -> bool {
        let is = |key: Key| ch == char::from(key);
        if self.page == Page::Chat {
            if ctrl && ch.eq_ignore_ascii_case(&'n') {
                if !repeat {
                    self.chat_action(ui, "new");
                }
                return true;
            }
            if is(Key::Return) && !shift && (self.prefs.tools.enter_send || ctrl) {
                if !repeat {
                    self.chat_action(ui, "send");
                }
                return true;
            }
            return false;
        }
        let t = ui.global::<Translation>();
        if ctrl && is(Key::UpArrow) {
            if self.language.provider == crate::storage::Provider::Detail {
                self.prepare_translation(ui, false);
            }
            return true;
        }
        if ctrl && is(Key::DownArrow) {
            if ui.get_query().trim().is_empty() {
                return true;
            }
            if !repeat
                && self.language.provider == crate::storage::Provider::Local
                && self.prefs.tools.detail
            {
                let index = self.prefs.tools.providers().len() - 1;
                self.choose_provider(ui, index as i32);
            }
            if !repeat && self.language.provider != crate::storage::Provider::Local {
                self.translation_action(ui, "run", "");
            }
            return true;
        }
        if (is(Key::DownArrow) || is(Key::UpArrow)) && !ctrl && !shift {
            if !repeat {
                self.choose_provider(
                    ui,
                    t.get_provider() + if is(Key::DownArrow) { 1 } else { -1 },
                );
            }
            return true;
        }
        if is(Key::Return) && !shift {
            if !repeat {
                self.translation_action(ui, "primary", "");
            }
            return true;
        }
        false
    }
}
