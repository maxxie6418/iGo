//! A single native preferences window. Keep the launcher's return point in
//! navigation, and share validation, persistence and credential handling.
use super::{Page, State, options::toggle, settings_detail::Draft};
use crate::{
    App, OptionRow, Palette, PreferenceGroup, PreferencesWindow, Volume, platform::window,
    storage::FilePreferences,
};
use slint::{
    Color, ComponentHandle, Model, ModelRc, Timer, TimerMode, VecModel,
    winit_030::WinitWindowAccessor,
};
use std::{cell::RefCell, rc::Weak, time::Duration};

#[derive(Default)]
pub(super) struct Workspace {
    pub owner: Weak<RefCell<State>>,
    window: Option<PreferencesWindow>,
    range: Option<FilePreferences>,
    poll: Timer,
    return_visible: bool,
    fallback: bool,
    last_progress: RefCell<Option<crate::files::Progress>>,
}

impl Workspace {
    pub fn active(&self) -> bool {
        self.window.is_some()
    }
    pub fn embedded(&self) -> bool {
        self.fallback
    }
    pub fn host<'a>(&'a self, ui: &'a App) -> &'a slint::Window {
        self.window
            .as_ref()
            .map_or_else(|| ui.window(), |w| w.window())
    }
}

fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}
fn focus(w: &PreferencesWindow) {
    w.window().set_minimized(false);
    w.window().with_winit_window(|native| native.focus_window());
}

fn centered(
    [left, top, right, bottom]: [i32; 4],
    width: i32,
    height: i32,
) -> slint::PhysicalPosition {
    slint::PhysicalPosition::new(
        left + (right - left - width).max(0) / 2,
        top + (bottom - top - height).max(0) / 2,
    )
}

// Seed the monitor before showing, then account for the native title bar and
// actual monitor scale once. Subsequent user moves and resizes stay untouched.
fn place_workspace(w: &PreferencesWindow, owner: &slint::Window) {
    use slint::winit_030::{EventResult, winit::event::WindowEvent};
    let area = window::desk_area(owner);
    let scale = owner.scale_factor();
    let host = w.window();
    host.set_position(centered(
        area,
        (w.get_initial_width() * scale).round() as i32,
        (w.get_initial_height() * scale).round() as i32,
    ));
    let placed = std::cell::Cell::new(false);
    #[cfg(windows)]
    let icons = window::WindowIcons::default();
    host.on_winit_window_event(move |window, event| {
        #[cfg(windows)]
        icons.sync(window, event);
        if matches!(event, WindowEvent::RedrawRequested) && !placed.replace(true) {
            window.with_winit_window(|native| {
                let size = native.outer_size();
                let pos = centered(area, size.width as i32, size.height as i32);
                native.set_outer_position(slint::winit_030::winit::dpi::PhysicalPosition::new(
                    pos.x, pos.y,
                ));
            });
        }
        EventResult::Propagate
    });
}

impl State {
    pub(super) fn open_workspace(&mut self, ui: &App, page: i32) {
        if let Some(w) = &self.workspace.window {
            focus(w);
            return;
        }
        let Ok(w) = PreferencesWindow::new() else {
            self.workspace.fallback = true;
            self.command(ui, "settings");
            self.toast(ui, "无法打开独立窗口，已切换到内嵌设置");
            return;
        };
        let binding = || {
            let owner = self.workspace.owner.clone();
            let app = ui.as_weak();
            move || Some((owner.upgrade()?, app.upgrade()?))
        };
        let handles = binding();
        w.on_action(move |key| {
            if let Some((owner, ui)) = handles()
                && let Ok(mut s) = owner.try_borrow_mut()
            {
                s.workspace_action(&ui, &key);
            }
        });
        let handles = binding();
        w.on_pick_service(move |i| {
            if let Some((owner, ui)) = handles()
                && let Ok(s) = owner.try_borrow()
            {
                s.pick_service(&ui, i);
                s.sync_editor(&ui);
            }
        });
        let handles = binding();
        w.on_save_service(move |url, name, key, remove| {
            if let Some((owner, ui)) = handles()
                && let Ok(mut s) = owner.try_borrow_mut()
            {
                s.save_service(&ui, &url, &name, &key, remove);
                s.sync_workspace(&ui);
            }
        });
        let handles = binding();
        w.on_capture(move |ch, ctrl, shift, alt| {
            if let Some((owner, ui)) = handles()
                && let Some(c) = ch.chars().next()
                && let Ok(mut s) = owner.try_borrow_mut()
            {
                s.capture_binding(&ui, c, ctrl, shift, alt);
                s.sync_workspace(&ui);
            }
        });
        let handles = binding();
        w.window().on_close_requested(move || {
            if let Some((owner, ui)) = handles()
                && let Ok(mut s) = owner.try_borrow_mut()
            {
                s.close_workspace(&ui, false);
            }
            slint::CloseRequestResponse::KeepWindowShown
        });
        let handles = binding();
        self.workspace.return_visible = ui.window().is_visible();
        if !self.workspace.return_visible {
            self.show(ui);
        }
        self.cancel_blur();
        self.workspace.window = Some(w.clone_strong());
        self.change(ui, Page::Settings);
        w.set_page(page);
        w.set_version(concat!("v", env!("CARGO_PKG_VERSION")).into());
        self.sync_workspace(ui);
        place_workspace(&w, ui.window());
        if w.show().is_err() || ui.hide().is_err() {
            self.workspace.window = None;
            let _ = w.hide();
            self.toast(ui, "独立窗口不可用，已切换到内嵌设置");
            return;
        }
        self.workspace
            .poll
            .start(TimerMode::Repeated, Duration::from_millis(400), move || {
                if let Some((owner, ui)) = handles()
                    && let Ok(s) = owner.try_borrow()
                    && let Some(w) = &s.workspace.window
                {
                    w.set_notice(ui.get_notice());
                    if w.get_show_index() {
                        s.sync_progress(w);
                    }
                }
            });
        focus(&w);
    }

    pub(super) fn close_workspace(&mut self, ui: &App, bring_back: bool) {
        let Some(w) = self.workspace.window.take() else {
            return;
        };
        self.workspace.poll.stop();
        self.workspace.last_progress.take();
        self.workspace.range = None;
        let _ = w.hide();
        self.discard_detail(ui);
        self.close_service(ui);
        ui.set_binding_title("".into());
        ui.set_notice("".into());
        if self.reveal_launcher(ui, false).is_err() {
            return;
        }
        self.back(ui);
        Self::finish_reveal(ui);
        self.bind_layout(ui);
        window::resize(ui, ui.get_desired(), true);
        self.resident.watch_activation(ui);
        if self.workspace.return_visible || bring_back {
            window::focus(ui);
        } else {
            self.hide(ui);
        }
    }

    pub(super) fn toggle_auto_index(&mut self, ui: &App) {
        let enabled = !self.prefs.files.auto_index;
        self.prefs.files.auto_index = enabled;
        ui.set_auto_index(enabled);
        if let Some(range) = &mut self.workspace.range {
            range.auto_index = enabled;
        }
        if let Some(Draft::Files { files, .. }) = &mut self.detail {
            files.auto_index = enabled;
        }
        self.persist();
        // Keep verified targets intact when changing the policy during a search.
        let searching = ui.window().is_visible()
            && !ui.get_blank()
            && (ui.get_file_mode() || self.intent.comparing.is_some());
        if !enabled && !searching {
            self.files.stop();
        } else if let Some(worker) = &self.files.worker {
            worker.set_auto_index(enabled);
        } else if enabled {
            self.index_command("auto");
        }
        self.sync_workspace(ui);
    }

    pub(super) fn workspace_action(&mut self, ui: &App, key: &str) {
        let Some(w) = self
            .workspace
            .window
            .as_ref()
            .map(ComponentHandle::clone_strong)
        else {
            return;
        };
        if let Some(i) = key
            .strip_prefix("@page")
            .and_then(|s| s.parse::<i32>().ok())
        {
            w.set_page(i);
            w.set_query("".into());
            w.invoke_reset_page();
        } else if let Some(i) = key
            .strip_prefix("@focus")
            .or_else(|| key.strip_prefix("@select"))
            .and_then(|s| s.parse::<i32>().ok())
        {
            for g in w.get_groups().iter() {
                if i >= g.first
                    && let Some(row) = g.rows.row_data((i - g.first) as usize)
                {
                    if key.starts_with("@select") {
                        self.workspace_action(ui, &row.id);
                    } else {
                        w.invoke_reveal(g.offset + 30 + (i - g.first) / g.columns * g.step);
                    }
                    break;
                }
            }
            return;
        } else if let Some(op) = key.strip_prefix("@binding") {
            self.binding_action(ui, op);
        } else if let Some((kind, action)) = key.split_once('/') {
            self.edit_inline(ui, kind, action);
        } else {
            match key {
                "@filter" => {}
                "@prev" | "@next" => {
                    w.set_page((w.get_page() + if key == "@prev" { 7 } else { 1 }) % 8);
                    w.set_query("".into());
                    w.invoke_reset_page();
                }
                "@close" if !ui.get_connection().is_empty() => self.close_service(ui),
                "@close" if !w.get_query().is_empty() => {
                    w.set_query("".into());
                    w.invoke_reset_page();
                }
                "@close" => {
                    self.close_workspace(ui, false);
                    return;
                }
                "@edit" => {
                    ui.set_config_error("".into());
                    w.set_config_error("".into());
                    return;
                }
                "@prompt" => {
                    ui.set_prompt_text(w.get_prompt_text());
                    self.save_prompt(ui);
                }
                "@cancel" => self.close_service(ui),
                "@discard" => self.workspace.range = None,
                "@apply" => {
                    if let Some(files) = self.workspace.range.take() {
                        self.files.stop();
                        self.prefs.files = files;
                        self.persist();
                        self.index_command("auto");
                    }
                }
                "@index" => {
                    let action = if self
                        .index_progress()
                        .is_some_and(|p| p.paused || !p.ready || p.roots.iter().any(|r| r.scanning))
                    {
                        "pause"
                    } else {
                        "refresh"
                    };
                    self.index_command(action);
                }
                #[cfg(windows)]
                "index-engine" if crate::platform::files::service_preview() => {
                    use crate::storage::IndexEngine::*;
                    self.prefs.files.engine = match self.prefs.files.engine {
                        Auto => Standard,
                        Standard => Fast,
                        Fast => Auto,
                    };
                    self.files.stop();
                    self.persist();
                    self.index_command("auto");
                }
                #[cfg(windows)]
                "index-install" | "index-remove" if crate::platform::files::service_preview() => {
                    crate::platform::files::manage_service(key == "index-remove");
                }
                "auto-index" => return self.toggle_auto_index(ui),
                _ => {
                    if key == "login" {
                        self.category = 0;
                        self.settings_rows(ui);
                    }
                    self.option(ui, key);
                    if key == "page-files" {
                        self.index_command("auto");
                    }
                }
            }
        }
        if let Some(range) = &mut self.workspace.range {
            range.engine = self.prefs.files.engine;
            range.auto_index = self.prefs.files.auto_index;
            range.enabled = self.prefs.files.enabled;
        }
        self.sync_workspace(ui);
    }

    fn edit_inline(&mut self, ui: &App, kind: &str, action: &str) {
        self.open_detail(ui, kind);
        let range =
            kind == "files" && !matches!(action, "files" | "paths" | "preview" | "file-rows");
        if range
            && let Some(value) = self.workspace.range.take()
            && let Some(Draft::Files { files, .. }) = &mut self.detail
        {
            *files = value;
            self.detail_rows(ui, true);
        }
        self.detail_action(ui, action);
        if range {
            if let Some(Draft::Files { files, .. }) = &self.detail
                && *files != self.prefs.files
            {
                self.workspace.range = Some(files.clone());
            }
        } else if ui.get_detail_error().is_empty() {
            self.detail_action(ui, "save");
            if action == "files" {
                self.index_command("auto");
            }
        }
        if !ui.get_detail_error().is_empty() {
            self.toast(ui, &ui.get_detail_error());
        }
        self.discard_detail(ui);
    }

    fn sync_editor(&self, ui: &App) {
        let Some(w) = &self.workspace.window else {
            return;
        };
        w.set_notice(ui.get_notice());
        w.set_binding_value(ui.get_binding_value());
        w.set_binding_error(ui.get_binding_error());
        w.set_binding_id(ui.get_binding_id());
        w.set_binding_title(ui.get_binding_title());
        w.set_services(ui.get_services());
        w.set_service(ui.get_service());
        w.set_saved_key(ui.get_saved_key());
        w.set_needs_key(ui.get_needs_key());
        w.set_service_verified(ui.get_service_verified());
        w.set_active_model(ui.get_active_model());
        w.set_url(ui.get_url());
        w.set_model_name(ui.get_model_name());
        w.set_config_error(ui.get_config_error());
        w.set_default_prompt(ui.get_default_prompt());
        if w.get_connection() != ui.get_connection() {
            w.set_prompt_text(ui.get_prompt_text());
        }
        w.set_connection(ui.get_connection());
    }
    pub(super) fn sync_async_settings(&self, ui: &App) {
        if let Some(w) = &self.workspace.window
            && (matches!(w.get_page(), 0 | 3) || !w.get_query().is_empty())
            && ui.get_connection().is_empty()
            && ui.get_binding_title().is_empty()
        {
            self.sync_workspace(ui);
        }
    }
    fn sync_workspace(&self, ui: &App) {
        let Some(w) = &self.workspace.window else {
            return;
        };
        w.global::<Palette>().set_dark(self.prefs.dark);
        self.sync_editor(ui);
        let query = w.get_query().trim().to_lowercase();
        let page = w.get_page();
        let show = |i| i == page || !query.is_empty();
        w.set_listed(self.panel.files);
        w.set_show_index(page == 4 && query.is_empty());
        w.set_dirty(self.workspace.range.is_some());
        if w.get_show_index() {
            self.sync_progress(w);
        }
        let mut groups = Vec::new();
        let mut offset = 0;
        let mut first = 0;
        let mut group = |title: &str, columns: i32, mut rows: Vec<OptionRow>| {
            if !query.is_empty() {
                rows.retain(|r| {
                    let synonyms = match r.id.as_str() {
                        "search-strategy" => "绝对模式 智能模式",
                        "auto-index" => "开机 预热 后台 自动建立",
                        "login" => "自启 开机",
                        "files/all-local" => "全盘 搜索范围",
                        "files/paths" => "路径",
                        "cloud-config" => "微软 谷歌 百度 翻译连接",
                        "model-config" => "密钥 AI",
                        "check-update" => "版本 升级",
                        _ => "",
                    };
                    [
                        title,
                        r.label.as_str(),
                        r.path.as_str(),
                        r.value.as_str(),
                        synonyms,
                    ]
                    .iter()
                    .any(|s| s.to_lowercase().contains(&query))
                });
            }
            if rows.is_empty() {
                return;
            }
            let columns = columns.min(rows.len() as i32);
            let step = if rows.iter().any(|r| !r.path.is_empty()) {
                60
            } else if columns > 1 {
                56
            } else {
                46
            };
            let n = rows.len() as i32;
            groups.push(PreferenceGroup {
                title: title.into(),
                columns,
                rows: model(rows),
                offset,
                step,
                first,
            });
            offset += 40 + step * ((n + columns - 1) / columns);
            first += n;
        };
        let detail = |kind: &str| {
            let Some((_, mut draft)) = self.draft_for(ui, kind) else {
                return vec![];
            };
            if let Draft::Files { files, .. } = &mut draft
                && let Some(range) = &self.workspace.range
            {
                *files = range.clone();
            }
            self.draft_rows(&draft)
                .into_iter()
                .map(|mut r| {
                    r.id = format!("{kind}/{}", r.id).into();
                    r
                })
                .collect::<Vec<_>>()
        };
        let modes = self.options_for(3, "");
        let mode = |id: &str| {
            modes
                .iter()
                .filter(|r| r.id == id)
                .cloned()
                .map(|mut r| {
                    if r.id.starts_with("page-") {
                        r.label = format!("在模式栏显示{}", r.label).into();
                    }
                    r
                })
                .collect::<Vec<_>>()
        };
        if self.writes.pending_retry() {
            group("保存", 1, mode("retry-save"));
        }
        if show(0) {
            let (strategy, rest): (Vec<_>, Vec<_>) = self
                .options_for(0, "")
                .into_iter()
                .filter(|r| r.id != "retry-save")
                .partition(|r| r.id == "search-strategy");
            let (start, about) = rest.into_iter().partition(|r| {
                matches!(
                    r.id.as_str(),
                    "login" | "hide-on-blur" | "quick-restore" | "show-dock" | "show-menu-bar"
                )
            });
            group("启动与窗口", 1, start);
            group("搜索策略", 1, strategy);
            group("关于 iGo", 1, about);
        }
        if show(1) {
            group(
                "窗口外观",
                1,
                self.options_for(1, "")
                    .into_iter()
                    .filter(|r| {
                        !matches!(r.id.as_str(), "retry-save" | "detail-layout" | "pin-style")
                    })
                    .collect(),
            );
            group("主窗口 · 栏位布局", 3, detail("layout"));
        }
        if show(2) {
            let (keys, prefix) = self
                .shortcut_settings()
                .into_iter()
                .partition(|r| r.id[4..].parse::<usize>().unwrap_or(0) < 8);
            group("快捷键", 1, keys);
            group("输入前缀", 2, prefix);
        }
        if show(3) {
            let mut apps = mode("page-apps");
            apps.extend(detail("apps"));
            group("应用搜索", 1, apps);
            group("网页搜索 · 默认引擎", 2, detail("engine"));
        }
        if show(4) {
            if !query.is_empty() {
                group("文件搜索", 1, mode("page-files"));
            }
            let f = &self.prefs.files;
            let mut service = toggle("files/files", "文件搜索服务", f.enabled);
            service.path = "停用后停止索引和查询".into();
            let mut auto = toggle("auto-index", "自动索引", f.auto_index);
            auto.path = if !self.panel.files || !f.enabled {
                "启用文件模式和服务后生效"
            } else if f.auto_index && f.all_local {
                "启动先用缓存，接电空闲 5 分钟且磁盘不忙时逐盘补查"
            } else if f.auto_index {
                "启动后后台恢复索引，空闲时加速"
            } else {
                "进入文件搜索时更新，也可手动更新"
            }
            .into();
            group("索引", 2, vec![service, auto]);
            #[cfg(windows)]
            if crate::platform::files::service_preview() {
                use super::options::choice;
                use crate::storage::IndexEngine::*;
                let installed = igo_indexer::service_pid().is_some();
                let mut engine = choice(
                    "index-engine",
                    "索引引擎",
                    match f.engine {
                        Auto => "自动",
                        Standard => "标准",
                        Fast => "高速",
                    },
                );
                engine.path = if !f.all_local {
                    "自选目录使用标准索引"
                } else if f.engine == Standard {
                    "普通权限扫描所有目录"
                } else if installed {
                    "NTFS 优先高速，其他卷使用标准"
                } else {
                    "高速服务未运行，使用标准索引"
                }
                .into();
                let mut controls = vec![engine];
                if f.engine == Fast || installed {
                    let mut install = choice(
                        "index-install",
                        if installed {
                            "更新高速服务"
                        } else {
                            "安装高速服务"
                        },
                        "",
                    );
                    install.path = "仅 Windows NTFS · 需管理员确认".into();
                    controls.push(install);
                    if installed {
                        controls.push(choice("index-remove", "卸载高速服务", ""));
                    }
                }
                group("全盘扫描方式", 2, controls);
            }
            let (display, mut rows): (Vec<_>, Vec<_>) = detail("files")
                .into_iter()
                .filter(|row| row.id != "files/files")
                .partition(|row| {
                    matches!(
                        row.id.as_str(),
                        "files/file-rows" | "files/paths" | "files/preview"
                    )
                });
            for r in &mut rows {
                if r.id == "files/all-local" {
                    r.path = if cfg!(target_os = "macos") {
                        "本地可浏览磁盘 · 不包括网络盘"
                    } else {
                        "本地固定磁盘 · 不包括网络盘"
                    }
                    .into();
                }
                if r.id == "files/add-excluded" {
                    r.label = format!(
                        "排除目录 · {}",
                        self.workspace.range.as_ref().unwrap_or(f).excluded.len()
                    )
                    .into();
                    r.value = "添加排除目录".into();
                }
            }
            if let Some(i) = rows.iter().position(|r| r.id == "files/add-excluded") {
                let item = rows.remove(i);
                let pos = rows
                    .iter()
                    .position(|r| r.id.starts_with("files/remove-excluded"))
                    .unwrap_or(rows.len());
                rows.insert(pos, item);
            }
            group("搜索范围", 1, rows);
            group("结果显示", 3, display);
        }
        if show(5) {
            let mut translation = mode("page-translation");
            translation.extend(detail("translation"));
            group("翻译方式", 1, translation);
        }
        if show(6) {
            let mut note = mode("page-note");
            note.extend(
                self.options_for(1, "")
                    .into_iter()
                    .filter(|r| r.id == "pin-style"),
            );
            group("便签", 1, note);
            group("媒体", 1, mode("media"));
        }
        if show(7) {
            group(
                "服务连接",
                1,
                self.options_for(4, "")
                    .into_iter()
                    .filter(|r| r.id != "retry-save")
                    .collect(),
            );
            if self.chat_available {
                let mut chat = mode("page-chat");
                chat.extend(detail("chat"));
                group("AI 对话", 1, chat);
            }
        }
        w.set_extent(offset);
        w.set_groups(model(groups));
    }

    fn sync_progress(&self, w: &PreferencesWindow) {
        let progress = self.index_progress();
        let enabled = self.prefs.files.enabled && self.panel.files;
        let live = progress.is_some();
        let p = progress.unwrap_or_default();
        let total: usize = p.roots.iter().map(|r| r.count).sum();
        let busy = live && (!p.ready || p.roots.iter().any(|r| r.scanning));
        let (status, action) = if !enabled {
            ("已停用", "")
        } else if p.paused {
            ("已暂停", "继续扫描")
        } else if busy {
            ("正在更新", "暂停扫描")
        } else if !live {
            (
                if self.prefs.files.auto_index {
                    "等待启动"
                } else {
                    "按需索引"
                },
                "立即更新",
            )
        } else if p.save_failed {
            ("缓存保存失败", "重试")
        } else if p.unresolved || p.roots.iter().any(|r| r.failed) {
            ("部分目录不可用", "重试")
        } else if p.roots.is_empty() {
            ("未选择目录", "重新检查")
        } else if p.roots.iter().any(|r| r.pending_check) {
            ("离线变化待核对", "立即核对")
        } else {
            ("更新完成", "重新扫描")
        };
        w.set_total(
            if live {
                format!("{}  项已收录", number(total))
            } else {
                "文件索引".to_owned()
            }
            .into(),
        );
        w.set_status(if busy && p.scanned > 0 {
            format!("{status} · 已扫描 {}", number(p.scanned as usize)).into()
        } else {
            status.into()
        });
        w.set_operation(action.into());
        // Keep controls stable and avoid regenerating the dot grid on idle polls.
        let mut last = self.workspace.last_progress.borrow_mut();
        if last.as_ref() == Some(&p) {
            return;
        }
        let mut dots = Vec::new();
        let mut volumes = Vec::new();
        let mut sum = 0;
        for (i, r) in p.roots.iter().enumerate() {
            let tint = Color::from_argb_encoded(
                [0xff528fff, 0xff9175ed, 0xff0ab394, 0xffef9741, 0xffe57387][i % 5],
            );
            let state = if r.failed {
                "不可用"
            } else if p.paused {
                "暂停"
            } else if r.scanning {
                "核对中"
            } else if r.pending_check && r.watching {
                "待核对 · 监听中"
            } else if r.incremental && r.watching {
                "增量监听"
            } else if r.watching && cfg!(windows) && self.prefs.files.all_local {
                "标准监听"
            } else if r.watching {
                "监听中"
            } else {
                "监听不可用"
            };
            let skipped = if r.skipped > 0 {
                format!(" · 跳过 {}", number(r.skipped))
            } else {
                String::new()
            };
            volumes.push(Volume {
                name: r
                    .path
                    .file_name()
                    .unwrap_or(r.path.as_os_str())
                    .to_string_lossy()
                    .as_ref()
                    .into(),
                path: r.path.to_string_lossy().as_ref().into(),
                value: format!("{} 项 · {state}{skipped}", number(r.count)).into(),
                tint,
            });
            sum += r.count;
            if let Some(length) = (sum * 84).checked_div(total) {
                dots.resize(length, tint);
            }
        }
        dots.resize(84, Color::from_argb_encoded(0x45879ab1));
        w.set_dots(model(dots));
        w.set_volumes(model(volumes));
        *last = Some(p);
    }
}
fn number(n: usize) -> String {
    let mut v = n.to_string();
    let mut end = v.len();
    while end > 3 {
        end -= 3;
        v.insert(end, ',');
    }
    v
}

#[cfg(test)]
#[allow(dead_code)]
impl super::Controller {
    pub fn fixture_embedded_settings(&self, enabled: bool) {
        self.0.borrow_mut().workspace.fallback = enabled;
    }
    pub fn fixture_workspace(&self) -> PreferencesWindow {
        self.0
            .borrow()
            .workspace
            .window
            .as_ref()
            .unwrap()
            .clone_strong()
    }
    pub fn fixture_index(&self) -> bool {
        self.0.borrow().index_progress().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::centered;
    #[test]
    fn center_outer_frame_in_work_area_including_negative_origins() {
        let p = centered([-1920, 40, 0, 1080], 976, 719);
        assert_eq!((p.x, p.y), (-1448, 200));
        let p = centered([100, 30, 940, 590], 976, 719);
        assert_eq!((p.x, p.y), (100, 30));
    }
}
