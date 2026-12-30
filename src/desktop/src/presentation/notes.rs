//! The document lives independently of search queries, quick return and chat.
use super::{Page, State};
use crate::{App, Palette, platform::note::Editor};
use slint::{ComponentHandle, Timer, TimerMode};
use std::time::Duration;

#[path = "desk.rs"]
mod desk;

#[derive(Default)]
pub(super) struct Note {
    desk: Option<crate::DeskWindow>,
    pub(super) editor: Editor,
    pub(super) ready: bool,
    shown: bool,
    dirty: bool,
    pending: Timer,
    // Remember the last enqueued version so leaving the page never replaces
    // the previous good backup with an identical copy.
    latest: Vec<u8>,
}

impl State {
    // The toolbar follows the caret. The document decoration follows the
    // persisted paragraph, including when another paragraph is selected.
    pub(super) fn show_note_pin(&self, ui: &App, pin: Option<usize>, selected: usize) {
        let active = pin == Some(selected);
        ui.set_note_pinned(active);
        ui.set_pinned_line(pin.map_or(-1, |i| i as i32));
        self.note.editor.set_pin(pin);
        if let Some(desk) = &self.note.desk {
            desk.set_pinned(active);
        }
    }

    pub(super) fn desk_window(&self) -> Option<&slint::Window> {
        self.note.desk.as_ref().map(|desk| desk.window())
    }
    pub(super) fn show_note(&mut self, ui: &App, focus: bool) {
        if !ui.get_detached() && (self.page != Page::Note || !ui.window().is_visible()) {
            return;
        }
        let y = ui.get_body_top();
        let height =
            (super::window::target_height(ui) - ui.get_reserved()).min(ui.get_body_height());
        #[cfg(target_os = "macos")]
        let bounds = [10., y + 8., 620., (height - 16.).max(1.)];
        #[cfg(not(any(windows, target_os = "macos")))]
        let bounds = [
            1.,
            y,
            638.,
            (height
                - if self.panel.bottom || self.panel.status {
                    1.
                } else {
                    9.
                })
            .max(1.),
        ];
        #[cfg(windows)]
        let bounds = [15., y + 13., 610., (height - 26.).max(1.)];
        #[cfg(windows)]
        let launcher = self.page == Page::Note && ui.window().is_visible();
        let desktop = self.note.desk.as_ref().map(ComponentHandle::clone_strong);
        let (host, target, activate) = if let Some(desk) = &desktop {
            desk.global::<Palette>()
                .set_dark(ui.global::<Palette>().get_dark());
            #[cfg(target_os = "macos")]
            let frost = crate::platform::window::set_material(
                desk.window(),
                ui.get_frost_active() && !desk.get_folded(),
            );
            #[cfg(not(target_os = "macos"))]
            let frost = ui.get_frost_active();
            desk.global::<Palette>().set_frost(frost);
            if desk.get_folded() || desk.get_peek() {
                #[cfg(windows)]
                if launcher && let Err(e) = self.note.editor.show_launcher(ui, bounds, focus) {
                    ui.set_note_error(e.into());
                }
                return;
            }
            let window = desk.window();
            let size = window.size().to_logical(window.scale_factor());
            let top = desk.get_editor_top();
            (
                window,
                [
                    0.,
                    top,
                    size.width,
                    (size.height - top - desk.get_editor_bottom()).max(1.),
                ],
                false,
            )
        } else {
            (ui.window(), bounds, focus)
        };
        let initial = if self.note.ready {
            None
        } else {
            match self.store.load_note() {
                Ok((data, warning)) => {
                    if !warning.is_empty() {
                        self.toast(ui, &warning);
                    }
                    Some(data)
                }
                Err(e) => {
                    ui.set_note_error(e.into());
                    return;
                }
            }
        };
        let note = &mut self.note;
        let dark = ui.global::<Palette>().get_dark();
        match note
            .editor
            .show(ui, host, target, dark, initial.as_deref(), activate)
        {
            Ok(()) => {
                ui.set_note_error("".into());
                if !note.ready {
                    note.ready = true;
                    // An editor may normalize document attributes when loading.
                    note.latest = note.editor.snapshot().unwrap_or_default();
                }
                note.shown = true;
                #[cfg(windows)]
                if launcher
                    && desktop.is_some()
                    && let Err(e) = note.editor.show_launcher(ui, bounds, focus)
                {
                    ui.set_note_error(e.into());
                }
                self.note_selection(ui);
            }
            Err(e) => ui.set_note_error(e.into()),
        }
    }

    pub(super) fn note_selection(&mut self, ui: &App) {
        if self.note.shown && !self.note.editor.is_composing() {
            self.sync_marks(ui);
            ui.set_note_active(self.note.editor.active());
            if let Some(desk) = &self.note.desk {
                desk.set_reminded(ui.get_note_reminded());
                #[cfg(not(windows))]
                if self.page == Page::Note && ui.window().is_visible() {
                    let preview = self
                        .marks
                        .rows
                        .iter()
                        .take(15)
                        .map(|r| r.1.as_str())
                        .collect::<Vec<_>>()
                        .join("\n");
                    let preview = preview.chars().take(1400).collect::<String>();
                    let lines = preview
                        .split('\n')
                        .map(slint::SharedString::from)
                        .collect::<Vec<_>>();
                    ui.set_desk_preview(slint::ModelRc::new(slint::VecModel::from(lines)));
                }
            }
            ui.set_note_count(self.note.editor.length().min(i32::MAX as usize) as i32);
        }
    }

    pub(super) fn note_changed(&mut self, ui: &App) {
        if !self.note.shown {
            return;
        }
        self.note.dirty = true;
        self.schedule_note_save(ui);
        // A queued change for the previous word may arrive after the next
        // composition has started. Leave both native views untouched.
        if self.note.editor.is_composing() {
            return;
        }
        #[cfg(windows)]
        if let Err(e) = self.note.editor.sync_views() {
            ui.set_note_error(e.into());
        }
        self.note_selection(ui);
    }

    fn schedule_note_save(&self, ui: &App) {
        let app = ui.as_weak();
        self.note.pending.start(
            TimerMode::SingleShot,
            Duration::from_millis(400),
            move || {
                if let Some(ui) = app.upgrade() {
                    ui.invoke_command("note-save".into());
                }
            },
        );
    }

    pub(super) fn autosave_note(&mut self, ui: &App) {
        if !self.note.shown || !self.note.dirty {
            return;
        }
        // Preedit is not a save failure. A commit restarts the timer. Retry
        // here too, since cancelling a candidate need not change the text.
        if self.note.editor.is_composing() {
            self.schedule_note_save(ui);
            return;
        }
        self.save_note(ui);
    }

    pub(super) fn note_format(&mut self, ui: &App, op: &str) {
        if self.special_format(ui, op) {
            if let Some(desk) = &self.note.desk {
                desk.set_reminded(ui.get_note_reminded());
            }
            return;
        }
        if !self.note.shown || (!ui.get_detached() && self.page != Page::Note) {
            return;
        }
        if let Err(e) = self.note.editor.command(ui, op) {
            self.toast(ui, &e);
        } else if op == "copy" {
            self.toast(ui, "已复制");
        } else {
            self.note_changed(ui);
        }
    }

    pub(super) fn hide_note(&mut self, ui: &App) {
        if ui.get_detached() {
            #[cfg(windows)]
            if let Err(e) = self.note.editor.close_launcher() {
                ui.set_note_error(e.into());
            }
            return;
        }
        if self.note.shown {
            self.note.pending.stop();
            #[cfg(windows)]
            self.note.editor.finish_input();
            self.save_note(ui);
            self.note.editor.hide(ui);
            self.note.shown = false;
        }
    }
    fn enqueue_note(&mut self) -> Result<(), String> {
        if !self.note.ready {
            return Ok(());
        }
        let data = self.note.editor.snapshot()?;
        if data.is_empty() || data.len() > 16 * 1024 * 1024 {
            return Err("便签过大或导出失败，请复制内容后再退出".into());
        }
        if data != self.note.latest || self.note.dirty && self.writes.pending_retry() {
            self.note.latest = data.clone();
            self.persist_note(data);
            self.update_anchors();
        }
        self.note.dirty = false;
        Ok(())
    }
    pub(super) fn snapshot_for_exit(&mut self) -> Result<(), String> {
        if self.note.shown || self.note.dirty {
            self.enqueue_note()?;
        }
        Ok(())
    }
    pub(super) fn flush_note_on_exit(&mut self) {
        self.note.pending.stop();
        #[cfg(windows)]
        self.note.editor.finish_input();
        if let Err(e) = self.snapshot_for_exit() {
            crate::platform::error(&e);
        }
    }
    pub(super) fn save_note(&mut self, ui: &App) {
        if let Err(e) = self.enqueue_note() {
            self.note.dirty = true;
            self.toast(ui, &e);
            ui.set_note_status("未保存".into());
            if let Some(desk) = &self.note.desk {
                desk.set_status(ui.get_note_status());
            }
        }
    }
    pub(super) fn note_saved(&mut self, ui: &App, success: bool) {
        if !success {
            self.note.dirty = true;
        }
        ui.set_note_status(
            if success {
                ""
            } else {
                "未保存，可在设置中重试"
            }
            .into(),
        );
        if let Some(desk) = &self.note.desk {
            desk.set_status(ui.get_note_status());
        }
    }
}

#[cfg(test)]
impl super::Controller {
    #[allow(dead_code)]
    pub fn note_lines(&self) -> Vec<String> {
        self.0.borrow().note.editor.paragraphs().unwrap().0
    }
}

#[cfg(all(test, target_os = "macos"))]
#[allow(dead_code)] // Exercised by the separate desktop test executable.
impl super::Controller {
    pub fn discard_editor(&self) {
        let mut state = self.0.borrow_mut();
        assert!(!state.note.shown && !state.note.dirty);
        state.note = Note::default();
    }
    pub fn insert_note(&self, ui: &App, text: &str) {
        let mut state = self.0.borrow_mut();
        assert!(state.note.shown, "{}", ui.get_note_error());
        state.note.editor.test_insert(text);
        if !ui.get_detached() {
            state.note.editor.test_capture(false);
        }
        state.note_changed(ui);
    }
}
