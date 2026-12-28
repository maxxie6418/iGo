//! File mode owns no scanner outside the currently visible search session.
mod hints;

use super::{Page, State, preview::Session};
use crate::{
    App, Entry, Preview,
    files::{Update, Verified, Worker},
    platform::{files, window},
};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::path::{Path, PathBuf};

pub(super) fn badge(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    match ext.to_ascii_lowercase().as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" => "image",
        "pdf" => "PDF",
        "doc" | "docx" => "W",
        "xls" | "xlsx" => "X",
        "ppt" | "pptx" => "P",
        "csv" => "CSV",
        "tsv" => "TSV",
        "txt" => "TXT",
        "md" => "MD",
        "log" => "LOG",
        _ => "",
    }
}

#[derive(Default)]
enum Selection {
    #[default]
    Initial,
    Active(Verified),
    Missing,
}

impl Selection {
    fn index(&mut self, hits: &[Verified], busy: bool) -> i32 {
        match self {
            Self::Initial => {
                if hits.is_empty() {
                    -1
                } else {
                    0
                }
            }
            Self::Missing => -1,
            Self::Active(item) => {
                if let Some(i) = hits.iter().position(|h| item == h) {
                    return i as i32;
                }
                // A cached or first partial update can omit a later root.
                // Never replace a missing choice with another top result.
                if !busy {
                    *self = Self::Missing;
                }
                -1
            }
        }
    }
}

struct ReadingPosition {
    wanted: f32,
    applied: f32,
}

impl ReadingPosition {
    fn offset(&self, current: f32) -> f32 {
        if (current - self.applied).abs() > 0.5 {
            // The reader scrolled while another directory was still loading.
            current
        } else {
            self.wanted
        }
    }
}

#[derive(Default)]
pub(super) struct Search {
    pub folders: bool,
    pub pending_slash: bool,
    pub roots: Vec<PathBuf>,
    worker: Option<Worker>,
    serial: u64,
    hits: Vec<Verified>,
    selection: Selection,
    restoring: Option<ReadingPosition>,
    pending_preview: bool,
    pub(super) preview: Option<Session>,
    last: Option<(slint::SharedString, bool)>,
}
impl Search {
    pub fn stop(&mut self) {
        self.serial = self.serial.wrapping_add(1);
        self.worker = None;
        self.preview = None;
        self.restoring = None;
        self.pending_preview = false;
        self.hits.clear();
        self.roots.clear();
        self.last = None;
    }
    pub(super) fn forget_selection(&mut self) {
        self.selection = Selection::Initial;
        self.folders = false;
        self.pending_slash = false;
    }
    pub(super) fn restore(&mut self, path: Option<String>, scroll: f32) {
        match (&self.selection, path.as_deref()) {
            (Selection::Initial, None) => (),
            (Selection::Active(item), Some(id)) if item.hit.path.to_str() == Some(id) => (),
            _ => self.selection = Selection::Missing,
        }
        self.restoring = Some(ReadingPosition {
            wanted: scroll,
            applied: 0.,
        });
    }
    pub(super) fn resume_preview(&mut self, expanded: bool) {
        // Only a brief hide can request this. Settings never opt back in.
        self.pending_preview = expanded && matches!(self.selection, Selection::Active(_));
    }
    // A second hide can arrive before the first restore has a row to show.
    // Never borrow the old target after a fresh query or a failed identity check.
    fn waiting_for_target(&self) -> Option<(&Verified, &ReadingPosition)> {
        let position = self.restoring.as_ref()?;
        let Selection::Active(item) = &self.selection else {
            return None;
        };
        (!self.hits.contains(item)).then_some((item, position))
    }
    pub(super) fn suspend_target(&self, active_scroll: f32) -> Option<(slint::SharedString, f32)> {
        let (item, position) = self.waiting_for_target()?;
        Some((
            item.hit.path.to_str()?.into(),
            position.offset(active_scroll),
        ))
    }
    pub(super) fn preview_pending(&self) -> bool {
        self.pending_preview && self.waiting_for_target().is_some()
    }
    fn begin_query(&mut self, query: slint::SharedString) {
        if self.restoring.is_none() || self.last.is_some() {
            self.selection = Selection::Initial;
            self.restoring = None;
            self.pending_preview = false;
        }
        self.last = Some((query, self.folders));
        self.serial = self.serial.wrapping_add(1);
        self.hits.clear();
    }
    fn resolve_selection(&mut self, busy: bool) -> (i32, bool) {
        let index = self.selection.index(&self.hits, busy);
        // Selection::index compares both the path and its verified identity.
        // A partial update can legitimately omit the selected directory.
        let reopen = self.pending_preview && index >= 0;
        if !busy || index >= 0 {
            self.pending_preview = false;
        }
        (index, reopen)
    }
    pub(super) fn select(&mut self, i: i32) -> Option<Verified> {
        let choice = self.hits.get(i as usize)?;
        self.restoring = None;
        self.pending_preview = false;
        self.selection = Selection::Active(choice.clone());
        Some(choice.clone())
    }
    pub fn refresh(&self) {
        if let Some(worker) = &self.worker {
            worker.refresh()
        }
    }
}

impl State {
    pub fn request_files(&mut self, ui: &App) {
        if !ui.window().is_visible() {
            return;
        }
        let query = ui.get_query();
        ui.set_folders(self.files.folders);
        if self.files.last.as_ref() == Some(&(query.clone(), self.files.folders)) {
            return;
        }
        self.dismiss(ui);
        self.close_preview(ui);
        let state = &mut self.files;
        state.begin_query(query.clone());
        ui.set_rows(ModelRc::default());
        ui.set_selected(-1);
        ui.set_scroll(0.);
        ui.set_alternatives(0);
        ui.set_heading(
            if state.folders {
                "仅文件夹 ×"
            } else {
                "文件与文件夹"
            }
            .into(),
        );
        ui.set_empty("正在搜索…".into());
        ui.set_busy(true);
        ui.set_status("".into());
        if query.trim().is_empty() {
            // Do not let the previous query repopulate the prompt after clearing.
            // No empty search is dispatched, including after a settings change.
            state.worker = None;
            state.restoring = None;
            state.pending_preview = false;
            state.roots.clear();
            self.icons.clear();
            ui.set_busy(false);
            ui.set_empty("".into());
            return;
        }
        if state.worker.is_none() {
            self.icons.clear();
            let config = &self.prefs.files;
            if !config.standard.contains(&true) && config.extra.is_empty() {
                state.restoring = None;
                state.pending_preview = false;
                ui.set_empty("请在设置中选择搜索目录".into());
                ui.set_busy(false);
                return;
            }
            state.worker = Some(self.jobs.file_worker(config.clone()));
        }
        if let Some(worker) = &state.worker {
            worker.query(state.serial, query.trim().to_owned(), state.folders);
        }
    }
    pub fn show_files(&mut self, ui: &App, update: Update) {
        if self.page != Page::Files
            || !ui.window().is_visible()
            || self.files.worker.is_none()
            || update.serial != self.files.serial
        {
            return;
        }
        if self.files.roots != update.roots {
            // A remapped known folder invalidates the preview worker's scope.
            self.close_preview(ui);
        }
        self.files.roots = update.roots;
        self.files.hits = update.hits;
        let mut rows: Vec<_> = self
            .files
            .hits
            .iter()
            .map(|item| {
                let hit = &item.hit;
                let path = &hit.path;
                let parent = path.parent().and_then(Path::to_str).unwrap_or_default();
                Entry {
                    id: path.to_string_lossy().as_ref().into(),
                    label: path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .as_ref()
                        .into(),
                    hint: hints::parent_hint(parent, hints::WIDE),
                    compact_hint: hints::parent_hint(parent, hints::NARROW),
                    file_date: item.modified.as_str().into(),
                    file: true,
                    file_stamp: item.identity.stamp().into(),
                    file_badge: badge(path).into(),
                    folder: hit.is_dir,
                    ..Default::default()
                }
            })
            .collect();
        if self.v2.show_paths {
            hints::distinguish(&mut rows);
        } else {
            for row in &mut rows {
                row.hint = Default::default();
                row.compact_hint = Default::default();
            }
        }
        super::results::highlight(&mut rows, &ui.get_query());
        let (selected, reopen) = self.files.resolve_selection(update.busy);
        if selected < 0 {
            self.dismiss(ui);
            ui.set_inspection("".into());
        }
        ui.set_alternatives(update.alternatives.min(i32::MAX as usize) as i32);
        ui.set_heading(if self.files.folders {
            "仅文件夹 ×".into()
        } else {
            format!("文件与文件夹  ·  {}", update.count).into()
        });
        let show_prompt = rows.is_empty() && (update.busy || update.unavailable);
        ui.set_empty(
            if show_prompt {
                &update.status
            } else if self.files.folders {
                "没有匹配的文件夹"
            } else {
                "没有匹配的文件或文件夹"
            }
            .into(),
        );
        ui.set_busy(update.busy);
        ui.set_status(if show_prompt {
            "".into()
        } else {
            update.status.into()
        });
        let moved = ui.get_selected() >= 0 && selected != ui.get_selected();
        let restoring = self
            .files
            .restoring
            .take()
            .map(|r| r.offset(ui.get_scroll()));
        ui.set_rows(ModelRc::new(VecModel::from(rows)));
        ui.set_selected(selected);
        let pane = ui.global::<Preview>();
        if reopen && pane.get_enabled() && !pane.get_expanded() {
            self.toggle_preview(ui);
        } else {
            self.sync_preview(ui);
        }
        if let Some(scroll) = restoring {
            self.restore_scroll(ui, scroll);
            // Earlier batches may be too short for the original offset.
            // Explicit navigation cancels restoration in Search::select.
            if update.busy {
                self.files.restoring = Some(ReadingPosition {
                    wanted: scroll,
                    applied: ui.get_scroll(),
                });
            }
        } else if moved && selected >= 0 {
            self.reveal_selection(ui, selected)
        }
    }
    pub fn act_on_file(&mut self, ui: &App, action: &str, id: &str) {
        let Some(i) = self
            .files
            .hits
            .iter()
            .position(|item| item.hit.path.to_str() == Some(id))
        else {
            return;
        };
        if matches!(action, "select" | "menu") {
            ui.set_selected(i as i32);
            self.sync_preview(ui);
        }
        let Verified { hit, identity, .. } = &self.files.hits[i];
        let can_open = files::can_open(&hit.path, hit.is_dir);
        match action {
            "menu" => {
                self.menu_target = id.to_string();
                let mut ops = vec![("locate", "打开所在位置"), ("copy", "复制路径")];
                if can_open {
                    ops.insert(0, ("open", "打开"));
                }
                if hit.is_dir && can_open {
                    ops.insert(
                        1,
                        (
                            "star",
                            if self.folders.find(id).is_some() {
                                "移出收藏"
                            } else {
                                "添加到收藏"
                            },
                        ),
                    );
                }
                self.menu_ops = ops.iter().map(|op| op.0).collect();
                ui.set_menu_index(0);
                ui.set_menu(
                    hit.path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .as_ref()
                        .into(),
                );
                ui.set_actions(super::commands::menu_items(ops));
            }
            "star" if hit.is_dir && can_open => {
                if let Some(key) = self.folders.find(id).map(str::to_owned) {
                    self.remove_folder(ui, &key);
                } else if let Some(path) = files::Checks::new(&self.files.roots).with_verified_path(
                    &hit.path,
                    true,
                    *identity,
                    |path| PathBuf::from(path),
                ) {
                    self.add_folder(ui, &path, None);
                } else {
                    self.toast(ui, "文件夹已移动或不可访问");
                }
            }
            "copy" => {
                let copied = files::Checks::new(&self.files.roots).with_verified_path(
                    &hit.path,
                    hit.is_dir,
                    *identity,
                    |path| {
                        arboard::Clipboard::new()
                            .and_then(|mut c| c.set_text(path))
                            .is_ok()
                    },
                );
                let Some(ok) = copied else {
                    self.close_preview(ui);
                    self.toast(ui, "文件已移动或不可访问");
                    self.files.refresh();
                    return;
                };
                self.toast(
                    ui,
                    if ok {
                        "已复制路径"
                    } else {
                        "剪贴板暂时不可用"
                    },
                );
            }
            "open" if !can_open => self.toast(ui, "此类型可能执行程序，请选择定位"),
            "open" | "locate" if !self.executing => {
                self.executing = true;
                self.auto_hide = true;
                self.jobs.file_action(
                    self.files.roots.clone(),
                    hit.clone(),
                    action == "locate",
                    *identity,
                );
            }
            _ => {}
        }
    }
    pub(super) fn choose_root(
        ui: &App,
        files: &mut crate::storage::FilePreferences,
    ) -> Result<(), String> {
        match window::choose_folder(ui) {
            Ok(Some(path)) => {
                let key = path.to_string_lossy().to_lowercase();
                if files
                    .extra
                    .iter()
                    .any(|p| p.to_string_lossy().to_lowercase() == key)
                {
                    return Err("已在搜索范围内".into());
                } else if let Some(i) = files::defaults([true; 3]).iter().position(|p| {
                    p.as_ref()
                        .is_some_and(|p| p.to_string_lossy().to_lowercase() == key)
                }) {
                    files.standard[i] = true;
                } else {
                    files.extra.push(path)
                }
            }
            Err(e) => return Err(e.to_string()),
            Ok(None) => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use igo_core::files::Hit;

    fn item(name: &str, id: u128) -> Verified {
        Verified {
            modified: String::new(),
            hit: Hit {
                path: PathBuf::from(name),
                is_dir: false,
            },
            identity: files::Identity::fixture(id),
        }
    }

    #[test]
    fn restore_keeps_original_offset_until_manual_scroll_or_selection() {
        let position = ReadingPosition {
            wanted: -490.,
            applied: -117.,
        };
        assert_eq!(position.offset(-117.), -490.);
        assert_eq!(position.offset(-50.), -50.);
        let mut search = Search {
            hits: vec![item("sample.txt", 1)],
            restoring: Some(position),
            ..Default::default()
        };
        search.select(0);
        assert!(search.restoring.is_none());
    }

    #[test]
    fn second_hide_preserves_only_a_still_pending_restore() {
        let mut search = Search {
            hits: vec![item("report.txt", 1)],
            ..Default::default()
        };
        search.select(0);
        search.stop();
        for _ in 0..2 {
            search.resume_preview(true);
            search.restore(Some("report.txt".into()), -490.);
            search.begin_query("report".into());
            assert_eq!(
                search.suspend_target(0.),
                Some(("report.txt".into(), -490.))
            );
            assert!(search.preview_pending());
            search.hits = vec![item("report-old.txt", 2)];
            assert_eq!(search.resolve_selection(true), (-1, false));
            assert!(search.suspend_target(0.).is_some());
            assert!(search.preview_pending());
            search.stop();
        }
        search.resume_preview(true);
        search.restore(Some("report.txt".into()), -490.);
        search.begin_query("report".into());
        search.hits = vec![item("report.txt", 1)];
        assert!(search.suspend_target(0.).is_none());
        assert_eq!(search.resolve_selection(true), (0, true));
        search.hits = vec![item("report.txt", 3)];
        assert_eq!(search.resolve_selection(false), (-1, false));
        assert!(search.suspend_target(0.).is_none() && !search.preview_pending());

        search.select(0);
        search.stop();
        search.resume_preview(true);
        search.restore(Some("report.txt".into()), -490.);
        search.begin_query("report".into());
        search.begin_query("new".into());
        assert!(search.suspend_target(0.).is_none() && !search.preview_pending());
        search.hits = vec![item("new.txt", 4)];
        assert_eq!(search.resolve_selection(false), (0, false));
    }

    #[test]
    fn hidden_preview_waits_for_original_identity_and_never_reopens_on_replacement() {
        let suspended = || {
            let mut search = Search {
                hits: vec![item("chosen.txt", 1)],
                ..Default::default()
            };
            search.select(0);
            search.stop();
            search.resume_preview(true);
            search.restore(Some("chosen.txt".into()), 0.);
            search
        };
        let mut search = suspended();
        search.hits = vec![item("other.txt", 2)];
        assert_eq!(search.resolve_selection(true), (-1, false));
        search.hits.push(item("chosen.txt", 1));
        assert_eq!(search.resolve_selection(true), (1, true));
        assert_eq!(search.resolve_selection(false), (1, false));

        let mut replaced = suspended();
        replaced.hits = vec![item("chosen.txt", 3)];
        assert_eq!(replaced.resolve_selection(false), (-1, false));
        assert!(!replaced.pending_preview);

        let mut reselected = suspended();
        reselected.hits = vec![item("other.txt", 2)];
        reselected.select(0);
        assert_eq!(reselected.resolve_selection(false), (0, false));
        let mut stopped = suspended();
        stopped.folders = true;
        stopped.pending_slash = true;
        stopped.stop();
        assert!(!stopped.pending_preview);
        stopped.forget_selection();
        assert!(matches!(stopped.selection, Selection::Initial));
        assert!(!stopped.folders && !stopped.pending_slash);
        stopped.hits = vec![item("new.txt", 4)];
        assert_eq!(stopped.resolve_selection(false), (0, false));
    }

    #[test]
    fn file_selection_survives_partial_restore_and_fails_closed_on_replacement() {
        let chosen = item("chosen.txt", 2);
        let other = item("other.txt", 1);
        let mut state = Search {
            hits: vec![other.clone(), chosen.clone()],
            ..Default::default()
        };
        assert_eq!(state.selection.index(&state.hits, false), 0);
        state.select(1);
        state.stop();
        state.restore(Some("chosen.txt".into()), -80.);
        assert_eq!(state.selection.index(&[], true), -1);
        assert_eq!(
            state.selection.index(std::slice::from_ref(&other), true),
            -1
        );
        let moved = [chosen.clone(), other.clone()];
        assert_eq!(state.selection.index(&moved, false), 0);
        state.hits = moved.into();
        state.select(0);
        let replaced = [other.clone(), item("chosen.txt", 3)];
        assert_eq!(state.selection.index(&replaced, false), -1);
        assert_eq!(state.selection.index(&replaced, false), -1);
        assert_eq!(state.selection.index(&[chosen], false), -1);
        state.hits = replaced.into();
        state.select(0);
        assert_eq!(state.selection.index(&[other], false), 0);
    }
}
