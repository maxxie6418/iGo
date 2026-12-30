//! A hidden panel keeps only a short-lived return point. Searches, previews,
//! media subscriptions and online requests do not run in the background.
use super::{Page, State, window};
use crate::App;
use slint::{ComponentHandle, ModelRc, Timer, TimerMode};
use std::time::{Duration, Instant};

const RESUME_FOR: Duration = Duration::from_secs(30);

struct Hidden {
    since: Instant,
}

#[derive(Default)]
pub(super) struct Visibility {
    hidden: Option<Hidden>,
    expiry: Timer,
    blur: Timer,
    retries: u8,
    pending_blur: bool,
}

fn after(timer: &Timer, delay: Duration, ui: &App, command: &'static str) {
    let weak = ui.as_weak();
    timer.start(TimerMode::SingleShot, delay, move || {
        if let Some(ui) = weak.upgrade() {
            ui.invoke_command(command.into());
        }
    });
}

impl State {
    pub(super) fn cancel_blur(&mut self) {
        self.visibility.blur.stop();
        self.visibility.pending_blur = false;
    }

    // Slint retains both the native size and the animation target while hidden.
    // Break any in-flight interpolation, even if a fast recall has the same target.
    pub(super) fn reveal_launcher(
        &self,
        ui: &App,
        restore_settings: bool,
    ) -> Result<(), slint::PlatformError> {
        ui.set_presenting(true);
        ui.set_parked(true);
        let _ = (ui.get_drawn(), ui.get_pane_position());
        if !ui.window().is_visible() {
            let metrics = ui.global::<crate::Metrics>();
            let height = if restore_settings {
                ui.get_desired()
            } else if let Some(saved) = self.previous.as_ref().filter(|s| self.enabled(s.page)) {
                saved.height
            } else if self.panel.apps {
                ui.get_initial_home_height()
            } else {
                metrics.get_panel_height()
            };
            ui.window()
                .set_size(slint::LogicalSize::new(metrics.get_panel_width(), height));
            if let Err(error) = ui.show() {
                Self::finish_reveal(ui);
                return Err(error);
            }
        }
        Ok(())
    }

    pub(super) fn finish_reveal(ui: &App) {
        ui.set_parked(false);
        // Evaluate lazy animation bindings at zero duration before re-enabling
        // in-session transitions. A queued resize will now read the final value.
        let _ = (ui.get_drawn(), ui.get_pane_position());
        ui.set_presenting(false);
    }

    pub(super) fn show(&mut self, ui: &App) {
        self.cancel_blur();
        // The event loop may have slept through the deadline.
        self.expire_hidden(ui);
        if self.visibility.hidden.is_none() {
            self.previous = None;
        }
        if let Err(e) = self.reveal_launcher(
            ui,
            self.visibility.hidden.is_some() && self.page == Page::Settings,
        ) {
            crate::platform::error(&format!("无法呼出 iGo {e}"));
            return;
        }
        self.visibility.expiry.stop();
        self.placement = None;
        self.place_window(ui);
        if self.visibility.hidden.take().is_some() {
            if self.page == Page::Settings {
                // Keep the live settings form and its original Back destination.
                self.render(ui, true);
            } else if let Some(saved) = self.previous.take() {
                self.restore_page(ui, saved);
            }
        } else {
            self.previous = None;
            self.change(ui, Page::Home);
        }
        Self::finish_reveal(ui);
        window::resize(ui, ui.get_desired(), true);
        self.bind_layout(ui);
        self.refresh_reminders(ui);
        self.resident.watch_activation(ui);
        window::focus(ui);
        if self.page == Page::Note {
            self.show_note(ui, true);
        }
    }

    pub(super) fn hide(&mut self, ui: &App) {
        self.conceal(ui, true);
    }

    pub(super) fn hide_completed(&mut self, ui: &App) {
        self.conceal(ui, false);
    }

    fn conceal(&mut self, ui: &App, resumable: bool) {
        self.cancel_blur();
        if !ui.window().is_visible() {
            return;
        }
        #[cfg(all(test, target_os = "macos"))]
        let test_recall = window::secondary_test();
        #[cfg(not(all(test, target_os = "macos")))]
        let test_recall = false;
        if !test_recall && !self.resident.tray_active() && !self.resident.shortcut_active() {
            let message = if cfg!(target_os = "macos") {
                "请先开启 Dock 或菜单栏图标，或更换呼出键"
            } else {
                "托盘与快捷键均不可用，请先在设置里换键"
            };
            self.toast(ui, message);
            return;
        }
        if self.page == Page::Note {
            self.hide_note(ui);
        }
        ui.set_folder_edit_id("".into());
        if ui.hide().is_err() {
            if self.page == Page::Note {
                self.show_note(ui, true);
            }
            self.toast(ui, "窗口无法收起，请重试");
            return;
        }
        ui.set_held(false);
        self.dragging_file = false;
        self.conceal_reminder_editor(ui);
        #[cfg(target_os = "macos")]
        if !ui.get_detached() && !self.reminder_visible() {
            window::hide_app();
        }
        ui.invoke_suspend_input();
        ui.set_inspection("".into());
        self.dismiss(ui);
        self.drag = None;
        self.placement = None;
        self.media.sync(ui, false);
        self.icons.clear();
        self.timer.stop();
        ui.set_notice("".into());
        if resumable && self.quick_restore {
            if self.page != Page::Settings {
                self.suspend_page(ui);
            }
            self.visibility.hidden = Some(Hidden {
                since: Instant::now(),
            });
            after(&self.visibility.expiry, RESUME_FOR, ui, "expire-hidden");
        } else {
            self.leave_mode(ui);
            self.reset_hidden(ui);
        }
        ui.set_rows(ModelRc::default());
    }

    fn reset_hidden(&mut self, ui: &App) {
        self.visibility.hidden = None;
        self.visibility.expiry.stop();
        self.previous = None;
        self.add_origin = None;
        self.tool_origin = None;
        self.choosing_result = false;
        self.language.leave(ui);
        if self.prefs.tools.chat {
            if self.quick_restore {
                self.language.discard_draft();
            } else {
                self.language.clear_all(ui);
            }
        }
        self.files.forget_selection();
        self.discard_detail(ui);
        ui.set_binding_title("".into());
        ui.set_media_focus(false);
        ui.set_connection("".into());
        ui.set_query("".into());
        ui.invoke_select_text(0, 0);
        ui.set_editing(false);
        ui.set_scroll(0.);
        ui.set_selected(-1);
        self.browsing = false;
        self.page = self.first_page();
    }

    pub(super) fn expire_hidden(&mut self, ui: &App) {
        if let Some(hidden) = &self.visibility.hidden {
            let left = RESUME_FOR.saturating_sub(hidden.since.elapsed());
            if left.is_zero() {
                self.reset_hidden(ui);
            } else {
                after(
                    &self.visibility.expiry,
                    left.max(Duration::from_millis(1)),
                    ui,
                    "expire-hidden",
                );
            }
        }
    }

    pub(super) fn schedule_blur(&mut self, ui: &App) {
        self.visibility.pending_blur = false;
        if self.prefs.hide_on_blur
            && !ui.get_held()
            && !self.dragging_file
            && ui.window().is_visible()
        {
            self.visibility.retries = 3;
            after(
                &self.visibility.blur,
                Duration::from_millis(100),
                ui,
                "check-blur",
            );
        }
    }

    pub(super) fn check_blur(&mut self, ui: &App) {
        if !self.prefs.hide_on_blur
            || ui.get_held()
            || self.dragging_file
            || !ui.window().is_visible()
        {
            return;
        }
        self.apply_blur(ui, window::other_app_active(ui));
    }

    fn apply_blur(&mut self, ui: &App, other_active: Option<bool>) {
        // A slow Shell operation can outlive the entire deactivation delay.
        // Only a confirmed external foreground merits a check on completion.
        self.visibility.pending_blur = self.executing && other_active == Some(true);
        match other_active {
            Some(false) => (),
            Some(true) if self.executing => (),
            Some(true) if self.drag.is_none() && !ui.get_composing() => self.hide(ui),
            _ if self.visibility.retries > 0 => {
                // Activation can briefly have no foreground HWND. Never poll at rest.
                self.visibility.retries -= 1;
                after(
                    &self.visibility.blur,
                    Duration::from_millis(60),
                    ui,
                    "check-blur",
                );
            }
            _ => (),
        }
    }

    pub(super) fn finish_execution(&mut self, ui: &App) {
        self.executing = false;
        if self.visibility.pending_blur {
            // The user may already be back. Successful auto-hide cancels this
            // timer immediately and still discards the completed search.
            self.schedule_blur(ui);
        }
    }
}

#[cfg(test)]
#[allow(dead_code)]
impl super::Controller {
    // Model elapsed time without sleeping or taking over the user's hotkey.
    pub fn dismiss_fixture(&self, ui: &App, elapsed: Duration) {
        let mut s = self.0.borrow_mut();
        s.hide(ui);
        assert!(!ui.window().is_visible());
        assert_eq!(s.visibility.hidden.is_some(), s.quick_restore);
        if let Some(hidden) = s.visibility.hidden.as_mut() {
            hidden.since -= elapsed;
        }
    }

    pub fn start_fixture_action(&self) {
        let mut s = self.0.borrow_mut();
        assert!(!s.executing);
        s.executing = true;
        s.auto_hide = true;
    }

    pub fn finish_fixture_file(&self, ui: &App, result: Result<(), String>) {
        self.0.borrow_mut().file_completed(ui, result);
    }

    pub fn fixture_blur_scheduled(&self) -> bool {
        self.0.borrow().visibility.blur.running()
    }

    // Consume a scheduled check with a deterministic foreground observation.
    pub fn fixture_check_blur(&self, ui: &App, other_active: bool) {
        assert!(self.fixture_blur_scheduled());
        let mut s = self.0.borrow_mut();
        s.visibility.blur.stop();
        s.apply_blur(ui, Some(other_active));
    }
}
