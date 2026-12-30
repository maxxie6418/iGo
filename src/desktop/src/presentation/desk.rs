//! Both windows share one persisted document.
use super::{App, Page, Palette, State};
use crate::{DeskWindow, platform::window};
use slint::{CloseRequestResponse, ComponentHandle, LogicalSize, PhysicalPosition};

fn fit(area: [i32; 4], pos: [i32; 2], size: [i32; 2]) -> PhysicalPosition {
    let [l, t, r, b] = area;
    PhysicalPosition::new(
        pos[0].clamp(l, (r - size[0]).max(l)),
        pos[1].clamp(t, (b - size[1]).max(t)),
    )
}

fn shift(desk: &DeskWindow, x: f32, y: f32, resize: bool) {
    let host = desk.window();
    let scale = host.scale_factor();
    let p = host.position();
    if resize {
        let [_, _, r, b] = window::desk_area(host);
        // Slint's grip follows the moving bottom-right corner.
        let s = host.size().to_logical(scale);
        host.set_size(LogicalSize::new(
            (s.width + x).clamp(300., ((r - p.x) as f32 / scale).clamp(300., 1200.)),
            (s.height + y).clamp(166., ((b - p.y) as f32 / scale).clamp(166., 1100.)),
        ));
    } else {
        host.set_position(PhysicalPosition::new(
            p.x + (x * scale).round() as i32,
            p.y + (y * scale).round() as i32,
        ));
    }
}

impl State {
    pub(in crate::presentation) fn restore_desk(&self, ui: &App) {
        if self.panel.note && self.v2.desk.open {
            let _ = ui
                .as_weak()
                .upgrade_in_event_loop(|ui| ui.invoke_command("desk-restore".into()));
        }
    }
    fn create_desk(&mut self, ui: &App, restoring: bool) -> Result<(), String> {
        if !self.panel.note || ui.get_detached() {
            return Ok(());
        }
        let desk = crate::components::desk_window().map_err(|e| e.to_string())?;
        desk.global::<Palette>()
            .set_dark(ui.global::<Palette>().get_dark());
        desk.global::<Palette>().set_frost(ui.get_frost_active());
        desk.set_front(self.v2.desk.front);
        desk.set_status(ui.get_note_status());
        let app = ui.as_weak();
        desk.on_dispatch(move |op| {
            if let Some(ui) = app.upgrade() {
                ui.invoke_command(op);
            }
        });
        let weak = desk.as_weak();
        desk.on_shift(move |x, y, size| {
            if let Some(view) = weak.upgrade() {
                shift(&view, x, y, size);
            }
        });
        let app = ui.as_weak();
        desk.window().on_close_requested(move || {
            let _ = app.upgrade_in_event_loop(|ui| ui.invoke_command("desk-close".into()));
            CloseRequestResponse::KeepWindowShown
        });
        #[cfg(windows)]
        window::watch_desk(desk.window());
        desk.show().map_err(|e| e.to_string())?;
        self.note.desk = Some(desk);
        ui.set_detached(true);
        // Winit creates the native peer after this Slint input event.
        // Wait for its first frame before moving the native child.
        let weak = self.note.desk.as_ref().unwrap().as_weak();
        let app = ui.as_weak();
        slint::Timer::single_shot(std::time::Duration::from_millis(40), move || {
            if weak.upgrade().is_some()
                && let Some(ui) = app.upgrade()
            {
                ui.invoke_command(
                    if restoring {
                        "desk-restored"
                    } else {
                        "desk-attach"
                    }
                    .into(),
                );
            }
        });
        Ok(())
    }
    fn attach_desk(&mut self, ui: &App, restoring: bool) -> Result<(), String> {
        self.place_desk(ui, false);
        self.show_note(ui, false);
        if !ui.get_note_error().is_empty() {
            let error = ui.get_note_error().to_string();
            ui.set_detached(false);
            let view = self.note.desk.take();
            self.show_note(ui, true);
            if let Some(d) = view {
                let _ = d.hide();
            }
            return Err(error);
        }
        self.v2.desk.open = true;
        if restoring && self.v2.desk.edge != 0 {
            self.place_desk(ui, true);
        } else {
            self.focus_desk(ui);
            self.persist_interaction();
        }
        Ok(())
    }
    fn place_desk(&mut self, ui: &App, folded: bool) {
        let Some(desk) = self.note.desk.as_ref() else {
            return;
        };
        let host = desk.window();
        let settings = &self.v2.desk;
        let main = ui.window();
        let pos = main.position();
        let scale = host.scale_factor();
        let area = window::desk_area(if main.is_visible() { main } else { host });
        let [l, t, r, b] = area;
        let [w, h] = settings.size.unwrap_or([336, 316]);
        let w = (w.clamp(300, 1200) as f32 * scale).round() as i32;
        let h = (h.clamp(166, 1100) as f32 * scale).round() as i32;
        let gap = (18. * scale) as i32;
        let right = pos.x + main.size().width as i32 + gap;
        let init = if right + w <= r {
            right
        } else {
            pos.x - w - gap
        };
        let [x, y] = settings
            .position
            .unwrap_or([init, pos.y + (45. * scale) as i32]);
        // Resolve the monitor again after moving to a saved physical origin.
        host.set_position(PhysicalPosition::new(x, y));
        let area = if settings.position.is_some() {
            window::desk_area(host)
        } else {
            [l, t, r, b]
        };
        desk.set_peek(!folded && settings.edge != 0);
        if desk.get_peek() {
            let text = self
                .marks
                .rows
                .iter()
                .take(30)
                .map(|r| r.1.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            desk.set_excerpt(text.chars().take(1600).collect::<String>().into());
        }
        desk.set_folded(folded);
        desk.set_right_edge(settings.edge > 0);
        #[cfg(target_os = "macos")]
        window::set_material(host, !folded && ui.get_frost_active());
        if folded {
            self.note.editor.hide(ui);
            let tw = (22. * scale) as i32;
            let th = (64. * scale) as i32;
            let x = if settings.edge < 0 {
                area[0]
            } else {
                area[2] - tw
            };
            host.set_size(LogicalSize::new(22., 64.));
            host.set_position(fit(area, [x, y.saturating_add((h - th) / 2)], [tw, th]));
            #[cfg(windows)]
            window::round_desk_tab(desk, settings.edge < 0);
        } else {
            host.set_size(LogicalSize::new(w as f32 / scale, h as f32 / scale));
            host.set_position(fit(area, [x, y], [w, h]));
        }
    }
    fn save_desk_geometry(&mut self, ui: &App, dock: bool) {
        let Some(desk) = &self.note.desk else { return };
        let host = desk.window();
        let scale = host.scale_factor();
        let p = host.position();
        let size = host.size();
        let area = window::desk_area(host);
        let pos = fit(area, [p.x, p.y], [size.width as i32, size.height as i32]);
        host.set_position(pos);
        let s = size.to_logical(scale);
        let snap = (10. * scale) as i32;
        let pref = &mut self.v2.desk;
        pref.size = Some([s.width.round() as u32, s.height.round() as u32]);
        pref.position = Some([pos.x, pos.y]);
        pref.edge = if !dock {
            0
        } else if pos.x <= area[0] + snap {
            -1
        } else if pos.x + size.width as i32 >= area[2] - snap {
            1
        } else {
            0
        };
        if pref.edge != 0 {
            self.place_desk(ui, true);
        }
        self.persist_interaction();
    }
    pub(in crate::presentation) fn focus_desk(&mut self, ui: &App) {
        if !ui.get_detached() {
            return;
        }
        if self.v2.desk.edge != 0 {
            self.v2.desk.edge = 0;
            self.place_desk(ui, false);
            self.persist_interaction();
        }
        if let Some(view) = &self.note.desk {
            window::focus_desk(view.window());
        }
        self.show_note(ui, false);
        self.note.editor.focus();
    }
    fn close_desk(&mut self, ui: &App, merge: bool) {
        if !ui.get_detached() {
            return;
        }
        #[cfg(windows)]
        self.note.editor.finish_input();
        self.save_note(ui);
        if self.note.dirty {
            return;
        }
        if merge {
            if !ui.window().is_visible() {
                self.show(ui);
            }
            if self.page != Page::Note {
                self.change(ui, Page::Note);
            }
            window::focus(ui);
        }
        #[cfg(windows)]
        if let Err(e) = self.note.editor.close_launcher() {
            self.toast(ui, &e);
            return;
        }
        let view = self.note.desk.take().unwrap();
        ui.set_detached(false);
        if self.page == Page::Note && ui.window().is_visible() {
            self.show_note(ui, true);
            if !ui.get_note_error().is_empty() {
                self.note.desk = Some(view);
                ui.set_detached(true);
                self.show_note(ui, false);
                self.toast(ui, "无法收回便签，请重试");
                return;
            }
        } else {
            self.hide_note(ui);
        }
        self.v2.desk.open = false;
        self.v2.desk.edge = 0;
        self.persist_interaction();
        ui.set_desk_preview(Default::default());
        let _ = view.hide();
    }
    pub(in crate::presentation) fn desk_command(&mut self, ui: &App, name: &str) {
        match name {
            "note-detach" if ui.get_detached() => self.close_desk(ui, true),
            "note-detach" | "desk-restore" => {
                #[cfg(windows)]
                self.note.editor.finish_input();
                if let Err(e) = self.create_desk(ui, name == "desk-restore") {
                    self.toast(ui, &e);
                }
            }
            _ if !ui.get_detached() => (),
            "desk-attach" | "desk-restored" => {
                if let Err(e) = self.attach_desk(ui, name == "desk-restored") {
                    self.toast(ui, &e);
                }
            }
            "desk-close" => self.close_desk(ui, false),
            "desk-merge" => self.close_desk(ui, true),
            "desk-peek" if self.v2.desk.edge != 0 => self.place_desk(ui, false),
            "desk-fold" if self.v2.desk.edge != 0 => self.place_desk(ui, true),
            "desk-focus" => self.focus_desk(ui),
            "desk-front" => {
                self.v2.desk.front = !self.v2.desk.front;
                self.note
                    .desk
                    .as_ref()
                    .unwrap()
                    .set_front(self.v2.desk.front);
                self.persist_interaction();
                self.focus_desk(ui);
            }
            #[cfg(windows)]
            "desk-layout" if self.v2.desk.edge != 0 => {
                if let Some(desk) = &self.note.desk
                    && desk.get_folded()
                {
                    window::round_desk_tab(desk, self.v2.desk.edge < 0);
                }
            }
            "desk-layout" => self.show_note(ui, false),
            "desk-drop" | "desk-size" => self.save_desk_geometry(ui, name == "desk-drop"),
            _ => {
                if let Some(op) = name.strip_prefix("desk-format-") {
                    self.note_format(ui, op);
                } else if let Some(message) = name.strip_prefix("desk-error-")
                    && let Some(view) = &self.note.desk
                {
                    view.set_status(message.into());
                    let weak = view.as_weak();
                    let app = ui.as_weak();
                    slint::Timer::single_shot(std::time::Duration::from_millis(2300), move || {
                        if let (Some(view), Some(ui)) = (weak.upgrade(), app.upgrade()) {
                            view.set_status(ui.get_note_status());
                        }
                    });
                }
            }
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
#[allow(dead_code)]
impl crate::presentation::Controller {
    pub fn fixture_dock(&self, ui: &App) {
        let mut state = self.0.borrow_mut();
        state.note.editor.test_capture(true);
        let host = state.note.desk.as_ref().unwrap().window();
        let area = window::desk_area(host);
        host.set_position(PhysicalPosition::new(area[0], area[1] + 50));
        state.save_desk_geometry(ui, true);
        assert!(state.note.desk.as_ref().unwrap().get_folded());
    }
    pub fn check_peek(&self) {
        let state = self.0.borrow();
        let desk = state.note.desk.as_ref().unwrap();
        assert!(desk.get_peek() && desk.get_excerpt().contains("再读一遍"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn work_area_respects_negative_origin_and_monitor_removal() {
        let r = [-1920, 0, 0, 1040];
        assert_eq!(
            fit(r, [-500, 900], [336, 316]),
            PhysicalPosition::new(-500, 724)
        );
        assert_eq!(
            fit(r, [5250, 800], [336, 316]),
            PhysicalPosition::new(-336, 724)
        );
    }
}
