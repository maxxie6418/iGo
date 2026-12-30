use super::{Page, State, jobs::AppAction};
use crate::{App, platform::window};
use igo_core::AppKind;
use slint::{ComponentHandle, Model, ModelRc, VecModel, platform::Key};

pub(super) fn menu_items(ops: Vec<(&str, &str)>) -> ModelRc<crate::MenuItem> {
    ModelRc::new(VecModel::from(
        ops.into_iter()
            .map(|(id, label)| crate::MenuItem {
                id: id.into(),
                label: label.into(),
                checked: false,
            })
            .collect::<Vec<_>>(),
    ))
}

fn menu_shortcut(
    ops: &[&str],
    ch: char,
    ctrl: bool,
    shift: bool,
    alt: bool,
    copy: bool,
) -> Option<i32> {
    let action = match (ctrl, shift, alt, ch.to_ascii_lowercase()) {
        (true, true, false, 'e') => "locate",
        (true, false, false, 'c') if copy => "copy",
        _ => return None,
    };
    ops.iter().position(|&op| op == action).map(|i| i as i32)
}

impl State {
    pub fn dismiss(&mut self, ui: &App) {
        self.menu_ops.clear();
        self.menu_target.clear();
        ui.set_menu("".into());
        ui.set_actions(ModelRc::default());
    }
    fn menu(&mut self, ui: &App, id: &str) {
        if id.is_empty() {
            return;
        }
        // Esc dismisses the menu. An immediate Enter must act on the row
        // the user just inspected, never a previously highlighted result.
        let Some(index) = ui.get_rows().iter().position(|row| row.id == id) else {
            return;
        };
        if self.selected(ui).as_deref() != Some(id) {
            ui.set_selected(index as i32);
        }
        self.lost_selection = false;
        let star = self.prefs.usage.favorites.iter().any(|x| x == id);
        let mut ops = vec![];
        let folder = self.folders.label(id);
        let title = if let Some(label) = folder {
            ops.extend([
                ("open", "打开文件夹"),
                ("copy", "复制路径"),
                ("folder-rename", "修改显示名"),
                ("folder-replace", "重新选择文件夹"),
                ("locate", "打开所在位置"),
            ]);
            label
        } else if let Some(entry) = self.apps.get(id) {
            ops.extend([("open", "打开窗口"), ("launch-app", "启动应用")]);
            #[cfg(target_os = "macos")]
            if entry.kind == AppKind::Bundle {
                ops.push(("locate", "在访达中显示"));
                ops.push(("copy", "复制应用路径"));
            }
            if entry.kind == AppKind::Shortcut {
                ops.push(("locate", "打开所在位置"));
                ops.push(("copy", "复制快捷方式路径"));
            }
            entry.name.as_str()
        } else if star {
            "入口已失效"
        } else {
            return;
        };
        ops.push((
            "star",
            if star || folder.is_some() {
                "移出收藏"
            } else {
                "添加到收藏"
            },
        ));
        // In the app menu the favorite action follows both open actions. Folder bookmarks
        // keep their existing rename/replace order.
        if folder.is_none() && ops.len() > 2 {
            ops[2..].rotate_right(1);
        }
        self.menu_target = id.to_owned();
        self.menu_ops = ops.iter().map(|p| p.0).collect();
        ui.set_menu_index(0);
        ui.set_menu(title.into());
        ui.set_actions(menu_items(ops));
    }
    fn choose(&mut self, ui: &App, i: i32) {
        if let Some(op) = self.menu_ops.get(i as usize).copied() {
            let id = self.menu_target.clone();
            self.dismiss(ui);
            if let Some(name) = op.strip_prefix("toolbar-") {
                self.command(ui, name)
            } else {
                self.action(ui, op, &id);
            }
        }
    }
    pub fn action(&mut self, ui: &App, action: &str, id: &str) {
        // A pointer action leaves the F6 toolbar. Otherwise Enter or Esc
        // can be consumed by its old mode before the item menu sees it.
        ui.set_tool_focus(-1);
        self.auto_hide = false;
        if matches!(
            ui.get_connection().as_str(),
            "translation-prompt" | "chat-prompt"
        ) {
            match action {
                "save-prompt" => self.save_prompt(ui),
                "edit-prompt" => ui.set_config_error("".into()),
                _ => (),
            }
            return;
        }
        if !ui.get_binding_title().is_empty() {
            if action == "binding" {
                self.binding_action(ui, id)
            }
            return;
        }
        if self.detail.is_some() {
            if action == "detail" {
                ui.set_detail_navigating(false);
                self.detail_action(ui, id);
            }
            return;
        }
        if action == "note-error" {
            self.toast(ui, id);
            return;
        }
        if action == "format" {
            self.note_format(ui, id);
            return;
        }
        if self.page == Page::Note || ui.get_collapsed() {
            return;
        }
        if self.page == Page::Home
            && let Some(row) = ui.get_rows().row_data(0)
            && row.calculation
            && row.id == id
        {
            if action == "open"
                && !row.missing
                && row.location == ui.get_query()
                && !ui.get_composing()
            {
                self.copy_value(ui, &row.label);
                ui.invoke_activate();
            }
            return;
        }
        if self.folder_action(ui, action, id) {
            return;
        }
        if ui.get_file_mode() && action != "choose" {
            self.act_on_file(ui, action, id);
            ui.invoke_activate();
            return;
        }
        if self.page == Page::AddFavorite
            && matches!(action, "open" | "launch-app" | "star" | "menu" | "locate")
        {
            if matches!(action, "open" | "star")
                && self.apps.get(id).is_some()
                && !self.prefs.usage.favorites.iter().any(|f| f == id)
            {
                self.prefs.usage.toggle_favorite(id);
                self.folders.reconcile(&self.prefs.usage.favorites);
                self.persist();
                self.finish_adding(ui);
                self.toast(ui, "已添加到收藏");
            }
            return;
        }
        match action {
            "menu" => self.menu(ui, id),
            "choose" => {
                if let Ok(i) = id.parse() {
                    self.choose(ui, i)
                }
            }
            "category" => {
                self.category = id.parse::<i32>().unwrap_or_default().clamp(0, 4);
                ui.set_query("".into());
                self.render(ui, false);
            }
            "option" => self.option(ui, id),
            "open" if id.is_empty() => self.command(ui, "add-favorite"),
            "star" if !id.is_empty() => {
                if self.apps.get(id).is_none()
                    && !self.prefs.usage.favorites.iter().any(|x| x == id)
                {
                    return;
                }
                let added = self.prefs.usage.toggle_favorite(id);
                self.folders.reconcile(&self.prefs.usage.favorites);
                if !added {
                    self.persist_folders();
                }
                self.persist();
                self.render(ui, true);
                self.toast(
                    ui,
                    if added {
                        "已添加到收藏"
                    } else {
                        "已移出收藏"
                    },
                );
            }
            "open" | "launch-app" | "locate" => {
                if self.executing {
                    return;
                }
                let Some(entry) = self.apps.get(id) else {
                    self.toast(ui, "入口已失效，可刷新目录或移出收藏");
                    return;
                };
                self.executing = true;
                self.auto_hide = true;
                if self.v2.smart_search && action != "locate" && self.page == Page::Home {
                    self.intent.opening(&ui.get_query(), false);
                }
                let operation = match action {
                    "locate" => AppAction::Locate,
                    "launch-app" => AppAction::Launch,
                    _ => AppAction::Open,
                };
                self.jobs.execute(entry.clone(), operation);
                ui.set_status("正在打开…".into());
            }
            "copy" => {
                if let Some(entry) = self.apps.get(id) {
                    let ok = arboard::Clipboard::new()
                        .and_then(|mut c| c.set_text(&entry.source))
                        .is_ok();
                    self.toast(
                        ui,
                        if ok {
                            if cfg!(target_os = "macos") {
                                "已复制应用路径"
                            } else {
                                "已复制快捷方式路径"
                            }
                        } else {
                            "剪贴板暂时不可用"
                        },
                    );
                }
            }
            _ => {}
        }
        ui.invoke_activate();
    }

    pub(super) fn place_window(&self, ui: &App) {
        let ((x, y), display) = self.placement.unwrap_or((
            crate::storage::DEFAULT_POSITION,
            window::DisplayAnchor::default(),
        ));
        window::place_on(ui, Some(display), x, y);
    }

    fn move_grip(&mut self, ui: &App) {
        if let Some(grip) = self.drag
            && let Some(placement) = window::drag(ui, grip)
        {
            self.placement = Some(placement);
        }
    }

    pub fn command(&mut self, ui: &App, name: &str) {
        if name == "toggle-auto-index" {
            self.toggle_auto_index(ui);
            return;
        }
        if name == "auto-index" {
            self.index_command("auto");
            return;
        }
        if self.workspace.active() && matches!(name, "toggle" | "show") {
            self.close_workspace(ui, true);
            return;
        }
        #[cfg(windows)]
        if name == "quit-for-update" {
            // The installer can request this while the launcher is hidden.
            if self.save_for_update(ui) {
                let _ = slint::quit_event_loop();
            }
            return;
        }
        #[cfg(target_os = "macos")]
        if name == "mac-restore-dock" {
            if let Err(e) = self.resident.set_dock(self.v2.show_dock) {
                self.toast(ui, e);
            }
            return;
        }
        if let Some(op) = name.strip_prefix("alarm:") {
            self.reminder_action(ui, op);
            return;
        }
        if name.starts_with("desk-") || name == "note-detach" {
            self.desk_command(ui, name);
            return;
        }
        if name == "note-save" {
            self.autosave_note(ui);
            return;
        }
        if ui.get_detached() && matches!(name, "note-changed" | "note-selection") {
            if name == "note-changed" {
                self.note_changed(ui);
            } else {
                self.note_selection(ui);
            }
            return;
        }
        if !ui.window().is_visible()
            && !matches!(
                name,
                "show" | "toggle" | "settings" | "quit" | "receive" | "expire-hidden"
            )
        {
            return;
        }
        if !name.starts_with("media-cancel")
            && !matches!(
                name,
                "receive"
                    | "animate-height"
                    | "note-layout"
                    | "note-selection"
                    | "frame"
                    | "scale"
                    | "scroll"
                    | "deactivate"
                    | "check-blur"
                    | "expire-hidden"
            )
        {
            self.auto_hide = false;
        }
        match name {
            "receive" => self.receive(ui),
            "file-drag-end" => {
                self.dragging_file = false;
                self.schedule_blur(ui);
            }
            "browse" if !ui.get_composing() => self.browse(ui),
            "hold-window" => {
                self.cancel_blur();
                ui.set_held(!ui.get_held());
                ui.invoke_activate();
            }
            "web" => self.web(ui),
            "unpin" => self.unpin(ui),
            "quick-pin" | "quick-timer" => self.quick_note(ui, name == "quick-timer"),
            "first-reminder" => self.first_reminder(ui),
            "reveal-pin" => {
                if let Some(id) = self.marks.data.pin.clone() {
                    self.reveal_paragraph(ui, &id)
                }
            }
            "note" => self.switch(ui, Page::Note),
            "note-next" if self.page == Page::Note => self.next_mode(ui),
            "note-changed" => self.note_changed(ui),
            "note-selection" => self.note_selection(ui),
            "note-layout" => self.show_note(ui, false),
            "note-input" if self.page == Page::Note => ui.invoke_activate(),
            "note-focus" => self.show_note(ui, true),
            "note-tools" if self.page == Page::Note && self.mode_pages().count() > 1 => {
                self.command(ui, "focus-mode");
                self.show_note(ui, false);
                ui.invoke_activate();
            }
            #[cfg(target_os = "macos")]
            "animate-height" => {
                // AppKit may synchronously redraw during set_size, re-entering Slint's
                // change tracker. Leave the drawn callback before resizing and sample
                // the latest frame so queued events cannot replay stale heights.
                let _ = ui.as_weak().upgrade_in_event_loop(|ui| {
                    window::resize(&ui, ui.get_drawn(), false);
                });
            }
            #[cfg(windows)]
            "animate-height" => window::resize(ui, ui.get_drawn(), true),
            "media-error" => self.toast(ui, "媒体控制不可用，请检查播放器和系统权限"),
            name if name.starts_with("media-") => self.media.command(name),
            "preview" if ui.get_file_mode() => self.toggle_preview(ui),
            "cancel-service" => self.close_service(ui),
            "composition" if self.page == Page::Translation => self.prepare_translation(ui, false),
            "lookup"
                if self.page == Page::Translation
                    && (self.language.provider == crate::storage::Provider::Local
                        || ui.global::<crate::Translation>().get_status() == "scheduled") =>
            {
                self.run_translation(ui)
            }
            #[cfg(target_os = "macos")]
            "native-hide" => self.hide(ui),
            "deactivate" => self.schedule_blur(ui),
            "check-blur" => self.check_blur(ui),
            "expire-hidden" => self.expire_hidden(ui),
            "toggle" if ui.window().is_visible() && window::foreground(ui) => self.hide(ui),
            "toggle" | "show" if ui.window().is_visible() => window::focus(ui),
            "toggle" | "show" => self.show(ui),
            "quit" => {
                let _ = slint::quit_event_loop();
            }
            "settings" if !self.workspace.embedded() => {
                let page = match self.page {
                    Page::Files => 4,
                    Page::All | Page::Favorites | Page::AddFavorite => 3,
                    Page::Translation => 5,
                    Page::Note => 6,
                    Page::Chat => 7,
                    _ => 0,
                };
                self.open_workspace(ui, page);
            }
            "settings" => {
                if !ui.window().is_visible() {
                    self.show(ui);
                }
                if self.page != Page::Settings {
                    self.change(ui, Page::Settings);
                }
                window::focus(ui);
            }
            "focus-mode" => {
                if ui.get_minimal() {
                    self.browse(ui);
                }
                ui.set_tool_focus(
                    ui.get_modes()
                        .iter()
                        .position(|m| m == ui.get_mode())
                        .unwrap_or_default() as i32,
                );
            }
            "back" => self.back(ui),
            "clear" => {
                self.choosing_result = false;
                ui.set_query("".into());
                ui.invoke_select_text(0, 0);
                ui.set_editing(false);
                self.files.pending_slash = false;
                self.render(ui, false);
                ui.invoke_activate();
            }
            "all" if self.panel.apps => self.change(ui, Page::All),
            "scope" if ui.get_file_mode() && !self.workspace.embedded() => {
                self.open_workspace(ui, 4)
            }
            "scope" if ui.get_file_mode() => {
                self.change(ui, Page::Settings);
                self.category = 3;
                self.settings_rows(ui);
                self.open_detail(ui, "files");
            }
            "search-type" if ui.get_file_mode() => self.show_file_scopes(ui),
            "search-more" if matches!(self.page, Page::Files | Page::Home | Page::All) => {
                ui.set_tool_focus(-1);
                let mut ops = if ui.get_file_mode() {
                    vec![
                        ("toolbar-refresh", "刷新文件索引"),
                        ("toolbar-scope", "文件搜索设置"),
                    ]
                } else {
                    vec![
                        ("toolbar-refresh", "刷新应用"),
                        ("toolbar-all", "全部应用"),
                        ("toolbar-settings", "设置"),
                    ]
                };
                ops.push((
                    "toolbar-hold-window",
                    if ui.get_held() {
                        "取消固定搜索窗"
                    } else {
                        "临时固定搜索窗"
                    },
                ));
                self.menu_target = "toolbar".into();
                self.menu_ops = ops.iter().map(|v| v.0).collect();
                ui.set_menu_index(0);
                ui.set_menu("更多搜索操作".into());
                ui.set_actions(menu_items(ops));
            }
            "mixed" | "folders" | "file-pdf" | "file-docs" | "file-image" | "file-text"
            | "file-zip"
                if ui.get_file_mode() && !ui.get_composing() =>
            {
                self.choosing_result = false;
                self.change_file_scope(ui, name);
            }
            "files" => self.switch(ui, Page::Files),
            "apps" => self.switch(ui, Page::Home),
            "translation" => self.switch(ui, Page::Translation),
            "chat" => self.switch(ui, Page::Chat),
            "refresh" if matches!(self.page, Page::Chat | Page::Translation) => {}
            "refresh" if ui.get_file_mode() => self.files.refresh(),
            "favorites" if self.panel.apps => self.change(ui, Page::Favorites),
            "add-favorite"
                if self.panel.apps
                    && !ui.get_composing()
                    && matches!(self.page, Page::Home | Page::Favorites) =>
            {
                self.add_origin = (self.page == Page::Favorites).then(|| self.reading_position(ui));
                self.change(ui, Page::AddFavorite);
            }
            "refresh" => {
                self.refresh(false);
                self.render(ui, true);
            }
            "dismiss" => self.dismiss(ui),
            "scroll" => self.update_icons(ui),
            "scale" => {
                self.icons.clear();
                if self.drag.is_some() {
                    self.move_grip(ui);
                } else {
                    self.place_window(ui);
                }
                self.update_icons(ui);
                window::resize(ui, ui.get_desired(), true);
                self.show_note(ui, false);
            }
            "frame" => {
                window::resize(ui, ui.get_desired(), true);
                self.bind_layout(ui);
                self.show_note(ui, false);
                self.resident.watch_activation(ui);
            }
            "edit" if self.page == Page::Note => self.input_state(ui),
            "edit" => {
                self.choosing_result = false;
                self.dismiss(ui);
                self.prefix(ui);
                self.render(ui, false);
            }
            "drag-start" => self.drag = window::grip(ui),
            "drag" if self.drag.is_some() => {
                self.move_grip(ui);
                window::resize(ui, ui.get_desired(), false);
            }
            "drag-end" => self.drag = None,
            _ => {}
        }
    }
    pub fn key(
        &mut self,
        ui: &App,
        text: &str,
        ctrl: bool,
        shift: bool,
        alt: bool,
        repeat: bool,
    ) -> bool {
        let mut chars = text.chars();
        let Some(ch) = chars.next() else { return false };
        if chars.next().is_some() || ui.get_composing() {
            return false;
        }
        if !repeat {
            self.auto_hide = false;
        }
        if self.detail.is_some() {
            self.detail_key(ui, ch, shift, repeat);
            return true;
        }
        if !ui.get_binding_title().is_empty() {
            if !repeat {
                self.capture_binding(ui, ch, ctrl, shift, alt);
            }
            return true;
        }
        let binding = super::shortcuts::chord(ch, ctrl, shift, alt)
            .and_then(|s| self.v2.keys.iter().position(|key| *key == s));
        if ui.get_media_focus() {
            ui.set_media_focus(false);
            if ch == char::from(Key::Escape) {
                return true;
            }
            if ui.get_media_visible() && (ch == ' ' || ch == char::from(Key::Return)) {
                if !repeat {
                    let media = ui.get_media();
                    if media.needs_access {
                        self.media.command("media-access");
                    } else if media.can_play {
                        let (down, up) = if media.playing {
                            ("media-down-pause", "media-pause")
                        } else {
                            ("media-down-play", "media-play")
                        };
                        self.media.command(down);
                        self.media.command(up);
                    }
                }
                return true;
            }
        }
        let is = |key: Key| ch == char::from(key);
        #[cfg(target_os = "macos")]
        if ctrl && ch.eq_ignore_ascii_case(&'w') {
            self.hide(ui);
            return true;
        }
        if ctrl && ch.eq_ignore_ascii_case(&'q') {
            self.command(ui, "quit");
            return true;
        }
        if ui.get_pin_writing() && is(Key::Return) {
            if !repeat && !ctrl && !shift && !alt {
                self.add_line(ui, &ui.get_query(), true);
            }
            return true;
        }
        if binding == Some(5) {
            if !repeat {
                self.web(ui);
            }
            return true;
        }
        if !self.menu_target.is_empty() {
            let n = self.menu_ops.len() as i32;
            let i = ui.get_menu_index();
            if let Some(index) = menu_shortcut(
                &self.menu_ops,
                ch,
                ctrl,
                shift,
                alt,
                ui.get_file_mode() && ui.get_anchor() == ui.get_cursor(),
            ) {
                if !repeat {
                    self.choose(ui, index);
                }
                return true;
            }
            if is(Key::DownArrow) {
                ui.set_menu_index((i + 1) % n)
            } else if is(Key::UpArrow) {
                ui.set_menu_index((i + n - 1) % n)
            } else if is(Key::Return) && !repeat {
                self.choose(ui, i)
            } else if is(Key::Escape) || is(Key::Tab) {
                self.dismiss(ui)
            }
            return true;
        }
        if self.inspect_key(ui, ch, repeat)
            || (ui.get_settings() && self.settings_key(ui, ch, ctrl, shift, alt, repeat))
        {
            return true;
        }
        if alt
            && !ctrl
            && !shift
            && is(Key::UpArrow)
            && !ui.get_blank()
            && !ui.get_settings()
            && !ui.get_chatting()
        {
            if !repeat {
                self.quick_note(ui, false);
            }
            return true;
        }
        if is(Key::Escape) {
            if !repeat {
                if cfg!(target_os = "macos")
                    && self.page == Page::Home
                    && !self.choosing_result
                    && ui.get_query().trim().is_empty()
                {
                    self.hide(ui);
                } else {
                    self.back(ui)
                }
            }
            return true;
        }
        if !ui.get_settings() && binding == Some(3) && ui.get_modes().row_count() > 1 {
            if !repeat {
                self.command(ui, "focus-mode");
            }
            return true;
        }
        if !ui.get_settings() && binding == Some(4) && ui.get_media_visible() {
            if !repeat {
                ui.set_media_focus(true);
            }
            return true;
        }
        if binding == Some(0) || (ctrl && ch == ',') {
            if !repeat {
                if ui.get_settings() {
                    self.back(ui)
                } else {
                    self.command(ui, "settings")
                }
            }
            return true;
        }
        if binding == Some(1) {
            if !repeat {
                self.command(ui, "refresh");
            }
            return true;
        }
        if self.page == Page::Home
            && is(Key::Tab)
            && !ctrl
            && !alt
            && !shift
            && let Some(row) = ui.get_rows().row_data(0)
            && row.calculation
            && !row.missing
            && row.location == ui.get_query()
        {
            if !repeat && !ui.get_composing() {
                self.replace_input(ui, &row.label);
                self.choosing_result = false;
                self.render(ui, false);
                ui.invoke_activate();
            }
            return true;
        }
        if binding == Some(2) {
            if !repeat && !ui.get_settings() {
                self.next_mode(ui);
            }
            return true;
        }
        if !ui.get_settings() && ch == ' ' && !ctrl && !alt && !shift && !repeat && self.suffix(ui)
        {
            return true;
        }
        if ctrl
            && !alt
            && is(Key::Return)
            // Earlier versions allowed a custom preview shortcut here.
            && !(binding == Some(6) && ui.get_file_mode() && ui.global::<crate::Preview>().get_enabled())
            && matches!(
                self.page,
                Page::Home | Page::All | Page::Favorites | Page::Files | Page::Translation
            )
        {
            if !repeat {
                self.switch(
                    ui,
                    if shift {
                        Page::Translation
                    } else {
                        Page::Files
                    },
                );
            }
            return true;
        }
        if self.page == Page::Note {
            if is(Key::Return) {
                let query = ui.get_query();
                if !repeat && !ctrl && !alt && !shift && !query.trim().is_empty() {
                    self.add_line(ui, &query, false);
                }
                return true;
            }
            if is(Key::DownArrow) && !ctrl && !alt && !shift {
                self.show_note(ui, true);
                return true;
            }
            return false;
        }
        if ui.get_collapsed() {
            if is(Key::DownArrow) && !ctrl && !alt && !shift {
                if !repeat {
                    self.browse(ui);
                }
                return true;
            }
            if ctrl && ch.eq_ignore_ascii_case(&'d') {
                if !repeat {
                    self.command(ui, "add-favorite");
                }
                return true;
            }
            return is(Key::Return);
        }
        if matches!(self.page, Page::Translation | Page::Chat) {
            return self.language_key(ui, ch, ctrl, shift, repeat);
        }
        // Leave caret movement, text selection and IME navigation to the editor.
        if ui.get_file_mode()
            && is(Key::RightArrow)
            && !ctrl
            && !shift
            && !alt
            && ui.get_cursor() == ui.get_anchor()
            && ui.get_cursor() == ui.get_query().len() as i32
            && ui.get_selected() >= 0
            && ui.global::<crate::Preview>().get_enabled()
            && !ui.global::<crate::Preview>().get_expanded()
        {
            if !repeat {
                self.toggle_preview(ui);
            }
            return true;
        }
        if ui.get_result_columns() == 1
            && (is(Key::LeftArrow)
                || is(Key::RightArrow)
                || is(Key::Home)
                || is(Key::End)
                || ctrl && ch.eq_ignore_ascii_case(&'a'))
        {
            self.choosing_result = false;
            self.close_preview(ui);
        }
        if ui.get_settings() {
            return false;
        }
        if ui.get_adding() && ctrl && ch.eq_ignore_ascii_case(&'o') {
            if !repeat {
                self.action(ui, "folder-pick", "");
            }
            return true;
        }
        if ui.get_file_mode() && binding == Some(6) && ui.global::<crate::Preview>().get_enabled() {
            if !repeat {
                self.toggle_preview(ui);
            }
            return true;
        }
        if ui.get_file_mode() && ctrl && shift && ch.eq_ignore_ascii_case(&'s') {
            if !repeat {
                self.command(ui, "scope");
            }
            return true;
        }
        if alt
            && !ctrl
            && !shift
            && (is(Key::LeftArrow) || is(Key::RightArrow))
            && (ui.get_home() || ui.get_managing())
        {
            if let Some(id) = self.selected(ui)
                && (ui.get_selected() >= ui.get_first_count() || ui.get_managing())
            {
                self.reorder(ui, &id, if is(Key::LeftArrow) { -1 } else { 1 });
            }
            return true;
        }
        if !ui.get_home() && !ctrl && !alt && !shift && (is(Key::PageDown) || is(Key::PageUp)) {
            self.page_results(ui, is(Key::PageDown));
            return true;
        }
        if is(Key::DownArrow) || is(Key::UpArrow) {
            self.navigate(
                ui,
                if is(Key::DownArrow) { 1 } else { -1 } * ui.get_result_columns(),
            );
            return true;
        }
        if ui.get_result_columns() > 1 && (is(Key::LeftArrow) || is(Key::RightArrow)) {
            self.navigate(ui, if is(Key::LeftArrow) { -1 } else { 1 });
            return true;
        }
        if is(Key::Return) {
            if !repeat && let Some(id) = self.selected(ui) {
                self.action(ui, "open", &id)
            }
            return true;
        }
        if ui.get_home()
            && self.prefs.numbers
            && !ctrl
            && !alt
            && !shift
            && ('1'..='9').contains(&ch)
            && let Some(row) = ui.get_rows().row_data((ch as u8 - b'1') as usize)
            && !row.id.is_empty()
        {
            if !repeat {
                self.action(ui, "open", &row.id)
            }
            return true;
        }
        let op = if (shift && is(Key::F10)) || is(Key::Menu) {
            "menu"
        } else if ui.get_file_mode()
            && ctrl
            && ch.eq_ignore_ascii_case(&'c')
            && ui.get_anchor() == ui.get_cursor()
        {
            "copy"
        } else if ctrl && shift && ch.eq_ignore_ascii_case(&'e') {
            "locate"
        } else if ctrl && ch.eq_ignore_ascii_case(&'d') {
            if (ui.get_home()
                && (ui.get_starter() || self.selected(ui).is_some_and(|id| id.is_empty())))
                || (self.page == Page::Favorites
                    && ui.get_query().is_empty()
                    && ui.get_rows().row_count() == 0)
            {
                if !repeat {
                    self.command(ui, "add-favorite");
                }
                return true;
            }
            "star"
        } else {
            return false;
        };
        if !repeat && let Some(id) = self.selected(ui) {
            if let Some(name) = op.strip_prefix("toolbar-") {
                self.command(ui, name)
            } else {
                self.action(ui, op, &id);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::menu_shortcut;
    #[test]
    fn menu_keys_resolve_available_actions_and_respect_text_selection() {
        let ops = ["open", "star", "locate", "copy"];
        assert_eq!(menu_shortcut(&ops, 'E', true, true, false, false), Some(2));
        assert_eq!(menu_shortcut(&ops, 'c', true, false, false, true), Some(3));
        assert_eq!(menu_shortcut(&ops, 'c', true, false, false, false), None);
        assert_eq!(menu_shortcut(&ops, 'c', true, false, true, true), None);
        assert_eq!(
            menu_shortcut(&ops[..2], 'e', true, true, false, false),
            None
        );
    }
}
