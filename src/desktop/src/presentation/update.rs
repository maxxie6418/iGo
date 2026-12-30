//! Only the selected release can prepare an installer. Neither a completed
//! request nor a restored settings page may run it without another click.
use super::{Page, State, options::choice};
use crate::{
    App, OptionRow,
    platform::update::{self, Outcome, Release},
};
use slint::{ComponentHandle, Model};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

type Token = Arc<AtomicBool>;
type Installer = Box<dyn FnOnce() -> Result<bool, String> + Send>;

pub(crate) enum Message {
    Checked(Outcome),
    Progress(Token, u8),
    Downloaded(Token, Result<Installer, String>),
}

#[cfg(test)]
#[allow(dead_code)]
impl super::Controller {
    pub fn simulate_updates(&self, enabled: bool) {
        let mut state = self.0.borrow_mut();
        state.jobs.simulate_updates = enabled;
        state.update = Update::Idle;
    }
    pub fn update_fixture(&self, ui: &App, message: Message) {
        self.0.borrow_mut().receive_update(ui, message);
    }
    pub fn active_download(&self) -> Token {
        let state = self.0.borrow();
        let Update::Downloading(_, token, _) = &state.update else {
            panic!("no active download");
        };
        token.clone()
    }
}

#[derive(Default)]
pub(super) enum Update {
    #[default]
    Idle,
    Checking,
    Checked(Outcome),
    Downloading(Release, Token, u8),
    Ready(Release, Installer),
    Failed(Release, String),
    Wizard(Release),
}

impl Update {
    pub(super) fn cancel(&self) {
        if let Self::Downloading(_, token, _) = self {
            token.store(true, Ordering::Release);
        }
    }

    fn release(&self) -> Option<&Release> {
        match self {
            Self::Checked(Outcome::Available(release))
            | Self::Downloading(release, ..)
            | Self::Ready(release, _)
            | Self::Failed(release, _)
            | Self::Wizard(release) => Some(release),
            _ => None,
        }
    }

    fn progress(release: &Release, percent: u8) -> OptionRow {
        if percent == 100 {
            choice("update-progress", "正在验证更新", release.tag())
        } else {
            choice("update-progress", "正在下载更新", &format!("{percent}%"))
        }
    }

    pub(super) fn rows(&self) -> Vec<OptionRow> {
        let check = |text| choice("check-update", "检查更新", text);
        let mut rows = match self {
            Self::Idle => vec![check(concat!("当前 v", env!("CARGO_PKG_VERSION")))],
            Self::Checking => vec![check("正在检查…")],
            Self::Checked(Outcome::Empty) => vec![check("暂无发布版本")],
            Self::Checked(Outcome::Current) => vec![check("暂无新版本")],
            Self::Checked(Outcome::Failed) => vec![check("检查失败，点击重试")],
            Self::Checked(Outcome::Available(release)) => vec![
                check("发现新版本"),
                choice("download-update", "下载更新", release.tag()),
            ],
            Self::Failed(_, error) => vec![
                check("更新失败"),
                choice("download-update", "重新下载", error),
            ],
            Self::Wizard(release) => vec![
                check("已启动更新程序"),
                choice("download-update", "重新下载", release.tag()),
            ],
            // Keep Cancel and Install at different positions and give them
            // distinct IDs so completion cannot redirect keyboard focus.
            Self::Downloading(release, _, percent) => vec![
                Self::progress(release, *percent),
                choice("cancel-update", "取消下载", release.tag()),
            ],
            Self::Ready(release, _) => vec![
                choice(
                    "install-update",
                    "安装并重启",
                    &format!("已验证 · {}", release.tag()),
                ),
                choice("discard-update", "放弃本次更新", "清除已下载文件"),
            ],
        };
        if let Some(release) = self.release() {
            rows.push(choice(
                "view-release",
                "查看更新说明",
                &format!("{}  ↗", release.tag()),
            ));
        }
        rows
    }

    fn receive(&mut self, event: Message) -> bool {
        match (&mut *self, event) {
            (Self::Checking, Message::Checked(result)) => *self = Self::Checked(result),
            (Self::Downloading(_, active, percent), Message::Progress(token, value))
                if Arc::ptr_eq(active, &token) && value > *percent =>
            {
                *percent = value;
            }
            (Self::Downloading(release, active, _), Message::Downloaded(token, result))
                if Arc::ptr_eq(active, &token) =>
            {
                *self = match result {
                    Ok(install) => Self::Ready(release.clone(), install),
                    Err(message) => Self::Failed(release.clone(), message),
                };
            }
            _ => return false,
        }
        true
    }
}

impl State {
    pub(super) fn receive_update(&mut self, ui: &App, message: Message) {
        if !self.update.receive(message) || self.page != Page::Settings {
            return;
        }
        // Keep the Cancel touch target alive while the progress text changes.
        // A filter may match the value itself, so refresh those lists normally.
        if let Update::Downloading(release, _, percent) = &self.update
            && ui.get_query().is_empty()
        {
            let rows = ui.get_options();
            if let Some(index) = rows.iter().position(|r| r.id == "update-progress") {
                rows.set_row_data(index, Update::progress(release, *percent));
            }
        } else {
            self.settings_rows(ui);
        }
    }

    pub(super) fn update_option(&mut self, ui: &App, key: &str) -> bool {
        if key != "view-release" && !key.ends_with("-update") {
            return false;
        }
        if !ui.get_options().iter().any(|row| row.id == key) {
            return true;
        }
        match (key, &self.update) {
            (
                "check-update",
                Update::Idle | Update::Checked(_) | Update::Failed(..) | Update::Wizard(_),
            ) => {
                self.update = Update::Checking;
                self.jobs
                    .update(|post| post(Message::Checked(update::check())));
            }
            ("view-release", state) => {
                if let Some(release) = state.release()
                    && let Err(message) = release.open()
                {
                    self.toast(ui, &message);
                }
                return true;
            }
            (
                "download-update",
                Update::Checked(Outcome::Available(release))
                | Update::Failed(release, _)
                | Update::Wizard(release),
            ) => {
                let release = release.clone();
                let token = Token::default();
                self.update = Update::Downloading(release.clone(), token.clone(), 0);
                self.jobs.update(move |post| {
                    let package = release.download(&token, |percent| {
                        post(Message::Progress(token.clone(), percent));
                    });
                    let installer =
                        package.map(|package| Box::new(move || package.install()) as Installer);
                    post(Message::Downloaded(token, installer));
                });
            }
            ("cancel-update", Update::Downloading(release, ..))
            | ("discard-update", Update::Ready(release, _)) => {
                self.update.cancel();
                self.update = Update::Checked(Outcome::Available(release.clone()));
            }
            ("install-update", Update::Ready(..)) => {
                if !self.save_for_update(ui) {
                    return true;
                }
                let Update::Ready(release, install) = std::mem::take(&mut self.update) else {
                    return true;
                };
                self.update = match install() {
                    Ok(true) => {
                        let _ = slint::quit_event_loop();
                        return true;
                    }
                    Ok(false) => Update::Wizard(release),
                    Err(error) => Update::Failed(release, error),
                };
            }
            _ => return true,
        }
        self.settings_rows(ui);
        true
    }

    // The installer may request exit much later than its initial launch.
    // Snapshot again, including detached notes, and wait for durable writes
    // before handing off. A failed write keeps the current instance usable.
    pub(super) fn save_for_update(&mut self, ui: &App) -> bool {
        let message = if ui.get_composing() || self.note.editor.is_composing() {
            "请先完成输入法组字，再安装更新".into()
        } else if let Err(message) = self.snapshot_for_exit() {
            message
        } else {
            self.jobs.finish();
            self.receive(ui);
            if self.writes.settled() {
                return true;
            }
            "更改尚未保存，请保存后再安装更新".into()
        };
        if !ui.window().is_visible() {
            self.command(ui, "settings");
        }
        self.toast(ui, &message);
        false
    }
}
