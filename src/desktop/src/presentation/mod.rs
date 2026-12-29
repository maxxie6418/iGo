//! Slint UI state. Input is synchronous. I/O results arrive only via the UI event loop.
mod commands;
mod file_search;
mod folders;
mod icons;
mod jobs;
mod language;
mod modes;
mod navigation;
mod notes;
mod options;
mod panel;
mod persistence;
mod pins;
mod preview;
mod reminders;
mod results;
mod services;
mod settings_detail;
mod shortcuts;
mod visibility;

use crate::{
    App, Palette,
    platform::window::{self, Resident},
    storage::{Preferences, Store},
};
use igo_core::Catalog;
use jobs::{Event, Jobs};
use slint::{ComponentHandle, Timer, TimerMode};
use std::{cell::RefCell, rc::Rc, time::Duration};

const RECENT_LIMIT: usize = 6;
#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Home,
    All,
    Favorites,
    AddFavorite,
    Files,
    Translation,
    Chat,
    Note,
    Settings,
}

pub struct Controller(Rc<RefCell<State>>);
struct State {
    prefs: Preferences,
    panel: crate::storage::Panel,
    v2: crate::storage::Interaction,
    store: Store,
    reminders: reminders::Schedule,
    note: notes::Note,
    marks: pins::Track,
    browsing: bool,
    apps: Catalog,
    resident: Resident,
    jobs: Jobs,
    icons: icons::Icons,
    files: file_search::Search,
    folders: crate::storage::FolderBook,
    media: crate::platform::media::Controller,
    language: language::Language,
    page: Page,
    previous: Option<navigation::ReturnTo>,
    lost_selection: bool,
    add_origin: Option<navigation::ReturnTo>,
    // A drag is local to the current appearance, even across DPI changes.
    placement: Option<((f32, f32), window::DisplayAnchor)>,
    quick_restore: bool,
    update: options::UpdateCheck,
    writes: persistence::Writes,
    category: i32,
    detail: Option<settings_detail::Draft>,
    menu_target: String,
    menu_ops: Vec<&'static str>,
    drag: Option<window::Grip>,
    timer: Timer,
    visibility: visibility::Visibility,
    problem: String,
    directory_problem: String,
    refreshing: bool,
    executing: bool,
    auto_hide: bool,
    backspace_return: bool,
    first: bool,
}

pub fn install(
    ui: &App,
    store: Store,
    prefs: Preferences,
    warning: String,
    resident: Resident,
) -> Controller {
    ui.global::<Palette>().set_dark(prefs.dark);
    let preview = store.preview();
    let quick_restore = store.quick_restore();
    let mut warning = warning;
    crate::platform::folders::install(ui);
    let (mut folders, notice) = store
        .load_folders()
        .unwrap_or_else(|e| (Default::default(), e));
    warning.push_str(&notice);
    folders.reconcile(&prefs.usage.favorites);
    let mut v2 = match store.load_interaction() {
        Ok((v, notice)) => {
            warning.push_str(&notice);
            v
        }
        Err(e) => {
            warning.push_str(&e);
            Default::default()
        }
    };
    if let Some(name) = v2.hotkey.as_deref()
        && let Err(e) = resident.change_shortcut(name)
    {
        warning.push_str(&format!(" 快捷键 {name} 注册失败，{e}"));
        v2.hotkey = None;
    }
    #[cfg(target_os = "macos")]
    let resident = {
        let mut resident = resident;
        resident.restore_icons(ui, v2.show_dock, v2.show_menu_bar, &mut warning);
        resident
    };
    let mut panel = match store.load_panel() {
        Ok((panel, notice)) => {
            warning.push_str(&notice);
            panel
        }
        Err(e) => {
            warning.push_str(&e);
            Default::default()
        }
    };
    if !panel.apps
        && !panel.note
        && !(panel.files && prefs.files.enabled)
        && !(panel.translation && prefs.tools.translate())
        && !(panel.chat && prefs.tools.chat)
    {
        panel.apps = true;
        warning.push_str(" 没有可用功能，已临时启用应用搜索");
    }
    if preview.is_err() {
        warning.push_str(" 预览设置不可用，已关闭预览");
    }
    if quick_restore.is_err() {
        warning.push_str(" 快速恢复设置不可用，已关闭快速恢复");
    }
    ui.global::<crate::Preview>()
        .set_enabled(preview.unwrap_or(false));
    let state = Rc::new(RefCell::new(State {
        prefs,
        panel,
        v2,
        store: store.clone(),
        reminders: reminders::Schedule::load(&store, &mut warning),
        note: Default::default(),
        marks: match store.load_marks() {
            Ok((data, message)) => {
                warning.push_str(&message);
                pins::Track::new(data)
            }
            Err(e) => {
                warning.push_str(&e);
                pins::Track::unavailable()
            }
        },
        browsing: false,
        apps: Catalog::new(vec![]),
        resident,
        jobs: Jobs::new(ui, store),
        icons: icons::Icons::new(ui),
        files: file_search::Search::default(),
        folders,
        media: Default::default(),
        language: Default::default(),
        page: Page::Home,
        previous: None,
        lost_selection: false,
        add_origin: None,
        placement: None,
        quick_restore: quick_restore.unwrap_or(false),
        update: Default::default(),
        writes: Default::default(),
        category: 0,
        detail: None,
        menu_target: String::new(),
        menu_ops: vec![],
        drag: None,
        timer: Timer::default(),
        visibility: Default::default(),
        problem: warning.trim().to_owned(),
        directory_problem: String::new(),
        refreshing: false,
        executing: false,
        auto_hide: false,
        backspace_return: false,
        first: true,
    }));
    let (app, s) = (ui.as_weak(), Rc::downgrade(&state));
    ui.on_command(move |name| {
        if let (Some(ui), Some(rc)) = (app.upgrade(), s.upgrade())
            && let Ok(mut state) = rc.try_borrow_mut()
        {
            // An already visible panel can be refocused without State::show.
            if matches!(name.as_str(), "show" | "toggle" | "settings") {
                state.cancel_blur();
            }
            state.command(&ui, &name);
        }
    });
    // Slint may dispatch a queued event after the panel has been dismissed.
    // Keep background delivery and resident commands separate from user input.
    let active = || {
        let (ui, state) = (ui.as_weak(), Rc::downgrade(&state));
        move || {
            let ui = ui.upgrade()?;
            ui.window().is_visible().then_some((ui, state.upgrade()?))
        }
    };
    let input = active();
    ui.on_action(move |action, value| {
        if let Some((ui, rc)) = input()
            && let Ok(mut state) = rc.try_borrow_mut()
        {
            state.action(&ui, &action, &value);
        }
    });
    let input = active();
    ui.on_mode_shortcut(move |text, ctrl, shift, alt| {
        let Some((_, rc)) = input() else { return false };
        let Ok(state) = rc.try_borrow() else {
            return false;
        };
        text.chars()
            .next()
            .and_then(|ch| shortcuts::chord(ch, ctrl, shift, alt))
            .is_some_and(|name| name == state.v2.keys[3])
    });
    let input = active();
    ui.on_keyboard(move |text, ctrl, shift, alt, repeat| {
        let Some((ui, rc)) = input() else {
            return true;
        };
        rc.try_borrow_mut()
            .is_ok_and(|mut state| state.key(&ui, &text, ctrl, shift, alt, repeat))
    });
    let input = active();
    ui.global::<crate::Translation>()
        .on_request(move |op, value| {
            if let Some((ui, rc)) = input()
                && ui.get_translating()
                && let Ok(mut state) = rc.try_borrow_mut()
            {
                state.translation_action(&ui, &op, &value);
            }
        });
    let input = active();
    ui.global::<crate::Chat>().on_request(move |op| {
        if let Some((ui, rc)) = input()
            && ui.get_chatting()
            && let Ok(mut state) = rc.try_borrow_mut()
        {
            state.chat_action(&ui, &op);
        }
    });
    let input = active();
    ui.global::<crate::Chat>().on_action(move |op, value| {
        if let Some((ui, rc)) = input()
            && ui.get_chatting()
            && op == "copy"
            && let Ok(state) = rc.try_borrow()
        {
            state.copy_value(&ui, &value);
        }
    });
    let input = active();
    ui.on_pick_service(move |i| {
        if let Some((ui, rc)) = input()
            && let Ok(state) = rc.try_borrow()
        {
            state.pick_service(&ui, i);
        }
    });
    let input = active();
    ui.on_save_service(move |url, model, key, remove| {
        if let Some((ui, rc)) = input()
            && let Ok(mut state) = rc.try_borrow_mut()
        {
            state.save_service(&ui, &url, &model, &key, remove);
        }
    });
    ui.set_reduced(window::reduced_motion());
    state.borrow().bind_layout(ui);
    ui.window().on_close_requested(|| {
        let _ = slint::quit_event_loop();
        slint::CloseRequestResponse::HideWindow
    });
    state.borrow_mut().refresh_reminders(ui);
    Controller(state)
}
impl Controller {
    #[cfg(test)]
    #[allow(dead_code)]
    pub fn fixture_home(&self, ui: &App) {
        let mut state = self.0.borrow_mut();
        let ids: Vec<_> = state
            .apps
            .entries()
            .iter()
            .take(11)
            .map(|app| app.id.clone())
            .collect();
        assert_eq!(ids.len(), 11);
        state.prefs.usage.recent = ids[..6].to_vec();
        state.prefs.usage.favorites = ids[6..].to_vec();
        state.folders.reconcile(&ids[6..]);
        state.render(ui, true);
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub fn fixture(&self, ui: &App, entries: Vec<igo_core::AppEntry>) {
        let mut state = self.0.borrow_mut();
        state.apps = Catalog::new(entries);
        state.render(ui, true);
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub fn finish_fixture_action(&self, ui: &App, id: &str, success: bool, changed: bool) {
        let mut state = self.0.borrow_mut();
        let entry = state.apps.get(id).unwrap().clone();
        state.auto_hide = !changed;
        let result = if success {
            Ok(())
        } else {
            Err("测试失败".into())
        };
        state.completed(ui, entry, false, result);
    }

    #[cfg(all(test, target_os = "macos"))]
    #[allow(dead_code)]
    pub fn fixture_icons(&self) -> (bool, bool) {
        self.0.borrow().resident.icon_state()
    }

    pub fn start_hidden(&self, ui: &App) -> Result<(), String> {
        let mut state = self.0.borrow_mut();
        if !state.resident.tray_active() && !state.resident.shortcut_active() {
            drop(state);
            return self.open(ui);
        }
        state.refresh(true);
        state.restore_desk(ui);
        Ok(())
    }
    pub fn open(&self, ui: &App) -> Result<(), String> {
        let mut state = self.0.borrow_mut();
        state.refresh(true);
        ui.show().map_err(|e| format!("无法显示窗口 {e}"))?;
        state.show(ui);
        state.restore_desk(ui);
        // At startup Winit can create the HWND only when its event loop
        // resumes. An empty panel may never change height after that.
        ui.as_weak()
            .upgrade_in_event_loop(|ui| ui.invoke_command("frame".into()))
            .map_err(|e| format!("窗口初始化失败 {e}"))?;
        Ok(())
    }
    #[cfg(test)]
    #[allow(dead_code)]
    pub fn fixture_drag(&self, ui: &App, position: (f32, f32)) {
        let mut state = self.0.borrow_mut();
        state.drag = Some(Default::default());
        state.placement = Some((position, Default::default()));
        state.place_window(ui);
    }

    pub fn shutdown(&self) {
        let mut s = self.0.borrow_mut();
        s.flush_note_on_exit();
        s.drag = None;
        s.icons.clear();
        s.files.stop();
        s.language.cancel();
        s.media = Default::default();
        s.jobs.wait_action();
        while let Ok(event) = s.jobs.events.try_recv() {
            if let Event::Completed {
                locate: false,
                ref entry,
                result: Ok(()),
            } = event
            {
                s.prefs.usage.launched(&entry.id, RECENT_LIMIT);
                s.persist();
            }
            s.drain_write(event);
        }
        s.jobs.finish();
        while let Ok(event) = s.jobs.events.try_recv() {
            s.drain_write(event);
        }
        if s.writes.pending_retry() {
            crate::platform::error("仍有未保存的更改，请检查新版数据目录");
        }
    }
}

impl State {
    fn refresh(&mut self, initial: bool) {
        if !self.refreshing && self.panel.apps {
            self.refreshing = true;
            self.jobs.refresh(initial, self.prefs.usage.clone());
        }
    }
    fn toast(&self, ui: &App, msg: &str) {
        ui.set_notice(msg.into());
        let app = ui.as_weak();
        self.timer.start(
            TimerMode::SingleShot,
            Duration::from_millis(2300),
            move || {
                if let Some(ui) = app.upgrade() {
                    ui.set_notice("".into())
                }
            },
        );
    }
    fn receive(&mut self, ui: &App) {
        while let Ok(msg) = self.jobs.events.try_recv() {
            match msg {
                Event::Initial(items) => {
                    self.apps = items;
                    if ui.window().is_visible() {
                        self.render(ui, true);
                    }
                }
                Event::Directory(result) => {
                    self.refreshing = false;
                    self.update_app_detail(ui);
                    match result {
                        Ok(items) => {
                            self.directory_problem.clear();
                            self.icons.clear();
                            self.apps = items;
                            if !self.first && ui.window().is_visible() {
                                self.toast(ui, "应用目录已更新");
                            }
                        }
                        Err(e) => self.directory_problem = e,
                    }
                    self.first = false;
                    if ui.window().is_visible() {
                        self.render(ui, true);
                    }
                }
                Event::Completed {
                    entry,
                    locate,
                    result,
                } => self.completed(ui, entry, locate, result),
                Event::Files(update) => self.show_files(ui, update),
                Event::Language(update) => self.language_update(ui, update),
                Event::Release(result) => {
                    self.update = options::UpdateCheck::Done(result);
                    if self.page == Page::Settings {
                        self.settings_rows(ui);
                    }
                }
                Event::OpenFolder(id, result) => {
                    let retry =
                        result.is_err() && self.auto_hide && self.folders.path(&id).is_some();
                    self.file_completed(ui, result);
                    if retry && ui.window().is_visible() && (ui.get_home() || ui.get_managing()) {
                        self.action(ui, "menu", &id);
                    }
                }
                Event::FileAction(result) => self.file_completed(ui, result),
                Event::Saved {
                    revision,
                    success,
                    document,
                } => self.saved(ui, revision, success, document),
                Event::Warning(text) => {
                    self.problem = text.clone();
                    self.toast(ui, &text);
                }
            }
        }
    }
    fn file_completed(&mut self, ui: &App, result: Result<(), String>) {
        self.finish_execution(ui);
        if ui.window().is_visible() {
            match result {
                Ok(()) if self.auto_hide && !ui.get_composing() => self.hide_completed(ui),
                Err(e) => self.toast(ui, &e),
                _ => {}
            }
        }
    }
    fn completed(
        &mut self,
        ui: &App,
        entry: igo_core::AppEntry,
        locate: bool,
        result: Result<(), String>,
    ) {
        self.finish_execution(ui);
        match result {
            Ok(()) => {
                if !locate {
                    self.prefs.usage.launched(&entry.id, RECENT_LIMIT);
                    self.persist();
                }
                if ui.window().is_visible() && self.auto_hide && !ui.get_composing() {
                    self.hide_completed(ui)
                } else if ui.window().is_visible() {
                    self.render(ui, true);
                }
            }
            Err(e) if ui.window().is_visible() => {
                self.toast(ui, &e);
                self.render(ui, true);
            }
            Err(e) => self.problem = e,
        }
    }
    fn change(&mut self, ui: &App, page: Page) {
        self.discard_detail(ui);
        ui.set_binding_title("".into());
        ui.set_media_focus(false);
        self.dismiss(ui);
        ui.set_inspection("".into());
        self.files.pending_slash = false;
        ui.set_tool_focus(-1);
        if page == Page::Settings && self.page != page {
            self.suspend_page(ui);
            self.category = 0;
        } else {
            self.leave_mode(ui);
        }
        ui.set_connection("".into());
        ui.set_editing(false);
        let page = if self.enabled(page) {
            page
        } else {
            self.first_page()
        };
        if page != Page::Settings {
            self.browsing = page != Page::Home;
        }
        self.page = page;
        if page == Page::Translation {
            self.language.provider = self.prefs.tools.initial().unwrap_or_default();
        }
        ui.set_query("".into());
        ui.invoke_select_text(0, 0);
        ui.set_notice("".into());
        self.render(ui, false);
        ui.invoke_activate();
    }
    // Return from a subpage without losing the visible app toolbar.
    fn return_to_apps(&mut self, ui: &App) {
        self.replace_input(ui, "");
        self.switch(ui, Page::Home);
    }
    fn back(&mut self, ui: &App) {
        if self.detail.is_some() {
            self.close_detail(ui);
            return;
        }
        if !self.menu_target.is_empty() {
            self.dismiss(ui);
            return;
        }
        if !ui.get_connection().is_empty() {
            self.close_service(ui);
            return;
        }
        if self.close_preview(ui) {
            return;
        }
        if let Some(previous) = self.previous.take() {
            self.restore_page(ui, previous);
        } else if self.page == Page::AddFavorite {
            self.finish_adding(ui);
        } else if self.page == Page::Chat && ui.global::<crate::Chat>().get_streaming() {
            self.chat_action(ui, "stop");
        } else if self.page == Page::Translation
            && (ui.global::<crate::Translation>().get_status() == "running"
                || (self.language.provider == crate::storage::Provider::Detail
                    && ui.global::<crate::Translation>().get_status() == "ready"))
        {
            self.prepare_translation(ui, false);
        } else if !self.panel.apps && self.page != Page::Settings {
            if self.page != Page::Note && !ui.get_query().is_empty() {
                self.command(ui, "clear");
            } else if self.page == self.first_page() {
                self.hide(ui);
            } else {
                self.change(ui, self.first_page());
            }
        } else if self.page == Page::Note {
            self.change(ui, Page::Home);
        } else if self.page == Page::Chat {
            self.stash_draft(ui);
            self.change(ui, Page::Home)
        } else if matches!(self.page, Page::Files | Page::Translation) {
            self.switch(ui, Page::Home);
        } else if ui.get_home() && ui.get_editing() && ui.get_media().active {
            ui.set_editing(false);
        } else if self.page == Page::Home && !ui.get_query().is_empty() {
            self.command(ui, "clear");
        } else if matches!(self.page, Page::All | Page::Favorites) {
            self.return_to_apps(ui)
        } else if !ui.get_home() {
            self.change(ui, Page::Home)
        } else if self.browsing {
            self.browse(ui);
        } else {
            self.hide(ui)
        }
    }
}
