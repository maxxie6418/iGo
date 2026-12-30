//! Native editors use UTF-16 positions. Only marked paragraphs need durable
//! anchors. Matching the unchanged edges handles insertions above a mark.
use super::{Page, State};
use crate::{
    App,
    platform::note_common::{Marker, RULE},
    storage::Marks,
};
use slint::ComponentHandle;
use std::collections::{HashMap, VecDeque};
#[derive(Default)]
pub(super) struct Track {
    pub data: Marks,
    pub(super) rows: Vec<(String, String)>,
    selected: usize,
    saved: Marks,
    pub blocked: bool,
    unlinked_pin: Option<String>,
}
fn key(text: &str) -> u64 {
    // Non-security checksum for matching a paragraph after a restart.
    text.bytes().fold(14695981039346656037u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(1099511628211)
    })
}
fn label(text: &str) -> String {
    let marker = Marker::parse(text);
    if matches!(marker, Marker::Task(true)) || text == RULE {
        return String::new();
    }
    text.trim_start_matches(marker.prefix().as_str())
        .trim()
        .chars()
        .take(240)
        .collect()
}
impl Track {
    pub fn unavailable() -> Self {
        Self {
            blocked: true,
            ..Default::default()
        }
    }
    fn new_id(&mut self) -> String {
        self.data.next = self.data.next.wrapping_add(1);
        format!("p{}", self.data.next)
    }
    pub fn new(data: Marks) -> Self {
        Self {
            saved: data.clone(),
            data,
            ..Default::default()
        }
    }
    fn update(&mut self, text: Vec<String>, index: usize) -> bool {
        let previous = self.selected;
        self.selected = index;
        let old = &self.rows;
        let first = old
            .iter()
            .zip(&text)
            .take_while(|(a, b)| a.1 == **b)
            .count();
        if first == text.len() && old.len() == text.len() {
            return false;
        }
        let n = text.len();
        // Resolve overlapping identical runs at the edit caret, then match
        // the unaffected suffix. Appends keep every existing ID.
        let first = if n < old.len() {
            first.min(previous.min(index))
        } else if n > old.len() {
            first.min(index)
        } else {
            first
        };
        let last = old[first..]
            .iter()
            .rev()
            .zip(text[first..].iter().rev())
            .take_while(|(a, b)| a.1 == **b)
            .count();
        let mut ids = vec![None; n];
        for i in 0..first {
            ids[i] = Some(old[i].0.clone())
        }
        for j in 1..=last {
            ids[n - j] = Some(old[old.len() - j].0.clone())
        }
        if old.is_empty() {
            // Reserve exact matches before considering moved anchors.
            let mut anchors = self.data.anchors.iter().collect::<Vec<_>>();
            anchors.sort_by_key(|(i, k, _)| !text.get(*i).is_some_and(|s| key(s) == *k));
            let mut used = std::collections::HashSet::new();
            for (i, k, id) in anchors {
                if !used.insert(id) {
                    continue;
                }
                if ids.get(*i).is_some_and(Option::is_none)
                    && text.get(*i).is_some_and(|s| key(s) == *k)
                {
                    ids[*i] = Some(id.clone());
                } else {
                    let mut matches = text.iter().enumerate().filter(|(_, s)| key(s) == *k);
                    if let Some((p, _)) = matches.next()
                        && matches.next().is_none()
                        && ids[p].is_none()
                    {
                        ids[p] = Some(id.clone());
                    }
                }
            }
        } else {
            let mut map: HashMap<&str, VecDeque<&str>> = HashMap::new();
            for (id, s) in &old[first..old.len() - last] {
                map.entry(s).or_default().push_back(id)
            }
            for i in first..n - last {
                ids[i] = map
                    .get_mut(text[i].as_str())
                    .and_then(VecDeque::pop_front)
                    .map(str::to_owned);
            }
            if old.len() - last == first + 1
                && first < n - last
                && !ids.iter().any(|v| v.as_ref() == Some(&old[first].0))
            {
                let pos = if text[first].is_empty() && first + 1 < n - last {
                    first + 1
                } else {
                    first
                };
                if ids[pos].is_none() {
                    ids[pos] = Some(old[first].0.clone());
                }
            }
        }
        self.rows = text
            .into_iter()
            .enumerate()
            .map(|(i, s)| (ids[i].take().unwrap_or_else(|| self.new_id()), s))
            .collect();
        true
    }
    fn pin_index(&self) -> Option<usize> {
        let id = self.data.pin.as_ref()?;
        self.rows.iter().position(|r| r.0 == *id)
    }
    fn clear(&mut self) {
        self.data.pin = None;
        self.data.quick = false;
        self.data.label.clear();
    }
}
impl State {
    pub(super) fn pin_display(&self, ui: &App) {
        ui.set_pin_label(if self.panel.note {
            self.marks.data.label.clone().into()
        } else {
            "".into()
        });
        ui.set_pin_tab(self.v2.pin_tab);
    }
    pub(super) fn flush_marks(&mut self) {
        if self.marks.blocked {
            return;
        }
        if self.marks.saved != self.marks.data {
            self.marks.saved = self.marks.data.clone();
            self.persist_marks();
        }
    }
    pub(super) fn sync_marks(&mut self, ui: &App) {
        let Some((text, index)) = self.note.editor.paragraphs() else {
            return;
        };
        let initial = self.marks.rows.is_empty();
        if initial {
            // A recovered RTF, marks and reminders can be from different saves.
            // Never allocate an ID that could point at a different paragraph.
            let data = &mut self.marks.data;
            for id in data
                .anchors
                .iter()
                .map(|a| &a.2)
                .chain(data.pin.iter())
                .chain(self.reminders.items.iter().map(|r| &r.id))
            {
                if let Some(n) = id.strip_prefix('p').and_then(|v| v.parse::<u64>().ok()) {
                    data.next = data.next.max(n);
                }
            }
        }
        if self.marks.update(text, index) && !self.marks.blocked {
            if initial && self.marks.pin_index().is_none() {
                self.marks.unlinked_pin = self.marks.data.pin.clone();
            }
            let eligible = self
                .marks
                .rows
                .iter()
                .filter_map(|(id, s)| {
                    let value = label(s);
                    (!value.is_empty()).then(|| (id.clone(), value))
                })
                .collect::<Vec<_>>();
            self.reconcile_reminders(ui, &eligible, initial);
        }
        let m = &mut self.marks;
        let mut pin = m.pin_index();
        let caption = pin.map(|i| label(&m.rows[i].1)).unwrap_or_default();
        if caption.is_empty() {
            pin = None;
            if m.unlinked_pin != m.data.pin {
                m.clear()
            }
        } else {
            m.data.label = caption;
        }
        let id = m.rows.get(index).map(|r| r.0.clone()).unwrap_or_default();
        self.show_note_pin(ui, pin, index);
        ui.set_note_reminded(self.has_reminder(&id));
        self.pin_display(ui);
    }
    fn collect_anchors(&mut self, extra: Option<&str>) {
        let preserved = self
            .marks
            .data
            .anchors
            .iter()
            .filter(|(_, _, id)| {
                self.marks.data.pin.as_ref() == Some(id)
                    && self.marks.unlinked_pin.as_ref() == Some(id)
                    || self.reminders.unlinked.contains(id)
            })
            .cloned()
            .collect::<Vec<_>>();
        self.marks.data.anchors = self
            .marks
            .rows
            .iter()
            .enumerate()
            .filter(|(_, (id, _))| {
                self.marks.data.pin.as_ref() == Some(id)
                    || Some(id.as_str()) == extra
                    || self.has_reminder(id)
            })
            .map(|(i, (id, text))| (i, key(text), id.clone()))
            .chain(preserved)
            .collect();
    }
    pub(super) fn update_anchors(&mut self) {
        self.collect_anchors(None);
        self.flush_marks();
    }
    fn set_pin(&mut self, ui: &App, id: String, quick: bool) {
        let previous = self.marks.pin_index();
        let mut moved = false;
        if self.marks.data.quick
            && let Some(i) = previous
            && self.marks.rows[i].0 != id
            && Marker::parse(&self.marks.rows[i].1) == Marker::None
        {
            self.note.editor.make_task(i);
            self.note_changed(ui);
            moved = true;
        }
        self.marks.data.pin = Some(id);
        self.marks.data.quick = quick;
        // Only retiring an old quick note moves the selection away from the target.
        if moved && let Some(i) = self.marks.pin_index() {
            self.note.editor.go_to(i);
        }
        self.sync_marks(ui);
        self.save_note(ui);
        self.update_anchors();
    }
    pub(super) fn special_format(&mut self, ui: &App, op: &str) -> bool {
        if !matches!(op, "pin" | "reminder") {
            return false;
        }
        if self.marks.blocked {
            self.toast(ui, "便签标记暂不可用，已保留原文件");
            return true;
        }
        if self.note.editor.paragraphs().is_none() {
            self.toast(ui, "请先完成输入法组字");
            return true;
        }
        self.sync_marks(ui);
        let Some((id, text)) = self.marks.rows.get(self.marks.selected).cloned() else {
            return true;
        };
        let title = label(&text);
        if title.is_empty() {
            self.toast(ui, "请选择有文字且未完成的段落");
            return true;
        }
        if op == "reminder" {
            self.save_note(ui);
            self.collect_anchors(Some(&id));
            self.flush_marks();
            self.edit_reminder(ui, id, title);
        } else if self.marks.data.pin.as_ref() == Some(&id) {
            self.unpin(ui);
        } else {
            self.set_pin(ui, id, false);
        }
        true
    }
    pub(super) fn unpin(&mut self, ui: &App) {
        self.marks.clear();
        self.show_note_pin(ui, None, self.marks.selected);
        self.pin_display(ui);
        self.flush_marks();
        if self.page == Page::Home {
            self.render(ui, true);
        }
    }
    pub(super) fn reveal_paragraph(&mut self, ui: &App, id: &str) {
        if !self.panel.note {
            self.toast(ui, "请先启用便签");
            return;
        }
        if ui.get_detached() {
            self.focus_desk(ui);
        } else {
            if !ui.window().is_visible() {
                self.show(ui);
            }
            if self.page != Page::Note {
                self.change(ui, Page::Note);
            }
            self.show_note(ui, true);
        }
        if let Some(i) = self.marks.rows.iter().position(|r| r.0 == id) {
            self.note.editor.go_to(i);
            self.note_selection(ui);
        } else {
            self.toast(ui, "未找到原段落");
        }
    }
    pub(super) fn line_parts<'a>(&self, raw: &'a str) -> (bool, &'a str) {
        let source = raw.trim();
        let first = source.chars().next().unwrap_or_default();
        let pin = super::shortcuts::normalize(first).to_string() == self.v2.prefixes[4];
        let value = if pin {
            source[first.len_utf8()..].trim()
        } else {
            source
        };
        (pin, value)
    }
    pub(super) fn add_line(&mut self, ui: &App, raw: &str, home: bool) {
        let (pin, value) = self.line_parts(raw);
        if !home || pin {
            self.append_line(ui, value, pin, home);
        }
    }

    pub(super) fn quick_note(&mut self, ui: &App, timer: bool) {
        if ui.get_composing()
            || ui.get_blank()
            || !matches!(
                self.page,
                Page::Home | Page::Files | Page::All | Page::Translation | Page::Note
            )
        {
            return;
        }
        let query = ui.get_query();
        let (_, value) = self.line_parts(&query);
        if timer {
            if self.valid_line(ui, value, true) {
                self.query_reminder(ui, value);
            }
        } else {
            self.append_line(ui, value, true, self.page != Page::Note);
        }
    }

    fn valid_line(&self, ui: &App, value: &str, marked: bool) -> bool {
        if value.is_empty()
            || value.contains(['\r', '\n', '\0', '\u{fffc}'])
            || label(value).is_empty()
            || value.len() > 16384
        {
            self.toast(ui, "请输入一行有效便签内容");
            return false;
        }
        if !self.panel.note {
            self.toast(ui, "请先启用便签");
            return false;
        }
        if marked && self.marks.blocked {
            self.toast(ui, "便签标记暂不可用，已保留原文件");
            return false;
        }
        true
    }

    pub(super) fn append_line(
        &mut self,
        ui: &App,
        value: &str,
        pin: bool,
        home: bool,
    ) -> Option<String> {
        if !self.valid_line(ui, value, pin || home) {
            return None;
        }
        let origin = self.page;
        let raw = ui.get_query();
        let detached = ui.get_detached();
        if home && !detached {
            self.change(ui, Page::Note);
        }
        if !self.note.ready || !ui.get_note_error().is_empty() {
            if home {
                self.change(ui, origin);
                self.replace_input(ui, &raw);
                self.render(ui, false);
            }
            self.toast(ui, "便签读取失败，未追加文字");
            return None;
        }
        if let Err(e) = self.note.editor.append(value) {
            if home {
                self.change(ui, origin);
                self.replace_input(ui, &raw);
                self.render(ui, false);
            }
            self.toast(ui, &e);
            return None;
        }
        self.note_changed(ui);
        let id = self.marks.rows.last().map(|row| row.0.clone());
        if pin && let Some(id) = &id {
            self.set_pin(ui, id.clone(), true);
        }
        self.save_note(ui);
        if home {
            self.change(ui, Page::Home);
        } else {
            self.replace_input(ui, "");
            ui.invoke_activate();
        }
        id
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duplicate_insertion_and_removal_at_caret() {
        let mut m = Track::default();
        m.update(vec!["甲".into(), "甲".into()], 0);
        m.data.pin = Some(m.rows[1].0.clone());
        m.update(vec!["甲".into()], 0);
        assert_eq!(m.pin_index(), Some(0));
        m.update(vec!["甲".into(), "甲".into()], 0);
        assert_eq!(m.pin_index(), Some(1));
    }
    #[test]
    fn duplicates_reorder_and_split() {
        let mut t = Track::default();
        t.update(["甲", "乙", "甲", "结尾"].map(String::from).into(), 2);
        t.data.pin = Some(t.rows[2].0.clone());
        t.update(["乙", "甲", "甲", "结尾"].map(String::from).into(), 1);
        assert_eq!(t.pin_index(), Some(2));
        t.update(["乙", "甲", "", "甲", "结尾"].map(String::from).into(), 3);
        assert_eq!(t.pin_index(), Some(3));
        t.update(
            ["乙", "甲", "", "甲开会", "结尾"].map(String::from).into(),
            3,
        );
        assert_eq!(t.pin_index(), Some(3));
        assert_eq!(label("☐ 事务"), "事务");
        assert!(label(RULE).is_empty());
    }
    #[test]
    fn edits_follow_body_and_reopen() {
        let mut m = Track::default();
        m.update(vec!["first".into(), "开会".into()], 1);
        m.data.pin = Some(m.rows[1].0.clone());
        m.update(vec!["插入".into(), "first".into(), "开会".into()], 2);
        assert_eq!(m.pin_index(), Some(2));
        m.update(vec!["插入".into(), "first".into(), "会议改时".into()], 2);
        assert_eq!(m.pin_index(), Some(2));
        m.data
            .anchors
            .push((2, key(&m.rows[2].1), m.rows[2].0.clone()));
        let mut saved = Track::new(m.data);
        saved.update(vec!["first".into(), "会议改时".into()], 1);
        assert_eq!(saved.pin_index(), Some(1));
        saved.update(vec!["first".into()], 0);
        assert_eq!(saved.pin_index(), None);
        assert_eq!(label("☑ 已完成"), "");
        assert_eq!(label("☐ 跟进"), "跟进");
    }
}
