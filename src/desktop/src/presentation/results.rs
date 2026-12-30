use super::{Page, State};
use crate::{App, Entry};
use igo_core::{AppEntry, AppKind, Catalog};
use slint::{ComponentHandle, Model, ModelRc, VecModel, platform::Key};
use std::{collections::HashMap, path::Path};

pub(super) fn highlight(rows: &mut [Entry], query: &str, pinyin: bool) {
    use igo_core::files::match_span;
    let query = query.trim();
    let (parent, leaf) = query
        .rsplit_once(['/', '\\', '／', '＼'])
        .unwrap_or((query, query));
    let parts = |text: &str, span: std::ops::Range<usize>| {
        (
            slint::SharedString::from(&text[..span.start]),
            slint::SharedString::from(&text[span.clone()]),
            slint::SharedString::from(&text[span.end..]),
        )
    };
    for row in rows {
        let name = row.label.as_str();
        let term = if row.file { leaf } else { query };
        let mut hit = match_span(name, term, pinyin);
        let mut title = name;
        if row.file
            && !row.folder
            && let Some(dot) = name.rfind('.').filter(|i| *i != 0)
            && hit.as_ref().is_none_or(|r| r.end <= dot)
        {
            title = &name[..dot];
            row.extension = name[dot..].into();
            if hit.is_none()
                && let Some((stem, suffix)) = term.rsplit_once(['.', '。', '．'])
                && suffix.eq_ignore_ascii_case(&name[dot + 1..])
            {
                hit = match_span(title, stem, pinyin);
            }
        }
        if hit.is_none() && row.file && term.contains(char::is_whitespace) {
            hit = term
                .split_whitespace()
                .find_map(|word| match_span(title, word, pinyin));
        }
        if let Some(span) = hit {
            (row.before_match, row.match_text, row.after_match) = parts(title, span);
        } else if !row.extension.is_empty() {
            row.before_match = title.into();
        }
        if row.file && !parent.is_empty() {
            let runs = |text: &str| {
                match_span(text, parent, false)
                    .or_else(|| {
                        parent
                            .split_whitespace()
                            .find_map(|word| match_span(text, word, false))
                    })
                    .map(|span| parts(text, span))
            };
            if let Some(parts) = runs(&row.hint) {
                (row.hint_prefix, row.hint_match, row.hint_suffix) = parts;
            }
            if let Some(parts) = runs(&row.compact_hint) {
                (row.compact_prefix, row.compact_match, row.compact_suffix) = parts;
            }
        }
    }
}

fn unavailable(id: &str) -> String {
    let raw = id.rsplit(['\\', '/', ':', '!']).next().unwrap_or(id);
    raw.strip_suffix(".lnk").unwrap_or(raw).to_owned()
}

impl State {
    fn row(&self, id: &str, slot: usize) -> Entry {
        if let Some(path) = self.folders.path(id) {
            return Entry {
                id: id.into(),
                label: self.folders.label(id).unwrap_or(path).into(),
                location: path.into(),
                slot: slot as i32,
                favorite: true,
                folder: true,
                ..Default::default()
            };
        }
        let app = self.apps.get(id);
        let label = app
            .map(|a| a.name.clone())
            .unwrap_or_else(|| unavailable(id));
        Entry {
            id: id.into(),
            label: label.into(),
            location: app.map_or(id, |entry| entry.source.as_str()).into(),
            slot: slot as i32,
            missing: app.is_none(),
            favorite: self.prefs.usage.favorites.iter().any(|x| x == id),
            hint: if app.is_none() {
                "入口已失效".into()
            } else {
                Default::default()
            },
            ..Default::default()
        }
    }
    fn grid(&self, ui: &App) -> Vec<Entry> {
        let columns = ui.get_result_columns() as usize;
        let usage = &self.prefs.usage;
        let mut out = Vec::new();
        if self.prefs.show_recent {
            for id in usage
                .recent
                .iter()
                .filter(|id| self.apps.get(id).is_some())
                .take(columns)
            {
                out.push(self.row(id, out.len()))
            }
        }
        // Keep an untouched home empty, even as directory snapshots arrive.
        let favorites = self.folders.ids();
        let starter = out.is_empty() && favorites.is_empty();
        ui.set_starter(starter);
        ui.set_first_count(out.len() as i32);
        if starter {
            return out;
        }
        let start = if out.is_empty() { 0 } else { columns };
        for (i, id) in favorites.iter().take(columns).enumerate() {
            out.push(self.row(id, start + i));
        }
        if favorites.len() < columns {
            out.push(Entry {
                label: "添加".into(),
                slot: (start + favorites.len()) as i32,
                ..Default::default()
            });
        }
        out
    }
    fn list(&self, query: &str) -> Vec<Entry> {
        let usage = &self.prefs.usage;
        if self.page == Page::Favorites {
            let q = query.to_lowercase();
            let apps = if q.is_empty() {
                Default::default()
            } else {
                self.apps
                    .search(query, usage, &self.prefs.search)
                    .into_iter()
                    .map(|i| &self.apps.entries()[i].id)
                    .collect::<std::collections::HashSet<_>>()
            };
            return self
                .folders
                .ids()
                .iter()
                .filter(|id| {
                    q.is_empty()
                        || apps.contains(id)
                        || self
                            .folders
                            .label(id)
                            .is_some_and(|name| name.to_lowercase().contains(&q))
                        || self
                            .folders
                            .path(id)
                            .is_some_and(|path| path.to_lowercase().contains(&q))
                })
                .enumerate()
                .map(|(i, id)| self.row(id, i))
                .collect();
        }
        let entries = self.apps.entries();
        let mut rows: Vec<Entry> = vec![];
        for i in self.apps.search(query, usage, &self.prefs.search) {
            let a = &entries[i];
            if self.page == Page::AddFavorite && usage.favorites.contains(&a.id) {
                continue;
            }
            rows.push(self.row(&a.id, rows.len()));
        }
        rows
    }
    pub(super) fn inspect_key(&self, ui: &App, ch: char, repeat: bool) -> bool {
        if !ui.get_inspection().is_empty() {
            if !repeat
                && (ch == char::from(Key::F2)
                    || ch == char::from(Key::Escape)
                    || ch == char::from(Key::Return))
            {
                ui.set_inspection("".into());
                ui.invoke_activate();
            }
            return true;
        }
        if ch != char::from(Key::F2) {
            return false;
        }
        if repeat || ui.get_selected() < 0 || !ui.get_connection().is_empty() {
            return true;
        }
        let selected = ui.get_selected() as usize;
        if self.page == Page::Settings {
            if let Some(row) = ui.get_options().row_data(selected)
                && !row.toggle
            {
                let text = if row.id.starts_with("remove-") {
                    row.label
                } else {
                    format!("{}\n{}", row.label, row.value).into()
                };
                ui.set_inspection(text);
            }
        } else if let Some(row) = ui.get_rows().row_data(selected)
            && !row.id.is_empty()
        {
            let path = if row.file { &row.id } else { &row.location };
            ui.set_inspection(format!("{}\n{path}", row.label).into());
        }
        true
    }
    pub fn selected(&self, ui: &App) -> Option<String> {
        ui.get_rows()
            .row_data(ui.get_selected() as usize)
            .map(|r| r.id.to_string())
    }
    pub fn update_icons(&self, ui: &App) {
        if ui.window().is_visible()
            && !ui.get_settings()
            && !ui.get_file_mode()
            && !matches!(
                self.page,
                Page::Files | Page::Chat | Page::Translation | Page::Note
            )
            && !ui.get_collapsed()
        {
            self.icons.update(ui, &self.apps, self.prefs.icons)
        }
    }
    pub fn render(&mut self, ui: &App, preserve: bool) {
        // Settings may temporarily cover the picker. Any other navigation
        // leaves it for good, including mode prefixes typed into its filter.
        if !matches!(self.page, Page::AddFavorite | Page::Settings) {
            self.add_origin = None;
        }
        let q = ui.get_query();
        let home = self.page == Page::Home && q.trim().is_empty();
        ui.set_settings(self.page == Page::Settings);
        self.render_modes(ui);
        if home {
            self.intent.apps_only = false;
        }
        ui.set_home(home);
        ui.set_app_grid(self.page == Page::All && q.trim().is_empty());
        ui.set_adding(self.page == Page::AddFavorite);
        ui.set_managing(self.page == Page::Favorites);
        ui.set_pinyin(self.prefs.search.pinyin);
        ui.set_files_enabled(self.enabled(Page::Files));
        ui.set_translation_enabled(self.enabled(Page::Translation));
        if !preserve {
            ui.set_keyboard_selection(false);
        }
        self.cancel_probe();
        let default_search =
            self.page == Page::Home && !home && !ui.get_pin_writing() && !ui.get_collapsed();
        let calculation = (default_search && !self.intent.apps_only)
            .then(|| igo_core::calculator::calculate(&q))
            .flatten();
        let matches = (default_search && calculation.is_none()).then(|| {
            self.apps
                .search_scored(q.trim(), &self.prefs.usage, &self.prefs.search)
        });
        let showing_files = ui.get_file_mode();
        if let Some(hits) = &matches
            && !self.intent.apps_only
            && self.enabled(Page::Files)
            && self.want_files(ui, hits, preserve)
        {
            ui.set_file_mode(true);
            self.icons.clear();
            self.request_files(ui);
            return;
        }
        if showing_files && self.page == Page::Home {
            self.close_preview(ui);
            self.files
                .suspend(self.panel.files && self.prefs.files.enabled);
            self.files.forget_selection();
        }
        if self.intent.comparing.is_some() {
            self.probe_files(ui);
        }
        let preserve = preserve && !showing_files;
        ui.set_file_mode(self.page == Page::Files);
        if self.page == Page::Files {
            self.request_files(ui);
            return;
        }
        ui.set_folders(false);
        ui.set_alternatives(0);
        if let Some(answer) = calculation {
            self.icons.clear();
            self.lost_selection = false;
            let (label, hint, missing) = match answer {
                Ok(value) => (value, "Enter 复制 · Tab 继续计算", false),
                Err(message) => (message.to_owned(), "请修改算式", true),
            };
            let row = Entry {
                id: format!("calc:{q}").into(),
                calculation: true,
                missing,
                label: label.into(),
                location: q,
                hint: hint.into(),
                ..Default::default()
            };
            ui.set_busy(false);
            ui.set_status("".into());
            ui.set_heading("计算结果".into());
            ui.set_rows(ModelRc::new(VecModel::from(vec![row])));
            ui.set_selected(0);
            ui.set_scroll(0.);
            return;
        }
        if self.page == Page::Note || ui.get_collapsed() {
            self.icons.clear();
            ui.set_selected(-1);
            ui.set_rows(ModelRc::default());
            ui.set_scroll(0.);
            if self.page == Page::Note {
                self.show_note(ui, false);
            }
            return;
        }
        if matches!(self.page, Page::Translation | Page::Chat) {
            self.icons.clear();
            ui.set_selected(-1);
            ui.set_rows(ModelRc::default());
            if self.page == Page::Chat {
                self.render_chat(ui);
            } else if !preserve {
                self.prepare_translation(ui, false);
            }
            return;
        }
        ui.set_numbers(self.prefs.numbers);
        ui.set_busy(self.refreshing);
        ui.set_status(if self.refreshing {
            "正在更新应用…".into()
        } else if self.executing {
            "正在打开…".into()
        } else if !self.resident.shortcut_active() {
            if self.page == Page::Settings {
                "请在「快捷键与指令」中更换呼出键".into()
            } else {
                format!("快捷键不可用，按 {} 更换", self.v2.keys[0]).into()
            }
        } else if self.problem.is_empty() {
            self.directory_problem.as_str().into()
        } else {
            self.problem.as_str().into()
        });
        if self.page == Page::Settings {
            ui.set_heading("设置".into());
            self.settings_rows(ui);
            if !preserve {
                ui.set_selected(-1);
            }
            return;
        }
        if !preserve {
            self.lost_selection = false;
        }
        let keep = preserve
            .then(|| ui.get_rows().row_data(ui.get_selected() as usize))
            .flatten();
        let mut rows = if home {
            self.grid(ui)
        } else if let Some(matches) = matches {
            matches
                .into_iter()
                .enumerate()
                .map(|(slot, (i, _))| self.row(&self.apps.entries()[i].id, slot))
                .collect()
        } else {
            self.list(q.trim())
        };
        distinguish(&mut rows, &self.apps);
        highlight(&mut rows, &q, self.prefs.search.pinyin);
        for i in 0..rows.len() {
            if !rows[i].folder {
                continue;
            }
            let peers = rows
                .iter()
                .filter(|r| r.id != rows[i].id && r.label == rows[i].label)
                .map(|r| Path::new(r.location.as_str()));
            let path = Path::new(rows[i].location.as_str());
            let hint = if home {
                folder_hint(path, peers)
            } else {
                path.display().to_string()
            };
            rows[i].hint = hint.into();
        }
        ui.set_heading(if home {
            "全部应用".into()
        } else if self.page == Page::AddFavorite {
            format!("添加收藏  ·  {}", rows.len()).into()
        } else if self.page == Page::Favorites {
            format!("我的收藏  ·  {}", rows.len()).into()
        } else if q.trim().is_empty() {
            format!("全部应用  ·  {}", rows.len()).into()
        } else {
            format!("应用  ·  {}", rows.len()).into()
        });
        ui.set_empty(
            if self.refreshing {
                "正在读取应用目录…"
            } else if self.page == Page::AddFavorite && q.is_empty() {
                "没有可添加的应用"
            } else if self.page == Page::Favorites && q.is_empty() {
                "还没有收藏，点「添加」选择应用或文件夹"
            } else {
                "没有匹配的应用"
            }
            .into(),
        );
        if !self.menu_target.is_empty() && !rows.iter().any(|r| r.id.as_str() == self.menu_target) {
            self.dismiss(ui);
        }
        let had_target = keep.is_some();
        let index = match keep {
            Some(prev) => rows
                .iter()
                .position(|r| r.id == prev.id && r.slot == prev.slot)
                .or_else(|| rows.iter().position(|r| r.id == prev.id))
                .map_or(-1, |i| i as i32),
            None if self.lost_selection || rows.is_empty() => -1,
            None => 0,
        };
        if had_target {
            self.lost_selection = index < 0;
        }
        if !preserve {
            ui.set_scroll(0.);
        }
        let moved = ui.get_selected() >= 0 && index != ui.get_selected();
        ui.set_rows(ModelRc::new(VecModel::from(rows)));
        ui.set_selected(index);
        if preserve && moved && index >= 0 {
            self.reveal_selection(ui, index);
        }
        self.update_icons(ui);
    }
    pub fn navigate(&mut self, ui: &App, delta: i32) {
        let old = ui.get_selected();
        let n = ui.get_rows().row_count() as i32;
        if n == 0 {
            return;
        }
        let columns = ui.get_result_columns();
        let next = if old < 0 {
            if delta < 0 { n - 1 } else { 0 }
        } else if ui.get_home() && delta.abs() == columns {
            let rows = ui.get_rows();
            let Some(prev) = rows.row_data(old as usize) else {
                return;
            };
            rows.iter()
                .position(|r| (r.slot - prev.slot).abs() == columns)
                .map_or(old, |i| i as i32)
        } else if ui.get_app_grid() && delta.abs() == columns {
            // Wrap inside this column, skipping absent cells in the final row.
            let column = old % columns;
            let rows = 1 + (n - 1 - column) / columns;
            (old / columns + delta.signum()).rem_euclid(rows) * columns + column
        } else {
            (old + delta).rem_euclid(n)
        };
        self.highlight(ui, next);
    }

    pub(super) fn page_results(&mut self, ui: &App, down: bool) {
        let count = ui.get_rows().row_count() as i32;
        if count == 0 {
            return;
        }
        let stride = ui.get_result_stride();
        let columns = ui.get_result_columns();
        let visible = (crate::platform::window::target_height(ui) - ui.get_reserved()).max(stride);
        // A page has no trailing gap. V2 fits four 76px rows in 334px.
        let step = if ui.get_app_grid() {
            ((visible - 2. * ui.get_result_top() + stride - ui.get_result_height()) / stride)
                .floor()
                .max(1.) as i32
        } else {
            (visible / stride).floor() as i32
        };
        // If the pointer scrolled past the selection, start in the visible
        // rows. Preserve the column unless the last row ends before it.
        let first = ((-ui.get_scroll() - ui.get_result_top()) / stride)
            .round()
            .max(0.) as i32;
        let last = (first + step - 1).min((count - 1) / columns);
        let selected = ui.get_selected().max(0);
        let current = (selected / columns).clamp(first.min(last), last);
        let delta = if down { step } else { -step };
        let next = ((current + delta) * columns + selected % columns).clamp(0, count - 1);
        self.restore_scroll(ui, ui.get_scroll() - delta as f32 * stride);
        self.highlight(ui, next);
    }

    pub(super) fn hover_result(&mut self, ui: &App, next: i32) {
        if next < 0
            || next as usize >= ui.get_rows().row_count()
            || ui.get_composing()
            || !ui.get_menu().is_empty()
            || self.files.preview.is_some()
            || !matches!(
                self.page,
                Page::Home | Page::All | Page::Files | Page::AddFavorite
            )
        {
            return;
        }
        // Do not scroll a partially visible row away from the pointer.
        self.cancel_probe();
        ui.set_tool_focus(-1);
        ui.set_keyboard_selection(false);
        self.lost_selection = false;
        ui.set_selected(next);
        if ui.get_file_mode() {
            self.files.select(next);
        }
    }
    fn highlight(&mut self, ui: &App, next: i32) {
        self.cancel_probe();
        self.choosing_result =
            !ui.get_query().is_empty() && matches!(self.page, Page::Home | Page::Files | Page::All);
        self.lost_selection = false;
        ui.set_keyboard_selection((ui.get_selected() - next).abs() <= 4);
        ui.set_selected(next);
        if ui.get_file_mode() {
            self.sync_preview(ui);
        }
        self.reveal_selection(ui, next);
    }
    // The reader may have scrolled well past the keyboard selection.
    // Clamp against the next viewport, not the still-visible settings HWND.
    pub(super) fn restore_scroll(&self, ui: &App, scroll: f32) {
        let visible = (crate::platform::window::target_height(ui) - ui.get_reserved()).max(0.);
        ui.set_scroll(scroll.clamp((visible - ui.get_total()).min(0.), 0.));
    }
    pub fn reveal_selection(&self, ui: &App, next: i32) {
        let columns = ui.get_result_columns();
        let (top, height) = if ui.get_home() {
            let slot = ui.get_rows().row_data(next as usize).unwrap().slot;
            (
                ui.get_home_top() + (slot / columns) as f32 * ui.get_home_stride(),
                ui.get_home_height(),
            )
        } else {
            // Keep the first and last rows clear of the window outline.
            let top = (next / columns) as f32 * ui.get_result_stride();
            (
                top,
                ui.get_result_height() + ui.get_result_top() + ui.get_result_bottom(),
            )
        };
        let visible = (crate::platform::window::target_height(ui) - ui.get_reserved()).max(0.);
        if ui.get_total() <= visible + 0.5 {
            ui.set_scroll(0.);
        } else if top + ui.get_scroll() < 0. {
            ui.set_scroll(-top)
        } else if top + height + ui.get_scroll() > visible {
            ui.set_scroll((visible - top - height).min(0.))
        }
    }
}
fn folder_hint<'a>(path: &Path, peers: impl Iterator<Item = &'a Path>) -> String {
    let Some(parent) = path.parent() else {
        return String::new();
    };
    let mut depth = 0;
    for peer in peers {
        let common = parent
            .components()
            .rev()
            .zip(peer.parent().unwrap_or(peer).components().rev())
            .take_while(|(a, b)| a == b)
            .count();
        depth = depth.max(common + 1);
    }
    parent
        .components()
        .skip(parent.components().count().saturating_sub(depth))
        .collect::<std::path::PathBuf>()
        .display()
        .to_string()
}
// A repeated identity (recent + favorite) is not a name conflict. Group only
// currently visible identities, so filtering a duplicate restores one line.
fn distinguish(rows: &mut [Entry], apps: &Catalog) {
    let mut names = HashMap::with_capacity(rows.len());
    for (i, row) in rows.iter().enumerate().filter(|(_, r)| !r.id.is_empty()) {
        let (first, duplicates) = names
            .entry(row.label.to_lowercase())
            .or_insert((i, Vec::new()));
        if *first != i {
            duplicates.push(i);
        }
    }
    for (first, mut duplicates) in names.into_values() {
        if duplicates.iter().all(|&i| rows[i].id == rows[first].id) {
            continue;
        }
        duplicates.push(first);
        for &i in &duplicates {
            let Some(app) = apps.get(&rows[i].id) else {
                continue;
            };
            let others = duplicates
                .iter()
                .filter_map(|&j| apps.get(&rows[j].id))
                .filter(|other| other.id != app.id);
            rows[i].hint = origin(app, others).into();
        }
    }
}

fn origin<'a>(a: &AppEntry, others: impl Iterator<Item = &'a AppEntry>) -> String {
    let mut peers = others.filter(|other| other.kind == a.kind).peekable();
    match a.kind {
        #[cfg(target_os = "macos")]
        AppKind::Bundle => {
            let path = Path::new(&a.source);
            // Two bundles in one folder may share a localized display name.
            // Show the name on disk instead of repeating the same directory.
            if peers.any(|b| Path::new(&b.source).parent() == path.parent()) {
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            } else {
                path.parent()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default()
            }
        }
        AppKind::Packaged => {
            if peers.peek().is_none() {
                return "Windows 应用".into();
            }
            // Put the distinguishing part before the publisher or common prefix
            // so it also fits in a six-column tile.
            let name = a.source.split('_').next().unwrap_or(&a.source);
            let short = name.rsplit('.').next().unwrap_or(name);
            let app = a.source.rsplit('!').next().unwrap_or(&a.source);
            let mut same_tail = false;
            let mut same_name = false;
            for other in peers {
                let peer = other.source.split('_').next().unwrap_or(&other.source);
                same_tail |= peer.rsplit('.').next() == Some(short);
                same_name |= peer == name;
                if peer == name && other.source.rsplit('!').next() == Some(app) {
                    return a
                        .source
                        .split_once('_')
                        .map_or(a.source.as_str(), |(_, suffix)| suffix)
                        .to_owned();
                }
            }
            if same_name {
                format!("{app} · {name}")
            } else if same_tail {
                name.into()
            } else {
                short.into()
            }
        }
        AppKind::Shortcut => {
            let personal = |app: &AppEntry| app.id.starts_with("shortcut:user:");
            let scope = if personal(a) { "个人" } else { "公共" };
            let mut depth = 1;
            let parent = Path::new(&a.source).parent().unwrap_or(Path::new(""));
            for b in peers.filter(|b| personal(b) == personal(a)) {
                let other = Path::new(&b.source).parent().unwrap_or(Path::new(""));
                if parent == other {
                    return Path::new(&a.source)
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                }
                let shared = parent
                    .iter()
                    .rev()
                    .zip(other.iter().rev())
                    .take_while(|(x, y)| x == y)
                    .count();
                depth = depth.max(shared + 1);
            }
            let suffix = parent
                .iter()
                .rev()
                .take(depth)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<std::path::PathBuf>();
            if suffix.as_os_str().is_empty() {
                scope.into()
            } else {
                format!("{scope} · {}", suffix.display())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlight_preserves_file_extension_and_the_full_action_target() {
        let label = "研究中心二期工程_实验室设备_采购合同_终稿.PDF";
        for (query, matched, ext) in [
            ("", "", ".PDF"),
            ("cght", "采购合同", ".PDF"),
            ("caigouhetong.pdf", "采购合同", ".PDF"),
            (".pdf", ".PDF", ""),
            ("项目/设备", "设备", ".PDF"),
            ("项目 合同 .pdf", "合同", ".PDF"),
        ] {
            let mut rows = [Entry {
                file: true,
                id: "immutable".into(),
                label: label.into(),
                hint: "工作/项目".into(),
                ..Default::default()
            }];
            highlight(&mut rows, query, true);
            let row = &rows[0];
            assert_eq!(row.id, "immutable");
            assert_eq!(row.label, label);
            assert_eq!(row.match_text, matched);
            assert_eq!(row.extension, ext);
            assert_eq!(
                format!(
                    "{}{}{}{}",
                    row.before_match, row.match_text, row.after_match, row.extension
                ),
                label
            );
        }
    }
    fn shortcut(id: &str, source: &str) -> AppEntry {
        AppEntry {
            id: id.into(),
            kind: AppKind::Shortcut,
            name: "工具".into(),
            source: source.into(),
        }
    }
    fn item(id: &str) -> Entry {
        Entry {
            id: id.into(),
            label: "工具".into(),
            ..Default::default()
        }
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn equally_named_bundles_in_one_folder_show_their_file_names() {
        let bundle = |name: &str| AppEntry {
            kind: AppKind::Bundle,
            ..shortcut(name, &format!("/Applications/{name}.app"))
        };
        let catalog = Catalog::new(vec![bundle("Tool"), bundle("Tool Pro")]);
        let mut rows = [item("Tool"), item("Tool Pro")];
        distinguish(&mut rows, &catalog);
        assert_eq!(rows[0].hint, "Tool.app");
        assert_eq!(rows[1].hint, "Tool Pro.app");
    }

    #[test]
    fn only_distinct_app_identities_show_origin() {
        let a = "shortcut:user:a";
        let b = "shortcut:user:b";
        let c = "shortcut:common:c";
        let catalog = Catalog::new(vec![
            shortcut(a, "menu/甲/常用/工具.lnk"),
            shortcut(b, "menu/乙/常用/工具.lnk"),
            shortcut(c, "common/常用/工具.lnk"),
        ]);
        let mut repeated = [item(a), item(a)];
        distinguish(&mut repeated, &catalog);
        assert!(repeated.iter().all(|row| row.hint.is_empty()));
        let mut mixed = [item(a), item(a), item(b), item(c)];
        distinguish(&mut mixed, &catalog);
        assert_eq!(mixed[0].hint, mixed[1].hint);
        assert!(mixed[0].hint.contains("甲"));
        assert!(mixed[2].hint.contains("乙"));
        assert!(mixed[3].hint.starts_with("公共"));
        assert!(!mixed[0].hint.contains("menu"));
    }
    #[test]
    fn package_hint_starts_with_distinct_application_not_publisher() {
        let package = |source: &str| AppEntry {
            kind: AppKind::Packaged,
            ..shortcut(source, source)
        };
        let a = package("Vendor.Application_123456789abcd!One");
        let b = package("Vendor.Application_123456789abcd!Two");
        let c = package("Vendor.Other_123456789abcd!One");
        assert!(origin(&a, [&b, &c].into_iter()).starts_with("One"));
        assert!(origin(&b, [&a, &c].into_iter()).starts_with("Two"));
        assert_eq!(origin(&c, [&a, &b].into_iter()), "Other");
        assert_eq!(origin(&c, std::iter::empty()), "Windows 应用");
    }
}
