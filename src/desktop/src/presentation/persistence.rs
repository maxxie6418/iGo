//! Keep acknowledgement and retry tied to the latest write for each document.
use super::{
    Page, State,
    jobs::{Change, Document},
};
use crate::{App, Preview};
use slint::ComponentHandle;

#[derive(Default)]
pub(super) struct Writes {
    next: u64,
    latest: [u64; Document::COUNT],
    failed: [bool; Document::COUNT],
    service: bool,
}
impl Writes {
    pub fn pending_retry(&self) -> bool {
        self.failed.contains(&true)
    }
    pub fn settled(&self) -> bool {
        self.latest == [0; Document::COUNT] && !self.pending_retry()
    }
    fn begin(&mut self, document: Document) -> u64 {
        self.next = self.next.wrapping_add(1).max(1);
        self.latest[document as usize] = self.next;
        self.next
    }
    fn accept(&mut self, revision: u64, success: bool, document: Document) -> bool {
        let i = document as usize;
        if revision == 0 || self.latest[i] != revision {
            return false;
        }
        self.latest[i] = 0;
        self.failed[i] = !success;
        true
    }
}
impl State {
    fn queue_write(&mut self, change: Change) {
        self.jobs.save(self.writes.begin(change.document()), change);
    }
    pub(super) fn persist(&mut self) {
        self.queue_write(Change::Settings(Box::new(self.prefs.clone())));
    }
    pub(super) fn persist_quick_restore(&mut self) {
        self.queue_write(Change::QuickRestore(self.quick_restore));
    }
    pub(super) fn persist_reminders(&mut self) {
        self.queue_write(Change::Reminders(self.reminders.items.clone()));
    }
    pub(super) fn persist_folders(&mut self) {
        self.queue_write(Change::Folders(Box::new(self.folders.clone())));
    }
    pub(super) fn persist_interaction(&mut self) {
        self.queue_write(Change::Interaction(Box::new(self.v2.clone())));
    }
    pub(super) fn persist_marks(&mut self) {
        self.queue_write(Change::Marks(Box::new(self.marks.data.clone())));
    }
    pub(super) fn persist_panel(&mut self) {
        // Changing a layout or search engine must not persist the startup fallback.
        let mut panel = self.panel.clone();
        if self.temporary_apps {
            panel.apps = false;
        }
        self.queue_write(Change::Panel(panel));
    }
    pub(super) fn persist_note(&mut self, bytes: Vec<u8>) {
        self.queue_write(Change::Note(bytes));
    }
    pub(super) fn persist_service(&mut self) {
        self.writes.service = true;
        self.persist();
    }
    pub(super) fn persist_preview(&mut self, ui: &App) {
        self.queue_write(Change::Preview(ui.global::<Preview>().get_enabled()));
    }
    pub(super) fn retry_save(&mut self, ui: &App) {
        if self.writes.failed[Document::Settings as usize] {
            self.persist();
        }
        if self.writes.failed[Document::Preview as usize] {
            self.persist_preview(ui);
        }
        if self.writes.failed[Document::QuickRestore as usize] {
            self.persist_quick_restore();
        }
        if self.writes.failed[Document::Reminders as usize] {
            self.persist_reminders();
        }
        if self.writes.failed[Document::Folders as usize] {
            self.persist_folders();
        }
        if self.writes.failed[Document::Interaction as usize] {
            self.persist_interaction();
        }
        if self.writes.failed[Document::Marks as usize] {
            self.persist_marks();
        }
        if self.writes.failed[Document::Panel as usize] {
            self.persist_panel();
        }
        if self.writes.failed[Document::Note as usize] {
            self.save_note(ui);
        }
    }
    pub(super) fn saved(&mut self, ui: &App, revision: u64, success: bool, document: Document) {
        let retry = self.writes.pending_retry();
        if !self.writes.accept(revision, success, document) {
            return;
        }
        if document == Document::Note {
            self.note_saved(ui, success);
        }
        if self.page == Page::Settings && retry != self.writes.pending_retry() {
            self.settings_rows(ui);
        }
        if !success {
            self.toast(
                ui,
                match document {
                    Document::Settings => "本次更改未保存，请在设置中重试",
                    Document::Preview => "预览偏好未保存，请在设置中重试",
                    Document::QuickRestore => "快速恢复偏好未保存，请在设置中重试",
                    Document::Reminders => "提醒未保存，请在设置中重试",
                    Document::Folders => "文件夹收藏未保存，请在设置中重试",
                    Document::Interaction => "交互偏好未保存，请在设置中重试",
                    Document::Marks => "便签标记未保存，请在设置中重试",
                    Document::Panel => "功能设置未保存，请在设置中重试",
                    Document::Note => "便签未保存，请在设置中重试",
                },
            );
        } else if document == Document::Settings && std::mem::take(&mut self.writes.service) {
            self.toast(ui, "配置已保存");
        } else if retry && !self.writes.pending_retry() {
            self.toast(ui, "更改已保存");
        }
    }
    pub(super) fn drain_write(&mut self, event: super::Event) {
        match event {
            super::Event::Saved {
                revision,
                success,
                document,
            } => {
                self.writes.accept(revision, success, document);
            }
            super::Event::Warning(message) => crate::platform::error(&message),
            _ => {}
        }
    }
}
#[cfg(test)]
mod tests {
    use super::Document;
    #[test]
    fn stale_note_acknowledgements_and_panel_retries_are_independent() {
        let mut writes = super::Writes::default();
        assert!(writes.settled());
        let first = writes.begin(Document::Note);
        assert!(!writes.settled());
        let panel = writes.begin(Document::Panel);
        let second = writes.begin(Document::Note);
        assert!(!writes.accept(first, true, Document::Note));
        assert!(writes.accept(panel, false, Document::Panel));
        assert!(writes.accept(second, false, Document::Note));
        let retry_panel = writes.begin(Document::Panel);
        assert!(writes.accept(retry_panel, true, Document::Panel));
        assert!(writes.pending_retry());
        assert!(!writes.settled());
        let retry_note = writes.begin(Document::Note);
        assert!(writes.accept(retry_note, true, Document::Note));
        assert!(!writes.accept(second, false, Document::Note));
        assert!(!writes.pending_retry());
        assert!(writes.settled());
    }
    #[test]
    fn stale_success_does_not_clear_a_later_failure() {
        let mut writes = super::Writes::default();
        let first = writes.begin(Document::Settings);
        let second = writes.begin(Document::Settings);
        let preview = writes.begin(Document::Preview);
        assert!(writes.accept(second, false, Document::Settings));
        assert!(!writes.accept(first, true, Document::Settings));
        assert!(writes.accept(preview, true, Document::Preview));
        assert!(writes.pending_retry());
        let retry = writes.begin(Document::Settings);
        assert!(writes.accept(retry, true, Document::Settings));
        let quick = writes.begin(Document::QuickRestore);
        assert!(writes.accept(quick, false, Document::QuickRestore));
        assert!(writes.pending_retry());
        let retry = writes.begin(Document::QuickRestore);
        assert!(writes.accept(retry, true, Document::QuickRestore));
        assert!(!writes.pending_retry());
    }
}
