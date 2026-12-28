//! Folder bookmarks live alongside application favorites but do not change file search scope.
use super::{Page, State};
use crate::{
    App,
    platform::{files, window},
};
use slint::Model;
use std::path::Path;

impl State {
    pub(super) fn reorder(&mut self, ui: &App, id: &str, delta: i32) {
        if self.folders.move_item(id, delta) {
            self.persist_folders();
            self.render(ui, true);
            if let Some(index) = ui
                .get_rows()
                .iter()
                .enumerate()
                .filter(|(i, r)| {
                    r.id == id && (!ui.get_home() || *i >= ui.get_first_count() as usize)
                })
                .map(|(i, _)| i as i32)
                .next()
            {
                ui.set_selected(index);
                self.reveal_selection(ui, index);
            }
        }
    }
    pub(super) fn remove_folder(&mut self, ui: &App, id: &str) {
        if self.folders.remove(id) {
            self.persist_folders();
            if self.page != Page::Files {
                self.render(ui, true);
            }
            self.toast(ui, "已移出收藏");
        }
    }
    pub(super) fn add_folder(&mut self, ui: &App, path: &Path, replace: Option<&str>) {
        if path.parent().is_none() || !files::can_open(path, true) {
            self.toast(ui, "请选择可打开的本地文件夹");
            return;
        }
        if let Err(e) = self.folders.put(path, replace) {
            self.toast(ui, e);
            return;
        }
        self.persist_folders();
        if self.page == Page::AddFavorite {
            self.finish_adding(ui);
        } else if self.page != Page::Files {
            self.render(ui, true);
        }
        self.toast(
            ui,
            if replace.is_some() {
                "已更新文件夹路径"
            } else if self.folders.ids().len() > 6 {
                "已添加，可在「管理」中查看"
            } else {
                "已添加到收藏"
            },
        );
    }
    fn pick_bookmark(&mut self, ui: &App, replace: Option<&str>) {
        match window::choose_folder(ui) {
            Ok(Some(path)) => self.add_folder(ui, &path, replace),
            Ok(None) => {}
            Err(e) => self.toast(ui, &e),
        }
        self.cancel_blur();
        ui.invoke_activate();
    }
    pub(super) fn folder_action(&mut self, ui: &App, action: &str, id: &str) -> bool {
        if !(ui.get_home() || ui.get_adding() || ui.get_managing()) {
            return false;
        }
        if !ui.get_folder_edit_id().is_empty() {
            if action == "folder-save" {
                if let Err(message) = self.folders.rename(&ui.get_folder_edit_id(), id) {
                    self.toast(ui, message);
                    return true;
                }
                self.persist_folders();
                self.render(ui, true);
            } else if action != "folder-cancel" {
                return true;
            }
            ui.set_folder_edit_id("".into());
            ui.invoke_activate();
            return true;
        }
        if action == "folder-pick" {
            self.pick_bookmark(ui, None);
            return true;
        }
        if action == "folder-drop" {
            if !ui.get_menu().is_empty() || !ui.get_inspection().is_empty() {
                return true;
            }
            match files::normalize(Path::new(id)) {
                Ok(path) => self.add_folder(ui, &path, None),
                Err(_) => self.toast(ui, "请拖入可访问的本地文件夹"),
            }
            return true;
        }
        if let Some(delta) = action
            .strip_prefix("move:")
            .and_then(|v| v.parse::<i32>().ok())
        {
            self.reorder(ui, id, delta);
            return true;
        }
        let Some(path) = self.folders.path(id) else {
            return false;
        };
        match action {
            "star" => self.remove_folder(ui, id),
            "open" | "locate" if !self.executing => {
                self.executing = true;
                self.auto_hide = true;
                self.jobs
                    .open_folder(id.to_owned(), path.into(), action == "locate");
            }
            "copy" => self.copy_value(ui, path),
            "folder-replace" => self.pick_bookmark(ui, Some(id)),
            "folder-rename" => {
                ui.set_folder_edit_name(self.folders.label(id).unwrap_or_default().into());
                ui.set_folder_edit_path(self.folders.path(id).unwrap_or_default().into());
                ui.set_folder_edit_id(id.into());
                ui.invoke_edit_folder();
                return true;
            }
            _ => return false,
        }
        ui.invoke_activate();
        true
    }
}
