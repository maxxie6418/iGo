use super::{Page, State};
use crate::{App, OptionRow, Palette, platform::update::Outcome, storage::Tools};
use slint::{ComponentHandle, Model, ModelRc, VecModel, platform::Key};

// Options retain their real row indices. The preceding controls use negative
// indices so a hidden or filtered row can never become an unrelated action.
const UNFOCUSED: i32 = -1;
const BACK: i32 = -2;
const CATEGORY: i32 = -3;
const CATEGORIES: i32 = 5;

#[derive(Default)]
pub(super) enum UpdateCheck {
    #[default]
    Idle,
    Checking,
    Done(Outcome),
}

impl UpdateCheck {
    fn message(&self) -> &'static str {
        match self {
            Self::Idle => concat!("当前 v", env!("CARGO_PKG_VERSION")),
            Self::Checking => "正在检查…",
            Self::Done(Outcome::Empty) => "暂无发布版本",
            Self::Done(Outcome::Current) => "暂无新版本",
            Self::Done(Outcome::Available(_)) => "发现新版本",
            Self::Done(Outcome::Failed) => "检查失败，点击重试",
        }
    }
}

fn next_focus(current: i32, rows: i32, tab: bool, reverse: bool) -> i32 {
    let controls = CATEGORIES + 1;
    let total = controls + rows;
    let position = match current {
        UNFOCUSED if !tab && !reverse && rows > 0 => return 0,
        UNFOCUSED if reverse => 0,
        UNFOCUSED => -1,
        i if i <= BACK => BACK - i,
        i => controls + i,
    };
    let next = (position + if reverse { -1 } else { 1 }).rem_euclid(total);
    if next < controls {
        BACK - next
    } else {
        next - controls
    }
}

pub(super) fn toggle(id: &str, label: &str, checked: bool) -> OptionRow {
    OptionRow {
        id: id.into(),
        label: label.into(),
        checked,
        toggle: true,
        ..Default::default()
    }
}
pub(super) fn choice(id: &str, label: &str, value: &str) -> OptionRow {
    OptionRow {
        id: id.into(),
        label: label.into(),
        value: value.into(),
        ..Default::default()
    }
}

impl State {
    pub(super) fn settings_key(
        &mut self,
        ui: &App,
        ch: char,
        ctrl: bool,
        shift: bool,
        alt: bool,
        repeat: bool,
    ) -> bool {
        let is = |key: Key| ch == char::from(key);
        let selected = ui.get_selected();
        if is(Key::Escape) {
            if !repeat {
                if ui.get_query().is_empty() {
                    self.back(ui);
                } else {
                    self.command(ui, "clear");
                }
            }
        } else if ch == ' '
            && !ctrl
            && !alt
            && selected >= 0
            && let Some(row) = ui.get_options().row_data(selected as usize)
            && row.toggle
        {
            if !repeat {
                self.option(ui, &row.id);
            }
        } else if !ctrl
            && !alt
            && !shift
            && ui.get_query().is_empty()
            && (is(Key::LeftArrow) || is(Key::RightArrow))
        {
            let step = if is(Key::RightArrow) { 1 } else { -1 };
            let index = (self.category + step).rem_euclid(CATEGORIES);
            self.action(ui, "category", &index.to_string());
        } else if is(Key::Tab) || is(Key::UpArrow) || is(Key::DownArrow) || is(Key::Return) {
            if ctrl || alt || (repeat && (is(Key::Return) || is(Key::Tab))) {
                return true;
            }
            let rows = ui.get_options();
            if is(Key::Return) && selected != UNFOCUSED {
                if selected == BACK {
                    self.back(ui);
                } else if selected <= CATEGORY {
                    self.action(ui, "category", &(CATEGORY - selected).to_string());
                } else if let Some(row) = rows.row_data(selected as usize) {
                    if row.toggle && row.detail {
                        self.open_detail(ui, row.id.trim_start_matches("page-"));
                    } else {
                        self.option(ui, &row.id);
                    }
                }
            } else {
                ui.set_selected(next_focus(
                    selected,
                    rows.row_count() as i32,
                    is(Key::Tab),
                    is(Key::UpArrow) || (shift && is(Key::Tab)),
                ));
            }
        } else {
            return false;
        }
        true
    }

    pub fn settings_rows(&self, ui: &App) {
        let p = &self.prefs;
        let q = ui.get_query().trim().to_lowercase();
        let mut rows = vec![];
        if self.writes.pending_retry() {
            rows.push(choice("retry-save", "更改未保存", "重试保存"));
        }
        let sections = [
            "常规",
            "外观与布局",
            "快捷键与指令",
            "模式与工具",
            "服务连接",
        ];
        let include = |i| self.category == i || !q.is_empty();
        let mut push = |category: usize, mut row: OptionRow, keywords: &str| {
            if !q.is_empty() {
                let path = sections[category];
                if ![row.label.as_str(), row.value.as_str(), path, keywords]
                    .iter()
                    .any(|x| x.to_lowercase().contains(&q))
                {
                    return;
                }
                row.path = path.into();
            }
            rows.push(row);
        };
        if include(0) {
            match crate::platform::window::login_enabled() {
                Ok(Some(on)) => push(0, toggle("login", "登录时启动", on), "开机自启"),
                Err(_) => push(
                    0,
                    choice("login", "登录时启动", "读取失败，重试"),
                    "开机自启",
                ),
                Ok(None) => {}
            }
            push(0, toggle("hide-on-blur", "失焦时隐藏", p.hide_on_blur), "");
            push(
                0,
                toggle("quick-restore", "快速恢复", self.quick_restore),
                "",
            );
            #[cfg(target_os = "macos")]
            {
                push(
                    0,
                    toggle("show-dock", "在 Dock 中显示", self.v2.show_dock),
                    "程序坞 图标",
                );
                push(
                    0,
                    toggle("show-menu-bar", "在顶部菜单栏显示", self.v2.show_menu_bar),
                    "状态栏 顶部状态栏 图标",
                );
            }
            push(
                0,
                choice("check-update", "检查更新", self.update.message()),
                "在线检测更新 版本 升级 GitHub",
            );
            if let UpdateCheck::Done(Outcome::Available(release)) = &self.update {
                push(
                    0,
                    choice(
                        "view-release",
                        "查看新版本",
                        &format!("{}  ↗", release.tag()),
                    ),
                    "检查更新 下载 GitHub",
                );
            }
            let quit = if cfg!(target_os = "macos") {
                "⌘ Q"
            } else {
                "Ctrl + Q"
            };
            push(0, choice("quit", "退出 iGo", quit), "");
        }
        let detail = |id: &str, label: &str, value: &str| OptionRow {
            detail: true,
            ..choice(id, label, value)
        };
        if include(1) {
            push(1, toggle("dark", "深色外观", p.dark), "浅色");
            let mut frost = toggle("frost", "磨砂半透明", self.v2.frost);
            if self.v2.frost {
                frost.value = crate::platform::window::frost_unavailable_reason().into();
            }
            push(1, frost, "模糊");
            push(
                1,
                toggle("search-hints", "搜索操作提示", self.v2.search_hints),
                "选择 打开",
            );
            push(
                1,
                detail(
                    "detail-layout",
                    "栏位布局",
                    if self.panel.status {
                        "上下分栏"
                    } else if self.panel.bottom {
                        "底部单栏"
                    } else {
                        "顶部单栏"
                    },
                ),
                "工具栏位置 状态栏 顶部单栏 底部单栏 上下分栏",
            );
            push(1, toggle("icons", "显示应用图标", p.icons), "");
            push(
                1,
                choice(
                    "pin-style",
                    "便签置顶样式",
                    if self.v2.pin_tab {
                        "贴边页签"
                    } else {
                        "磨砂玻璃"
                    },
                ),
                "置顶 图钉 样式",
            );
        }
        if include(2) {
            for row in self.shortcut_settings() {
                push(2, row, "")
            }
        }
        if include(3) {
            for (id, label, checked, keywords, available) in [
                (
                    "apps",
                    "应用搜索",
                    self.panel.apps,
                    "拼音搜索 显示最近使用 数字键启动 优先显示收藏 优先显示最近使用 刷新应用目录",
                    true,
                ),
                (
                    "files",
                    "文件搜索",
                    self.panel.files,
                    "文件搜索服务 文件预览 目录范围 添加搜索目录 桌面 文档 下载",
                    p.files.enabled,
                ),
                (
                    "translation",
                    "翻译",
                    self.panel.translation,
                    "本地词典 云端翻译 AI 详译 默认翻译方式 语言 自动识别 中英互译",
                    p.tools.translate(),
                ),
                (
                    "chat",
                    "AI 对话",
                    self.panel.chat,
                    "对话服务 回车发送",
                    p.tools.chat,
                ),
            ] {
                let mut row = toggle(&format!("page-{id}"), label, checked);
                row.detail = true;
                if !available {
                    row.value = "服务已关闭".into()
                }
                push(3, row, keywords);
            }
            push(3, toggle("page-note", "便签", self.panel.note), "");
            push(3, toggle("media", "媒体控制", p.tools.media), "");
            push(
                3,
                detail("detail-engine", "网页搜索引擎", self.panel.engine.label()),
                "必应 Google 百度 DuckDuckGo",
            );
        }
        if include(4) {
            push(
                4,
                detail("cloud-config", "翻译服务", p.tools.cloud_service.label()),
                "微软 谷歌 百度 翻译连接",
            );
            push(
                4,
                detail(
                    "model-config",
                    "模型连接",
                    if p.tools.model.is_empty() {
                        "未配置"
                    } else {
                        &p.tools.model
                    },
                ),
                "AI 对话 AI 详译",
            );
            for (id, label, chat, keywords) in [
                (
                    "translation-prompt",
                    "AI 详译提示词",
                    false,
                    "AI 翻译提示词 翻译风格",
                ),
                ("chat-prompt", "AI 对话提示词", true, "聊天提示词 回答风格"),
            ] {
                let value = if p.tools.prompt(chat) == Tools::default_prompt(chat) {
                    "默认"
                } else {
                    "自定义"
                };
                push(
                    4,
                    detail(id, label, value),
                    &format!("{keywords} 系统提示词 上下文 prompt"),
                );
            }
        }
        // A toggle can hide several options, or remove itself from the filter.
        // Preserve focus by identity, never by the old position.
        if ui.get_selected() >= 0 {
            let previous = ui.get_options().row_data(ui.get_selected() as usize);
            let selected = previous.and_then(|old| rows.iter().position(|r| r.id == old.id));
            ui.set_selected(selected.map_or(UNFOCUSED, |i| i as i32));
        }
        ui.set_version(env!("CARGO_PKG_VERSION").into());
        ui.set_category(if q.is_empty() { self.category } else { -1 });
        ui.set_options(ModelRc::new(VecModel::from(rows)));
    }
    pub(super) fn reconcile_enabled(&mut self, ui: &App) {
        self.refresh_reminders(ui);
        let p = &mut self.prefs;
        if let Some(selected) = p.tools.preferred
            && !p.tools.enabled(selected)
        {
            p.tools.preferred = p.tools.initial();
        }
        self.language.drop_disabled(ui, &p.tools);
        if self
            .previous
            .as_ref()
            .is_some_and(|r| !self.enabled(r.page))
        {
            // Once a page is disabled, re-enabling it must not resurrect its input.
            self.previous = None;
            self.language.leave(ui);
        }
    }
    pub fn option(&mut self, ui: &App, key: &str) {
        if self.page != Page::Settings {
            return;
        }
        if let Some(id) = key.strip_prefix("detail-") {
            self.open_detail(ui, id.trim_start_matches("page-"));
            return;
        }
        if key.starts_with("key-") {
            self.shortcut_option(ui, key);
            return;
        }
        #[cfg(target_os = "macos")]
        if matches!(key, "show-dock" | "show-menu-bar") {
            let (setting, result) = if key == "show-dock" {
                let enabled = !self.v2.show_dock;
                (&mut self.v2.show_dock, self.resident.set_dock(enabled))
            } else {
                let enabled = !self.v2.show_menu_bar;
                (
                    &mut self.v2.show_menu_bar,
                    self.resident.set_menu_bar(ui, enabled),
                )
            };
            match result {
                Ok(()) => {
                    *setting = !*setting;
                    self.persist_interaction();
                    if !self.v2.show_dock && !self.v2.show_menu_bar {
                        if self.resident.shortcut_active() {
                            self.toast(ui, "图标已隐藏，仍可用全局快捷键呼出");
                        } else {
                            self.toast(ui, "图标已隐藏，快捷键不可用，请先更换呼出键");
                        }
                    }
                }
                Err(e) => self.toast(ui, e),
            }
            self.settings_rows(ui);
            return;
        }
        if key == "pin-style" {
            self.v2.pin_tab = !self.v2.pin_tab;
            self.pin_display(ui);
            self.persist_interaction();
            self.settings_rows(ui);
            return;
        }
        if self.panel_option(ui, key) {
            return;
        }
        let p = &mut self.prefs;
        match key {
            "check-update" => {
                if !matches!(self.update, UpdateCheck::Checking) {
                    self.update = UpdateCheck::Checking;
                    self.settings_rows(ui);
                    self.jobs.check_update();
                }
                return;
            }
            "view-release" => {
                if let UpdateCheck::Done(Outcome::Available(release)) = &self.update
                    && let Err(message) = release.open()
                {
                    self.toast(ui, &message);
                }
                return;
            }
            "login" => {
                let enabled = ui
                    .get_options()
                    .iter()
                    .find(|r| r.id == "login" && r.toggle)
                    .map(|r| r.checked);
                if let Some(old) = enabled
                    && let Err(message) = crate::platform::window::set_login_enabled(!old)
                {
                    self.toast(ui, &message);
                }
                self.settings_rows(ui);
                return;
            }
            "quick-restore" => {
                self.quick_restore = !self.quick_restore;
                self.persist_quick_restore();
                self.settings_rows(ui);
                return;
            }
            "retry-save" => {
                self.retry_save(ui);
                return;
            }
            "dark" => {
                p.dark = !p.dark;
                ui.global::<Palette>().set_dark(p.dark);
                if ui.get_detached() {
                    let _ = ui
                        .as_weak()
                        .upgrade_in_event_loop(|ui| ui.invoke_command("desk-layout".into()));
                }
            }
            "hide-on-blur" => p.hide_on_blur = !p.hide_on_blur,
            "icons" => {
                p.icons = !p.icons;
                self.icons.clear();
            }
            "media" => p.tools.media = !p.tools.media,
            "cloud-config" | "model-config" => {
                self.open_service(ui, key == "cloud-config");
                return;
            }
            "translation-prompt" | "chat-prompt" => {
                let chat = key == "chat-prompt";
                ui.set_prompt_text(p.tools.prompt(chat).into());
                ui.set_default_prompt(Tools::default_prompt(chat).into());
                ui.set_config_error("".into());
                ui.set_connection(key.into());
                return;
            }
            "quit" => {
                let _ = slint::quit_event_loop();
                return;
            }
            _ => return,
        }
        self.reconcile_enabled(ui);
        self.persist();
        self.settings_rows(ui);
        ui.invoke_activate();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_focus_follows_filtered_rows_and_wraps() {
        let mut current = UNFOCUSED;
        for expected in [BACK, CATEGORY, -4, -5, -6, -7, 0, 1, BACK] {
            current = next_focus(current, 2, true, false);
            assert_eq!(current, expected);
        }
        assert_eq!(next_focus(BACK, 2, true, true), 1);
        assert_eq!(next_focus(UNFOCUSED, 2, true, true), 1);
        assert_eq!(next_focus(UNFOCUSED, 2, false, false), 0);
        assert_eq!(next_focus(UNFOCUSED, 0, false, false), BACK);
        assert_eq!(next_focus(BACK, 0, true, true), CATEGORY - CATEGORIES + 1);
    }
}
