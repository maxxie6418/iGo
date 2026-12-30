//! User bindings are applied only after an explicit save. Native hotkeys are
//! reserved before releasing the old registration.
use super::State;
use crate::{App, OptionRow, storage::Interaction};
use slint::platform::Key;

const LABELS: [&str; 14] = [
    "打开设置",
    "刷新当前搜索",
    "切换模式",
    "选择模式",
    "聚焦播放键",
    "网页搜索",
    "文件预览",
    "呼出或收起",
    "文件搜索前缀",
    "仅文件夹前缀",
    "翻译前缀",
    "AI 对话前缀",
    "置顶便签前缀",
    "便签前缀",
];
const GLOBAL: usize = 7;
const PREFIX: usize = 8;
const CHAT_PREFIX: usize = PREFIX + 3;
const NOTE_PREFIX: usize = PREFIX + 5;

pub(super) fn chord(ch: char, ctrl: bool, shift: bool, alt: bool) -> Option<String> {
    let mut name = String::new();
    if ctrl {
        name.push_str("Ctrl+");
    }
    if alt {
        name.push_str("Alt+");
    }
    if shift {
        name.push_str("Shift+");
    }
    if ch == ' ' {
        name.push_str("Space")
    } else if ch == char::from(Key::Return) {
        name.push_str("Enter")
    } else if ch == char::from(Key::Tab) {
        name.push_str("Tab")
    } else if let Some(i) = [
        Key::F1,
        Key::F2,
        Key::F3,
        Key::F4,
        Key::F5,
        Key::F6,
        Key::F7,
        Key::F8,
        Key::F9,
        Key::F10,
        Key::F11,
        Key::F12,
    ]
    .iter()
    .position(|k| char::from(*k) == ch)
    {
        name.push_str(&format!("F{}", i + 1));
    } else if ch.is_ascii_alphanumeric() && (ctrl || alt) {
        name.push(ch.to_ascii_uppercase())
    } else {
        return None;
    }
    Some(name)
}

pub(super) fn normalize(ch: char) -> char {
    if ('！'..='～').contains(&ch) {
        char::from_u32(ch as u32 - 0xfee0).unwrap_or(ch)
    } else {
        ch
    }
}
fn valid_prefixes(values: &[String; 5]) -> bool {
    values.iter().enumerate().all(|(i, s)| {
        if i == 1 && s == &values[0].repeat(2) {
            return true;
        }
        s.len() == 1
            && s.as_bytes()[0].is_ascii_punctuation()
            && !values[..i].contains(s)
            && !(i != 0 && values[0] == "/" && s == "\\")
    })
}
impl State {
    fn default_note_prefix(&self) -> &'static str {
        ["@", "?", "~", "%", "&", "^", ";"]
            .into_iter()
            .find(|token| {
                !self
                    .v2
                    .prefixes
                    .iter()
                    .enumerate()
                    .any(|(i, p)| (i != 3 || self.chat_available) && p.as_str() == *token)
            })
            .unwrap_or("@")
    }
    pub(super) fn note_prefix(&self) -> &str {
        self.v2
            .note_prefix
            .as_deref()
            .unwrap_or_else(|| self.default_note_prefix())
    }
    fn binding_value(&self, i: usize) -> &str {
        match i {
            GLOBAL => self.v2.hotkey.as_deref().unwrap_or(&self.prefs.shortcut),
            NOTE_PREFIX => self.note_prefix(),
            PREFIX.. => &self.v2.prefixes[i - PREFIX],
            _ => &self.v2.keys[i],
        }
    }
    pub(super) fn shortcut_settings(&self) -> Vec<OptionRow> {
        [7, 0, 1, 2, 3, 4, 5, 6, 8, 9, 10, 11, 13, 12]
            .into_iter()
            .filter(|i| *i != CHAT_PREFIX || self.chat_available)
            .map(|i| OptionRow {
                id: format!("key-{i}").into(),
                label: LABELS[i].into(),
                value: self.binding_value(i).into(),
                detail: true,
                ..Default::default()
            })
            .collect()
    }
    pub(super) fn shortcut_option(&mut self, ui: &App, key: &str) {
        let Some(i) = key
            .strip_prefix("key-")
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|i| *i < LABELS.len() && (*i != CHAT_PREFIX || self.chat_available))
        else {
            return;
        };
        ui.set_binding_id(i as i32);
        ui.set_binding_title(LABELS[i].into());
        ui.set_binding_value(self.binding_value(i).into());
        ui.set_binding_error("".into());
        ui.invoke_activate();
    }
    fn validate_binding(&self, i: usize, name: &str) -> Result<Interaction, String> {
        let mut next = self.v2.clone();
        if i >= PREFIX {
            if i == PREFIX && next.prefixes[1] == next.prefixes[0].repeat(2) {
                next.prefixes[1] = name.repeat(2);
            }
            if i == NOTE_PREFIX {
                next.note_prefix = Some(name.to_owned());
            } else {
                next.prefixes[i - PREFIX] = name.to_owned();
            }
            let note = next
                .note_prefix
                .as_deref()
                .unwrap_or_else(|| self.note_prefix());
            let mut checked = next.prefixes.clone();
            if !self.chat_available {
                checked[3] = note.to_owned();
            }
            if !valid_prefixes(&checked)
                || (self.chat_available
                    && (checked.iter().any(|p| p == note)
                        || note.len() != 1
                        || !note.as_bytes()[0].is_ascii_punctuation()
                        || (checked[0] == "/" && note == "\\")))
            {
                return Err("前缀重复或不是单个标点".into());
            }
        } else {
            if name.rsplit('+').next() == Some("F2")
                || matches!(
                    name,
                    "Ctrl+N"
                        | "Ctrl+F"
                        | "Ctrl+L"
                        | "Space"
                        | "Enter"
                        | "Shift+Enter"
                        | "Shift+Space"
                        | "Shift+Tab"
                        | "Ctrl+Q"
                        | "Ctrl+W"
                        | "Ctrl+D"
                        | "Ctrl+Shift+E"
                        | "Ctrl+Shift+S"
                        | "Ctrl+C"
                        | "Ctrl+A"
                        | "Ctrl+X"
                        | "Ctrl+Z"
                        | "Ctrl+Y"
                        | "Ctrl+B"
                        | "Ctrl+I"
                        | "Ctrl+V"
                        | "Ctrl+Enter"
                        | "Ctrl+Shift+Enter"
                        | "Alt+F4"
                        | "Shift+F10"
                )
            {
                return Err("与系统或编辑操作冲突".into());
            }
            if let Some(j) = (0..PREFIX)
                .find(|j| *j != i && self.binding_value(*j).replace("Option+", "Alt+") == name)
            {
                return Err(format!("已用于「{}」", LABELS[j]));
            }
            if i == GLOBAL {
                if crate::platform::hotkeys::parse(name).is_none() {
                    return Err("请使用 Ctrl 或 Alt 加字母、数字或空格".into());
                }
                next.hotkey = Some(name.to_owned())
            } else {
                next.keys[i] = name.to_owned()
            }
        }
        Ok(next)
    }
    pub(super) fn binding_action(&mut self, ui: &App, action: &str) {
        if ui.get_binding_title().is_empty() {
            return;
        }
        let i = ui.get_binding_id() as usize;
        if action == "reset" {
            let base = Interaction::default();
            let value = match i {
                GLOBAL => crate::platform::window::shortcut_names()[0].to_string(),
                9 => self.v2.prefixes[0].repeat(2),
                NOTE_PREFIX => self.default_note_prefix().to_owned(),
                PREFIX.. => base.prefixes[i - PREFIX].clone(),
                _ => base.keys[i].clone(),
            };
            self.binding_draft(ui, i, &value);
            return;
        }
        if action == "save" {
            if !ui.get_binding_error().is_empty() {
                return;
            }
            let value = ui.get_binding_value();
            let next = match self.validate_binding(i, &value) {
                Ok(v) => v,
                Err(e) => {
                    ui.set_binding_error(e.into());
                    return;
                }
            };
            if i == GLOBAL
                && let Err(e) = self.resident.change_shortcut(&value)
            {
                ui.set_binding_error(e.into());
                return;
            }
            self.v2 = next;
            self.persist_interaction();
            self.bind_layout(ui);
            self.settings_rows(ui);
        }
        ui.set_binding_title("".into());
        ui.invoke_activate();
    }
    fn binding_draft(&self, ui: &App, i: usize, value: &str) {
        ui.set_binding_value(value.into());
        ui.set_binding_error(
            self.validate_binding(i, value)
                .err()
                .unwrap_or_default()
                .into(),
        );
    }
    pub(super) fn capture_binding(
        &mut self,
        ui: &App,
        ch: char,
        ctrl: bool,
        shift: bool,
        alt: bool,
    ) {
        let i = ui.get_binding_id() as usize;
        if ch == char::from(Key::Escape) {
            self.binding_action(ui, "cancel");
            return;
        }
        if ch == char::from(Key::Return) && !ctrl && !alt && !shift {
            self.binding_action(ui, "save");
            return;
        }
        if [Key::Shift, Key::Control, Key::Alt, Key::Meta]
            .iter()
            .any(|k| char::from(*k) == ch)
        {
            return;
        }
        let value = if i >= PREFIX {
            let c = normalize(ch);
            if !c.is_ascii_punctuation() || ctrl || alt {
                ui.set_binding_error("请按下一个标点符号".into());
                return;
            }
            let s = c.to_string();
            if i == 9 && s == self.v2.prefixes[0] {
                s.repeat(2)
            } else {
                s
            }
        } else {
            let Some(s) = chord(ch, ctrl, shift, alt) else {
                ui.set_binding_error("请使用组合键、功能键或 Tab".into());
                return;
            };
            s
        };
        self.binding_draft(ui, i, &value);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_and_prefix_collisions() {
        let mut p = Interaction::default().prefixes;
        assert!(valid_prefixes(&p));
        p[3] = "#".into();
        assert!(!valid_prefixes(&p));
        assert_eq!(normalize('＠'), '@');
        assert_eq!(
            chord('k', true, true, false).as_deref(),
            Some("Ctrl+Shift+K")
        );
        assert_eq!(chord('k', false, false, false), None);
    }
}
