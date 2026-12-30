//! Per-paragraph local reminders. A single timer survives launcher concealment.
//! Popup actions are routed through the resident command path, even when hidden.
use super::State;
use crate::{
    App, Palette, ReminderSheet,
    platform::{reminder_time as clock, window},
    storage::{Reminder, Store},
};
use slint::{ComponentHandle, Timer, TimerMode};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn excerpt(text: &str) -> String {
    text.trim()
        .chars()
        .take(160)
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .collect()
}
fn countdown(at: u64, t: u64) -> String {
    let s = at.saturating_sub(t);
    match s {
        0 => "已到时".into(),
        1..3600 => format!("{:02}:{:02}", s / 60, s % 60),
        3600..86400 => format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60),
        _ => format!("{} 天 {} 时", s / 86400, s / 3600 % 24),
    }
}
fn evening(t: u64) -> Option<u64> {
    let date = clock::format(t)?;
    clock::parse(&format!("{} 18:00", &date[..10])).filter(|at| *at > t)
}
fn selected_time(op: &str, prior: u64, t: u64, input: &str) -> Option<u64> {
    match op {
        "5" | "15" | "30" | "60" => prior.max(t).checked_add(op.parse::<u64>().ok()? * 60),
        "evening" => evening(t),
        "save" => clock::parse(input).filter(|at| *at > t),
        _ => None,
    }
}
struct Popup {
    sheet: ReminderSheet,
    target: Reminder,
    draft: Option<String>,
    anchor: Option<[f32; 2]>,
    alert: bool,
}
fn beside([x, y]: [i32; 2], [w, h]: [i32; 2], gap: i32, top: i32, y_max: i32) -> (i32, i32) {
    let above = y - gap - h;
    let below = y + gap;
    (
        x - w / 2,
        if below <= y_max || (above < top && below - y_max < top - above) {
            below
        } else {
            above
        },
    )
}
impl Popup {
    fn place(&self, owner: &slint::Window, anchor: Option<[f32; 2]>) {
        let host = self.sheet.window();
        let [left, top, right, bottom] = window::desk_area(owner);
        let margin = (16. * host.scale_factor()) as i32;
        let x_max = (right - host.size().width as i32 - margin).max(left);
        let y_max = (bottom - host.size().height as i32 - margin).max(top);
        let (x, y) = if self.alert {
            (x_max, y_max)
        } else if let Some([x, y]) = anchor {
            let origin = owner.position();
            let scale = owner.scale_factor();
            beside(
                [
                    origin.x + (x * scale).round() as i32,
                    origin.y + (y * scale).round() as i32,
                ],
                [host.size().width as i32, host.size().height as i32],
                (18. * scale).round() as i32,
                top,
                y_max,
            )
        } else if owner.is_visible() {
            let origin = owner.position();
            (
                origin.x + (owner.size().width as i32 - host.size().width as i32) / 2,
                origin.y + (owner.size().height as i32 - host.size().height as i32) / 2,
            )
        } else {
            ((left + x_max) / 2, (top + y_max) / 2)
        };
        host.set_position(slint::PhysicalPosition::new(
            x.clamp(left, x_max),
            y.clamp(top, y_max),
        ));
        #[cfg(windows)]
        window::round_sheet(&self.sheet);
    }
    fn refresh(&self, t: u64) {
        let Popup { target, sheet, .. } = self;
        let expired = target.at != 0 && target.at <= t;
        sheet.set_excerpt(target.text.as_str().into());
        sheet.set_evening(evening(t).is_some());
        sheet.set_due(expired);
        if target.at != 0 {
            let when = clock::format(target.at)
                .map(|stamp| {
                    format!(
                        "{}月{}日 {}",
                        stamp[5..7].trim_start_matches('0'),
                        stamp[8..10].trim_start_matches('0'),
                        &stamp[11..],
                    )
                })
                .unwrap_or_default();
            let from = if expired { "现在" } else { "原定时间" };
            sheet.set_current(format!("原定 {when} · 从{from}延后").into());
        }
    }
}
impl Drop for Popup {
    fn drop(&mut self) {
        let _ = self.sheet.hide();
    }
}
#[derive(Default)]
pub(super) struct Schedule {
    pub(super) items: Vec<Reminder>,
    timer: Timer,
    popup: Option<Popup>,
    dismissed: HashSet<String>,
    pub(super) unlinked: HashSet<String>,
    blocked: bool,
    sequence: u64,
}
impl Schedule {
    pub(super) fn material(&self, ui: &App, requested: bool) {
        if let Some(p) = &self.popup {
            let palette = p.sheet.global::<Palette>();
            let dark = ui.global::<Palette>().get_dark();
            palette.set_dark(dark);
            #[cfg(windows)]
            palette.set_frost(window::popup_frost(&p.sheet, requested));
            #[cfg(target_os = "macos")]
            palette.set_frost(window::set_material(p.sheet.window(), requested));
        }
    }
    pub(super) fn load(store: &Store, warning: &mut String) -> Self {
        let mut schedule = Self::default();
        match store.load_reminders() {
            Ok((mut items, msg)) => {
                items.sort_by_key(|item| item.at);
                schedule.items = items;
                warning.push_str(&msg);
            }
            Err(e) => {
                schedule.blocked = true;
                warning.push_str(&e);
            }
        }
        schedule
    }
    fn due(&self, t: u64) -> Option<&Reminder> {
        self.items
            .iter()
            .find(|r| r.at <= t && !self.dismissed.contains(&r.id))
    }
    fn reconcile(&mut self, paragraphs: &[(String, String)]) -> bool {
        let rows: HashMap<_, _> = paragraphs
            .iter()
            .enumerate()
            .map(|(i, (id, text))| (id, (i, text)))
            .collect();
        let previous = self.items.clone();
        self.items.retain_mut(|entry| {
            let Some((_, text)) = rows.get(&entry.id) else {
                return self.unlinked.contains(&entry.id);
            };
            entry.text = excerpt(text);
            !entry.text.is_empty()
        });
        self.items
            .sort_by_key(|entry| (entry.at, rows.get(&entry.id).map_or(usize::MAX, |r| r.0)));
        self.dismissed
            .retain(|id| rows.contains_key(id) || self.unlinked.contains(id));
        if let Some(p) = self.popup.as_mut().filter(|p| p.draft.is_none()) {
            if let Some((_, text)) = rows.get(&p.target.id) {
                p.target.text = excerpt(text)
            } else if !self.unlinked.contains(&p.target.id) {
                self.popup = None;
            }
        }
        previous != self.items
    }
    fn open(
        &mut self,
        ui: &App,
        target: Reminder,
        alert: bool,
    ) -> Result<(), slint::PlatformError> {
        self.popup = None;
        let sheet = ReminderSheet::new()?;
        let t = now();
        sheet
            .global::<Palette>()
            .set_dark(ui.global::<Palette>().get_dark());
        sheet.set_alert(alert);
        sheet.set_existing(target.at != 0);
        sheet.set_deadline(
            clock::format(if target.at > t { target.at } else { t + 1800 })
                .unwrap_or_default()
                .into(),
        );
        self.sequence = self.sequence.wrapping_add(1);
        let seq = self.sequence;
        let weak = ui.as_weak();
        // Defer disposal until after Slint has finished dispatching the click.
        let dispatch = move |op: &str| {
            let name = format!("alarm:{seq}:{op}");
            let _ = weak.upgrade_in_event_loop(move |ui| ui.invoke_command(name.into()));
        };
        let close = dispatch.clone();
        sheet.on_action(move |op| dispatch(&op));
        sheet.window().on_close_requested(move || {
            close("dismiss");
            slint::CloseRequestResponse::KeepWindowShown
        });
        let popup = Popup {
            target,
            draft: None,
            anchor: None,
            sheet,
            alert,
        };
        popup.refresh(t);
        #[cfg(target_os = "macos")]
        if alert {
            window::unhide_for_reminder();
        }
        #[cfg(windows)]
        window::watch_sheet(&popup.sheet);
        popup.sheet.show()?;
        self.popup = Some(popup);
        Ok(())
    }
}
impl State {
    pub(super) fn has_reminder(&self, id: &str) -> bool {
        self.reminders.items.iter().any(|r| r.id == id)
    }
    pub(super) fn reconcile_reminders(
        &mut self,
        ui: &App,
        paragraphs: &[(String, String)],
        initial: bool,
    ) {
        if self.reminders.items.is_empty() && self.reminders.popup.is_none() {
            return;
        }
        if initial {
            let ids = self
                .marks
                .rows
                .iter()
                .map(|row| &row.0)
                .collect::<HashSet<_>>();
            let s = &mut self.reminders;
            s.unlinked = s
                .items
                .iter()
                .filter(|r| !ids.contains(&r.id))
                .map(|r| r.id.clone())
                .collect();
            if !s.unlinked.is_empty() {
                self.toast(ui, "部分提醒未找到原段落，已保留原提醒");
            }
        }
        if self.reminders.reconcile(paragraphs) {
            self.persist_reminders();
        }
        self.refresh_reminders(ui);
    }
    pub(super) fn first_reminder(&mut self, ui: &App) {
        if let Some(first) = self.reminders.items.first().cloned() {
            self.open_editor(
                ui,
                Some(first.id),
                &first.text,
                Some([ui.get_reminder_x(), ui.get_reminder_y()]),
            );
        }
    }
    pub(super) fn query_reminder(&mut self, ui: &App, value: &str) {
        self.open_editor(ui, None, value, None);
    }

    pub(super) fn edit_reminder(&mut self, ui: &App, id: String, text: String) {
        if id.is_empty() || text.trim().is_empty() {
            self.toast(ui, "请把光标放在要提醒的文字中");
            return;
        }
        self.open_editor(ui, Some(id), &text, None);
    }

    fn open_editor(
        &mut self,
        ui: &App,
        existing: Option<String>,
        text: &str,
        anchor: Option<[f32; 2]>,
    ) {
        let draft = existing.is_none();
        let id = existing.unwrap_or_default();
        if self.reminders.blocked {
            self.toast(ui, "提醒文件不可用，已保留原件");
            return;
        }
        let at = self
            .reminders
            .items
            .iter()
            .find(|r| r.id == id)
            .map_or(0, |r| r.at);
        let entry = Reminder {
            id,
            text: excerpt(text),
            at,
        };
        if self.reminders.open(ui, entry, false).is_err() {
            self.toast(ui, "无法打开提醒设置");
        } else {
            self.reminders.material(ui, self.v2.frost);
            if let Some(p) = &mut self.reminders.popup {
                p.draft = draft.then(|| text.to_owned());
                p.anchor = anchor;
            }
            let owner = if draft || anchor.is_some() {
                ui.window()
            } else {
                self.desk_window().unwrap_or(ui.window())
            };
            if let Some(p) = &self.reminders.popup {
                p.place(owner, anchor);
            }
        }
        self.refresh_reminders(ui);
    }
    pub(super) fn reminder_action(&mut self, ui: &App, message: &str) {
        #[cfg(windows)]
        if let Some(args) = message.strip_prefix("main-edit:") {
            let mut parts = args.splitn(3, ':');
            if self.panel.note
                && let (Some(x), Some(y), Some(id)) = (parts.next(), parts.next(), parts.next())
                && let (Ok(x), Ok(y)) = (x.parse::<i32>(), y.parse::<i32>())
                && let Some(item) = self.reminders.items.iter().find(|r| r.id == id).cloned()
            {
                let scale = ui.window().scale_factor();
                self.open_editor(
                    ui,
                    Some(item.id),
                    &item.text,
                    Some([x as f32 / scale, y as f32 / scale]),
                );
            }
            return;
        }
        if let Some(id) = message.strip_prefix("edit:") {
            if self.panel.note
                && let Some(item) = self.reminders.items.iter().find(|r| r.id == id).cloned()
            {
                self.edit_reminder(ui, item.id, item.text);
            }
            return;
        }
        if message == "tick" {
            self.refresh_reminders(ui);
            return;
        }
        let Some((seq, op)) = message.split_once(':') else {
            return;
        };
        if seq.parse::<u64>().ok() != Some(self.reminders.sequence) {
            return;
        }
        let Some(p) = self.reminders.popup.as_ref() else {
            return;
        };
        #[cfg(windows)]
        if op == "frame" {
            self.reminders.material(ui, self.v2.frost);
            if p.anchor.is_some() {
                p.place(ui.window(), p.anchor);
            } else {
                window::round_sheet(&p.sheet);
            }
            return;
        }
        let mut entry = p.target.clone();
        let alert = p.alert;
        let t = now();
        if matches!(op, "dismiss" | "open") {
            if alert {
                self.reminders.dismissed.insert(entry.id.clone());
            }
            self.reminders.popup = None;
            if op == "open" {
                self.reveal_paragraph(ui, &entry.id);
            }
        } else {
            if op != "remove" {
                let Some(at) = selected_time(op, entry.at, t, &p.sheet.get_deadline()) else {
                    p.sheet
                        .set_error("请输入未来时间，如 2030-08-05 14:30".into());
                    return;
                };
                entry.at = at;
            }
            // A timer from the query is a draft until a valid deadline is chosen.
            // Closing the sheet must not append an orphaned note.
            let draft = p.draft.clone();
            self.reminders.popup = None;
            if let Some(value) = draft {
                if op == "remove"
                    || ui.get_composing()
                    || self.line_parts(&ui.get_query()).1 != value
                {
                    self.toast(ui, "输入已改变，请重新设置计时");
                    return;
                }
                let Some(id) = self.append_line(ui, &value, false, true) else {
                    return;
                };
                entry.id = id;
            }
            self.reminders.dismissed.remove(&entry.id);
            if op == "remove" {
                self.reminders.unlinked.remove(&entry.id);
            }
            self.reminders.items.retain(|r| r.id != entry.id);
            if op != "remove" {
                self.reminders.items.push(entry);
                self.reminders.items.sort_by_key(|r| r.at);
            }
            self.persist_reminders();
            self.note_selection(ui);
            if self.note.ready {
                self.update_anchors();
            }
        }
        self.refresh_reminders(ui);
    }
    pub(super) fn conceal_reminder_editor(&mut self, ui: &App) {
        if !ui.get_detached() && self.reminders.popup.as_ref().is_some_and(|p| !p.alert) {
            self.reminders.popup = None;
            self.refresh_reminders(ui);
        }
    }
    #[cfg(target_os = "macos")]
    pub(super) fn reminder_visible(&self) -> bool {
        self.reminders.popup.is_some()
    }
    pub(super) fn refresh_reminders(&mut self, ui: &App) {
        let t = now();
        let s = &mut self.reminders;
        s.timer.stop();
        if self.note.ready && (ui.window().is_visible() || ui.get_detached()) {
            let mut clocks = Vec::new();
            if !s.items.is_empty() && self.panel.note {
                let mut offset = 0;
                let times: HashMap<_, _> = s.items.iter().map(|r| (&r.id, r.at)).collect();
                for (id, text) in &self.marks.rows {
                    if let Some(at) = times.get(id) {
                        clocks.push((offset, id.clone(), countdown(*at, t)));
                    }
                    if clocks.len() == times.len() {
                        break;
                    }
                    offset += text.encode_utf16().count() + 1;
                }
            }
            self.note.editor.set_clocks(clocks);
        }
        let first = s.items.first().filter(|_| self.panel.note);
        ui.set_reminder_countdown(
            first.map_or_else(Default::default, |r| countdown(r.at, t).into()),
        );
        ui.set_reminder_due(first.is_some_and(|r| r.at <= t));
        ui.set_reminder_excerpt(first.map_or_else(Default::default, |r| r.text.as_str().into()));
        if !self.panel.note {
            s.popup = None;
            return;
        }
        if let Some(p) = s.popup.as_ref() {
            p.sheet
                .global::<Palette>()
                .set_dark(ui.global::<Palette>().get_dark());
            p.refresh(t);
        }
        if s.popup.is_none()
            && let Some(r) = s.due(t).cloned()
        {
            if s.open(ui, r, true).is_err() {
                let weak = ui.as_weak();
                s.timer
                    .start(TimerMode::SingleShot, Duration::from_secs(10), move || {
                        if let Some(ui) = weak.upgrade() {
                            ui.invoke_command("alarm:tick".into());
                        }
                    });
                self.toast(ui, "提醒窗口不可用，请点击已到时查看");
                return;
            }
            s.material(ui, self.v2.frost);
            if let Some(p) = &s.popup {
                p.place(ui.window(), None);
            }
        }
        if let Some(next) = s.items.iter().find(|r| r.at > t) {
            // No ticking with no pending deadline. Recheck the wall clock on wake.
            let delay = if ui.window().is_visible() || ui.get_detached() {
                1
            } else {
                (next.at - t).min(30)
            };
            let weak = ui.as_weak();
            s.timer.start(
                TimerMode::SingleShot,
                Duration::from_secs(delay),
                move || {
                    if let Some(ui) = weak.upgrade() {
                        ui.invoke_command("alarm:tick".into())
                    }
                },
            );
        }
    }
}

#[cfg(test)]
impl super::Controller {
    #[allow(dead_code)]
    pub fn fixture_timer_position(&self, ui: &App) {
        let s = self.0.borrow();
        let p = s
            .reminders
            .popup
            .as_ref()
            .expect("timer button opens editor");
        assert_eq!(p.target.text, "取快递");
        assert!(p.draft.is_none() && !p.alert);
        let w = p.sheet.window();
        let origin = ui.window().position();
        let scale = ui.window().scale_factor();
        let x = origin.x + (ui.get_reminder_x() * scale).round() as i32;
        let y = origin.y + (ui.get_reminder_y() * scale).round() as i32;
        let pos = w.position();
        let bottom = pos.y + w.size().height as i32;
        assert!((pos.x..pos.x + w.size().width as i32).contains(&x));
        assert!(
            ((pos.y - y).abs().min((bottom - y).abs()) as f32 - 18. * scale).abs() < 4.,
            "button {x} {y}, sheet {pos:?} bottom {bottom}"
        );
    }
    #[allow(dead_code)]
    pub fn fixture_timer(&self, ui: &App, op: &str) {
        let s = self.0.borrow();
        let popup = s.reminders.popup.as_ref().unwrap();
        assert!(popup.draft.is_some());
        let seq = s.reminders.sequence;
        drop(s);
        ui.invoke_command(format!("alarm:{seq}:{op}").into());
    }
}

#[cfg(all(test, target_os = "macos"))]
#[allow(dead_code)]
impl super::Controller {
    pub fn fixture_due(&self, ui: &App) {
        assert!(!ui.window().is_visible());
        self.0.borrow_mut().reminders.items[0].at = now() - 1;
        ui.invoke_command("alarm:tick".into());
    }
    pub fn fixture_check_alert(&self, ui: &App) {
        assert!(!ui.window().is_visible());
        let state = self.0.borrow();
        let p = state.reminders.popup.as_ref().unwrap();
        assert!(p.alert && p.sheet.window().is_visible());
        assert_eq!(p.target.text, "再读一遍");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timer_follows_button_across_work_areas() {
        assert_eq!(beside([-500, 120], [300, 200], 18, 0, 700), (-650, 138));
        assert_eq!(beside([500, 800], [450, 300], 27, 0, 600), (275, 473));
    }
    #[test]
    fn delay_from_deadline_or_current_instant() {
        assert_eq!(selected_time("5", 2000, 1000, ""), Some(2300));
        assert_eq!(selected_time("5", 1000, 2000, ""), Some(2300));
        assert_eq!(selected_time("60", 0, 1000, ""), Some(4600));
        let at = clock::parse("2030-05-10 12:30").unwrap();
        assert_eq!(selected_time("save", at, at, "2030-05-10 12:30"), None);
        assert_eq!(
            selected_time("save", at, at, "2030-05-10 12:31"),
            Some(at + 60)
        );
        assert_eq!(evening(at), Some(at + 19800));
        assert_eq!(evening(at + 19800), None);
        assert_eq!(countdown(100, 130), "已到时");
        assert_eq!(countdown(130, 100), "00:30");
        assert_eq!(countdown(3600, 0), "01:00:00");
    }
    #[test]
    fn recovered_reminder_survives_mismatched_note_and_is_not_reassigned() {
        let mut s = Schedule::default();
        s.items.push(Reminder {
            id: "p9".into(),
            text: "原文".into(),
            at: 100,
        });
        s.unlinked.insert("p9".into());
        assert!(!s.reconcile(&[("p10".into(), "不同段落".into())]));
        assert_eq!(s.due(101).unwrap().text, "原文");
        s.dismissed.insert("p9".into());
        s.reconcile(&[]);
        assert!(s.due(200).is_none());
    }
    #[test]
    fn simultaneous_deadlines_follow_document_order_and_keep_edits() {
        let mut s = Schedule::default();
        for key in ["A", "B", "C"] {
            s.items.push(Reminder {
                id: key.into(),
                text: key.into(),
                at: 123,
            });
        }
        assert!(s.reconcile(&[("B".into(), "新文字".into()), ("A".into(), "旧文字".into())]));
        assert_eq!(s.items.len(), 2);
        assert!(s.due(122).is_none());
        assert_eq!(s.due(123).unwrap().text, "新文字");
        s.dismissed.insert("B".into());
        assert_eq!(s.due(123).unwrap().id, "A");
        assert!(s.reconcile(&[]));
        assert!(s.due(124).is_none());
        assert!(s.dismissed.is_empty());
    }
}
