//! Transient edits for a single settings sheet. Only the explicitly edited
//! fields are merged on Save; background updates to other state survive.
use super::{
    Page, State,
    options::{choice, toggle},
};
use crate::{
    App, OptionRow, Preview,
    platform::window,
    storage::{Engine, FilePreferences, Provider, Tools},
};
use igo_core::SearchPolicy;
use slint::{ComponentHandle, Model, ModelRc, VecModel, platform::Key};

const ENGINES: [Engine; 4] = [
    Engine::Google,
    Engine::Bing,
    Engine::Baidu,
    Engine::DuckDuckGo,
];
const LAYOUTS: [&str; 3] = ["顶部单栏", "底部单栏", "上下分栏"];

pub(super) enum Draft {
    Layout(usize),
    Engine(Engine),
    Apps {
        policy: SearchPolicy,
        recent: bool,
        numbers: bool,
    },
    Files {
        files: FilePreferences,
        compact: bool,
        paths: bool,
        preview: bool,
    },
    Translation(Tools),
    Chat {
        chat: bool,
        enter_send: bool,
    },
}

fn radio(id: &str, label: &str, checked: bool, current: bool) -> OptionRow {
    OptionRow {
        checked,
        radio: true,
        ..choice(id, label, if current { "当前使用" } else { "" })
    }
}

impl State {
    pub(super) fn open_detail(&mut self, ui: &App, id: &str) {
        if self.page != Page::Settings || self.detail.is_some() || !ui.get_connection().is_empty() {
            return;
        }
        let Some((title, draft)) = self.draft_for(ui, id) else {
            return;
        };
        self.begin_detail(ui, id, title, draft);
    }
    pub(super) fn draft_for(&self, ui: &App, id: &str) -> Option<(&'static str, Draft)> {
        let p = &self.prefs;
        Some(match id {
            "layout" => (
                "栏位布局",
                Draft::Layout(if self.panel.status {
                    2
                } else {
                    usize::from(self.panel.bottom)
                }),
            ),
            "engine" => ("网页搜索引擎", Draft::Engine(self.panel.engine)),
            "apps" => (
                "应用搜索",
                Draft::Apps {
                    policy: p.search.clone(),
                    recent: p.show_recent,
                    numbers: p.numbers,
                },
            ),
            "files" => (
                "文件搜索",
                Draft::Files {
                    files: p.files.clone(),
                    compact: self.v2.compact_files,
                    paths: self.v2.show_paths,
                    preview: ui.global::<Preview>().get_enabled(),
                },
            ),
            "translation" => ("翻译", Draft::Translation(p.tools.clone())),
            "chat" if self.chat_available => (
                "AI 对话",
                Draft::Chat {
                    chat: p.tools.chat,
                    enter_send: p.tools.enter_send,
                },
            ),
            _ => return None,
        })
    }
    fn begin_detail(&mut self, ui: &App, id: &str, title: &str, draft: Draft) {
        let rows = ui.get_options();
        let origin = rows
            .iter()
            .position(|r| r.id == format!("page-{id}") || r.id == format!("detail-{id}"));
        if let Some(i) = origin {
            ui.set_selected(i as i32);
        }
        self.detail = Some(draft);
        ui.set_detail_navigating(false);
        ui.set_detail_title(title.into());
        ui.set_detail_error("".into());
        self.detail_rows(ui, true);
        ui.invoke_activate();
    }
    pub(super) fn update_app_detail(&self, ui: &App) {
        if matches!(self.detail, Some(Draft::Apps { .. })) {
            self.detail_rows(ui, false);
        }
    }
    pub(super) fn detail_rows(&self, ui: &App, first: bool) {
        let Some(draft) = &self.detail else { return };
        let rows = self.draft_rows(draft);
        let index = if first {
            if matches!(draft, Draft::Layout(_) | Draft::Engine(_)) {
                rows.iter().position(|r| r.checked).unwrap_or(0) as i32
            } else {
                0
            }
        } else {
            ui.get_detail_selected().min(rows.len() as i32 - 1)
        };
        ui.set_detail_rows(ModelRc::new(VecModel::from(rows)));
        ui.set_detail_selected(index);
    }
    pub(super) fn draft_rows(&self, draft: &Draft) -> Vec<OptionRow> {
        match draft {
            Draft::Layout(selected) => LAYOUTS
                .iter()
                .enumerate()
                .map(|(i, name)| {
                    radio(
                        &format!("layout-{i}"),
                        name,
                        *selected == i,
                        match i {
                            0 => !self.panel.status && !self.panel.bottom,
                            1 => self.panel.bottom,
                            _ => self.panel.status,
                        },
                    )
                })
                .collect(),
            Draft::Engine(selected) => ENGINES
                .iter()
                .enumerate()
                .map(|(i, e)| {
                    radio(
                        &format!("engine-{i}"),
                        e.label(),
                        selected == e,
                        *e == self.panel.engine,
                    )
                })
                .collect(),
            Draft::Apps {
                policy,
                recent,
                numbers,
            } => vec![
                toggle("pinyin", "拼音搜索", policy.pinyin),
                toggle("recent", "显示最近使用", *recent),
                toggle("numbers", "数字键启动", *numbers),
                toggle("prefer-star", "优先显示收藏", policy.prefer_favorites),
                toggle("prefer-recent", "优先显示最近使用", policy.prefer_recent),
                choice(
                    "refresh",
                    "刷新应用目录",
                    if !self.panel.apps {
                        "模式已关闭"
                    } else if self.refreshing {
                        "更新中"
                    } else {
                        "立即刷新"
                    },
                ),
            ],
            Draft::Files {
                files,
                preview,
                paths,
                compact,
            } => {
                let mut rows = vec![
                    choice(
                        "file-rows",
                        "结果布局",
                        if *compact { "单排" } else { "双排" },
                    ),
                    toggle("paths", "显示所在目录", *paths),
                    toggle("preview", "允许文件预览", *preview),
                    toggle("files", "文件搜索服务", files.enabled),
                    toggle("all-local", "搜索全部本地磁盘", files.all_local),
                ];
                if !files.all_local {
                    for (i, title) in ["桌面", "文档", "下载"].iter().enumerate() {
                        rows.push(toggle(&format!("root-{i}"), title, files.standard[i]));
                    }
                    for (i, path) in files.extra.iter().enumerate() {
                        rows.push(choice(
                            &format!("remove-{i}"),
                            &path.to_string_lossy(),
                            "移出范围",
                        ));
                    }
                    rows.push(choice("add-root", "添加搜索目录", "选择文件夹"));
                }
                for (i, path) in files.excluded.iter().enumerate() {
                    rows.push(choice(
                        &format!("remove-excluded-{i}"),
                        &path.to_string_lossy(),
                        "取消排除",
                    ));
                }
                rows.push(choice("add-excluded", "添加排除目录", "选择文件夹"));
                rows
            }
            Draft::Translation(t) => {
                let mut rows = vec![
                    toggle("local", "本地词典", t.local),
                    toggle("cloud", "云端翻译", t.cloud),
                    toggle("detail", "AI 详译", t.detail),
                ];
                if t.translate() {
                    for (i, p) in std::iter::once(None)
                        .chain(Provider::ALL.into_iter().map(Some))
                        .enumerate()
                    {
                        if p.is_none_or(|p| t.enabled(p)) {
                            rows.push(radio(
                                &format!("provider-{i}"),
                                &format!("默认方式 · {}", p.map_or("沿用上次", Provider::label)),
                                p == t.preferred,
                                p == self.prefs.tools.preferred,
                            ))
                        }
                    }
                }
                rows
            }
            Draft::Chat {
                chat, enter_send, ..
            } => vec![
                toggle(
                    "chat",
                    if self.prefs.tools.chat && self.language.has_conversation() {
                        "对话服务（暂停保留当前会话和草稿）"
                    } else {
                        "对话服务"
                    },
                    *chat,
                ),
                toggle("enter-send", "回车发送", *enter_send),
            ],
        }
    }
    pub(super) fn discard_detail(&mut self, ui: &App) {
        if self.detail.take().is_some() {
            ui.set_detail_title("".into());
            ui.set_detail_error("".into());
            ui.set_detail_rows(ModelRc::default());
        }
    }
    pub(super) fn close_detail(&mut self, ui: &App) {
        self.discard_detail(ui);
        self.settings_rows(ui);
        ui.invoke_activate();
    }
    pub(super) fn detail_action(&mut self, ui: &App, id: &str) {
        if id == "cancel" {
            self.close_detail(ui);
            return;
        }
        if id == "save" {
            self.save_detail(ui);
            return;
        }
        let Some(i) = ui.get_detail_rows().iter().position(|r| r.id == id) else {
            return;
        };
        ui.set_detail_selected(i as i32);
        ui.set_detail_error("".into());
        let Some(draft) = self.detail.as_mut() else {
            return;
        };
        match draft {
            Draft::Layout(layout) => *layout = i,
            Draft::Engine(engine) => *engine = ENGINES[i],
            Draft::Apps {
                policy,
                recent,
                numbers,
            } => match id {
                "pinyin" => policy.pinyin = !policy.pinyin,
                "recent" => *recent = !*recent,
                "numbers" => *numbers = !*numbers,
                "prefer-star" => policy.prefer_favorites = !policy.prefer_favorites,
                "prefer-recent" => policy.prefer_recent = !policy.prefer_recent,
                "refresh" if self.panel.apps => self.refresh(false),
                "refresh" => ui.set_detail_error("请先开启应用搜索".into()),
                _ => return,
            },
            Draft::Files {
                files,
                preview,
                paths,
                compact,
            } => match id {
                "file-rows" => *compact = !*compact,
                "files" => files.enabled = !files.enabled,
                "all-local" => files.all_local = !files.all_local,
                "paths" => *paths = !*paths,
                "preview" => *preview = !*preview,
                "add-root" => {
                    if let Err(e) = Self::choose_root(self.workspace.host(ui), files) {
                        ui.set_detail_error(e.into())
                    }
                }
                "add-excluded" => match window::choose_from(self.workspace.host(ui)) {
                    Ok(Some(path)) if files.excluded.contains(&path) => {
                        ui.set_detail_error("该目录已在排除列表中".into());
                    }
                    Ok(Some(path)) => files.excluded.push(path),
                    Ok(None) => {}
                    Err(e) => ui.set_detail_error(e.into()),
                },
                _ if id.starts_with("root-") => {
                    if let Ok(index) = id[5..].parse::<usize>()
                        && let Some(enabled) = files.standard.get_mut(index)
                    {
                        *enabled = !*enabled;
                    }
                }
                _ if id.starts_with("remove-") => {
                    let (paths, index) = match id.strip_prefix("remove-excluded-") {
                        Some(i) => (&mut files.excluded, i),
                        None => (&mut files.extra, &id[7..]),
                    };
                    if let Ok(index) = index.parse::<usize>()
                        && index < paths.len()
                    {
                        paths.remove(index);
                    }
                }
                _ => return,
            },
            Draft::Translation(t) => {
                match id {
                    "local" => t.local = !t.local,
                    "cloud" => t.cloud = !t.cloud,
                    "detail" => t.detail = !t.detail,
                    _ => {
                        t.preferred = id
                            .strip_prefix("provider-")
                            .and_then(|s| s.parse::<usize>().ok())
                            .and_then(|n| n.checked_sub(1))
                            .and_then(|n| Provider::ALL.get(n).copied())
                    }
                }
                if t.preferred.is_some_and(|p| !t.enabled(p)) {
                    t.preferred = t.initial()
                }
            }
            Draft::Chat { chat, enter_send } => {
                if id == "chat" {
                    *chat = !*chat
                } else {
                    *enter_send = !*enter_send
                }
            }
        }
        self.detail_rows(ui, false);
        if matches!(id, "add-root" | "add-excluded") {
            self.cancel_blur();
            ui.invoke_activate();
        }
    }
    fn save_detail(&mut self, ui: &App) {
        let Some(draft) = self.detail.as_mut() else {
            return;
        };
        let last = match draft {
            Draft::Files { files, .. } if !files.enabled => Some(Page::Files),
            Draft::Translation(t) if !t.translate() => Some(Page::Translation),
            Draft::Chat { chat: false, .. } => Some(Page::Chat),
            _ => None,
        };
        if last.is_some_and(|page| self.enabled(page) && self.mode_pages().count() == 1) {
            ui.set_detail_error("请先启用其他模式".into());
            return;
        }
        let Some(draft) = self.detail.as_mut() else {
            return;
        };
        let panel = matches!(draft, Draft::Layout(_) | Draft::Engine(_));
        match draft {
            Draft::Layout(i) => {
                self.panel.bottom = *i == 1;
                self.panel.status = *i == 2;
            }
            Draft::Engine(e) => self.panel.engine = *e,
            Draft::Apps {
                policy,
                recent,
                numbers,
            } => {
                self.prefs.search = policy.clone();
                self.prefs.show_recent = *recent;
                self.prefs.numbers = *numbers;
            }
            Draft::Files {
                files,
                preview,
                paths,
                compact,
            } => {
                if self.prefs.files != *files {
                    self.files.stop();
                    self.prefs.files = files.clone();
                }
                let changed = self.v2.show_paths != *paths || self.v2.compact_files != *compact;
                self.v2.compact_files = *compact;
                ui.set_compact_files(*compact);
                self.v2.show_paths = *paths;
                ui.set_show_paths(*paths);
                if ui.global::<Preview>().get_enabled() != *preview {
                    ui.global::<Preview>().set_enabled(*preview);
                    self.close_preview(ui);
                    self.persist_preview(ui);
                }
                if changed {
                    self.persist_interaction();
                }
            }
            Draft::Translation(t) => {
                let old = &mut self.prefs.tools;
                old.local = t.local;
                old.cloud = t.cloud;
                old.detail = t.detail;
                old.preferred = t.preferred;
            }
            Draft::Chat { chat, enter_send } => {
                self.prefs.tools.chat = *chat;
                self.prefs.tools.enter_send = *enter_send;
            }
        }
        if panel {
            self.bind_layout(ui);
            self.persist_panel()
        } else {
            self.reconcile_enabled(ui);
            self.persist()
        }
        self.close_detail(ui);
    }
    pub(super) fn detail_key(&mut self, ui: &App, ch: char, shift: bool, repeat: bool) {
        let is = |key: Key| ch == char::from(key);
        let rows = ui.get_detail_rows();
        let n = rows.row_count() as i32;
        let index = ui.get_detail_selected();
        if is(Key::Escape) {
            if !repeat {
                self.close_detail(ui)
            }
        } else if is(Key::Tab)
            || is(Key::UpArrow)
            || is(Key::DownArrow)
            || is(Key::LeftArrow)
            || is(Key::RightArrow)
        {
            if (is(Key::LeftArrow) || is(Key::RightArrow))
                && let Some(row) = rows.row_data(index as usize)
                && row.id == "file-rows"
            {
                ui.set_detail_navigating(true);
                if (row.value == "单排") != is(Key::LeftArrow) {
                    self.detail_action(ui, "file-rows");
                }
                return;
            }
            let step = if shift || is(Key::UpArrow) || is(Key::LeftArrow) {
                -1
            } else {
                1
            };
            let radio = !is(Key::Tab)
                && matches!(self.detail, Some(Draft::Layout(_) | Draft::Engine(_)))
                && index < n;
            let next = (index + step).rem_euclid(if radio { n } else { n + 2 });
            ui.set_detail_navigating(true);
            ui.set_detail_selected(next);
            if radio && let Some(row) = rows.row_data(next as usize) {
                self.detail_action(ui, &row.id)
            }
        } else if !repeat && (is(Key::Return) || ch == ' ') {
            match rows.row_data(index as usize) {
                Some(row) => self.detail_action(ui, &row.id),
                None if index == n => self.close_detail(ui),
                None => self.save_detail(ui),
            }
        }
    }
}
