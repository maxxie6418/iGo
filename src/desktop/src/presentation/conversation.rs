//! Memory-only conversation. A partial or failed answer stays visible but
//! is never sent with subsequent turns. The server has no application tools.
use super::{Page, State, Update, model, strings};
use crate::{App, Chat, storage::Tools};
use slint::{ComponentHandle, Model, ModelRc, SharedString};
use std::thread;

const MEETING: &str = "帮我把这条通知写得更自然：明天 10 点开评审会，请准时参加。";

#[derive(Default)]
struct Turn {
    question: String,
    answer: String,
    done: bool,
}
impl Turn {
    // A status is not model output. Keep it out of the selectable/copyable
    // text even if the only chunk before cancellation was whitespace.
    fn messages(&self) -> [&str; 2] {
        let text = if self.answer.trim().is_empty() {
            ""
        } else {
            self.answer.as_str()
        };
        [&self.question, text]
    }
}
#[derive(Default)]
pub(super) struct Conversation {
    turns: Vec<Turn>,
    generating: bool,
    error: String,
    pub(super) draft: Option<(String, i32, i32)>,
}
impl Conversation {
    pub(super) fn has_content(&self) -> bool {
        !self.turns.is_empty() || self.draft.is_some()
    }
    pub(super) fn render(&self, ui: &App) {
        let chat = ui.global::<Chat>();
        chat.set_messages(self.rows(chat.get_messages()));
        chat.set_streaming(self.generating);
        chat.set_stopped(!self.generating && self.turns.last().is_some_and(|turn| !turn.done));
        chat.set_error(self.error.as_str().into());
        chat.set_suggest_shorter(
            !self.generating
                && matches!(self.turns.as_slice(), [turn] if turn.done && turn.question == MEETING),
        );
    }
    fn rows(&self, visible: ModelRc<SharedString>) -> ModelRc<SharedString> {
        // New turns append a pair and a new chat clears the list. Between
        // those events only the last answer can change, including on retry.
        let n = visible.row_count();
        if n != self.turns.len() * 2 {
            return strings(self.turns.iter().flat_map(Turn::messages));
        }
        if let Some(last) = self.turns.last() {
            let answer = last.messages()[1];
            if visible.row_data(n - 1).as_deref() != Some(answer) {
                visible.set_row_data(n - 1, answer.into());
            }
        }
        visible
    }
    fn request_messages(&self, tools: &Tools) -> Vec<(&'static str, String)> {
        // Read the current instruction on every send and retry. It never
        // occupies a turn or appears in the transcript or copied answer.
        let mut messages = vec![("system", tools.prompt(true).to_owned())];
        let start = self.turns.len().saturating_sub(7);
        for (i, t) in self.turns.iter().enumerate().skip(start) {
            if t.done || i + 1 == self.turns.len() {
                messages.push(("user", t.question.clone()));
                if t.done {
                    messages.push(("assistant", t.answer.clone()));
                }
            }
        }
        messages
    }
    pub(super) fn stop(&mut self, ui: &App) {
        if self.generating {
            self.generating = false;
            self.error = "已停止".into();
            self.render(ui);
        }
    }
    pub(super) fn chunk(&mut self, ui: &App, s: &str) {
        if let Some(turn) = self.turns.last_mut() {
            turn.answer = s.into();
        }
        self.render(ui);
    }
    pub(super) fn finish(&mut self, ui: &App, result: Result<String, &'static str>, text: &str) {
        self.generating = false;
        if let Some(turn) = self.turns.last_mut() {
            match result {
                Err(e) => self.error = e.into(),
                Ok(_) if text.trim().is_empty() => self.error = "模型未返回文字".into(),
                Ok(_) => {
                    turn.done = true;
                    turn.answer = text.trim().into();
                }
            }
        }
        self.render(ui);
    }
}
impl State {
    pub(in crate::presentation) fn render_chat(&self, ui: &App) {
        ui.global::<Chat>()
            .set_model(self.prefs.tools.model.as_str().into());
        ui.set_enter_send(self.prefs.tools.enter_send);
        self.language.chat.render(ui);
    }
    pub(in crate::presentation) fn stash_draft(&mut self, ui: &App) {
        if self.page == Page::Chat {
            self.language.chat.draft = (!ui.get_query().trim().is_empty())
                .then(|| (ui.get_query().to_string(), ui.get_anchor(), ui.get_cursor()));
        }
    }
    pub(in crate::presentation) fn resume_draft(&mut self, ui: &App) {
        if ui.get_query().is_empty()
            && let Some((text, a, b)) = self.language.chat.draft.take()
        {
            self.replace_input(ui, &text);
            ui.invoke_select_text(a, b);
        }
    }
    pub(in crate::presentation) fn chat_action(&mut self, ui: &App, action: &str) {
        if self.page != Page::Chat || !self.enabled(Page::Chat) {
            return;
        }
        match action {
            "new" => {
                self.language.clear_all(ui);
                self.replace_input(ui, "");
            }
            "settings" => self.change(ui, Page::Settings),
            "setup" => self.setup(ui, false),
            "stop" => {
                self.language.cancel();
                self.language.chat.stop(ui);
            }
            "next" => self.next_mode(ui),
            "meeting" | "report" | "summary" | "shorter" => {
                // Suggestions only fill the composer. Sending is always explicit.
                if !ui.get_query().is_empty() || ui.get_composing() {
                    self.toast(ui, "请先处理输入框里的草稿");
                    return;
                }
                let draft = match action {
                    "meeting" => MEETING,
                    "report" => "怎么快速找到最近的报告？",
                    "shorter" => "再简短一些",
                    _ => "请将下面的内容总结为三个要点。\n",
                };
                self.replace_input(ui, draft);
            }
            "send" | "retry" if !self.language.chat.generating && !ui.get_composing() => {
                let retry = action == "retry";
                let input = ui.get_query().trim().to_owned();
                if !retry && input.is_empty() {
                    return;
                }
                let tools = &self.prefs.tools;
                if model::validate(&tools.endpoint, &tools.model).is_err() {
                    self.setup(ui, false);
                    return;
                }
                let endpoint = tools.endpoint.clone();
                let name = tools.model.clone();
                let chat = &mut self.language.chat;
                if retry {
                    let Some(last) = chat.turns.last_mut().filter(|t| !t.done) else {
                        return;
                    };
                    last.answer.clear();
                } else {
                    chat.turns.push(Turn {
                        question: input,
                        ..Default::default()
                    });
                    chat.draft = None;
                }
                chat.generating = true;
                chat.error.clear();
                let messages = chat.request_messages(tools);
                chat.render(ui);
                if !retry {
                    self.replace_input(ui, "");
                }
                let (id, cancel) = self.language.begin();
                let mut post = self.jobs.language();
                thread::spawn(move || {
                    let messages = messages
                        .iter()
                        .map(|(role, s)| (*role, s.as_str()))
                        .collect::<Vec<_>>();
                    let result = model::stream(&endpoint, &name, &messages, &cancel, |s| {
                        post(Update::Part(id, s.into()))
                    });
                    post(Update::Finished(id, result.map(|_| String::new())));
                });
            }
            _ => (),
        }
        ui.invoke_activate();
    }
}

#[cfg(test)]
#[allow(dead_code)]
impl crate::presentation::Controller {
    pub fn fixture_conversation(&self, ui: &App) {
        let mut state = self.0.borrow_mut();
        let chat = &mut state.language.chat;
        chat.turns.push(Turn {
            question: "问".into(),
            answer: "答".into(),
            done: true,
        });
        chat.render(ui);
    }

    // Exercise the real event and cancellation path without credentials,
    // a live service or a clock dependency in the main-thread UI test.
    pub fn fixture_stream_start(&self, ui: &App) -> u64 {
        let mut s = self.0.borrow_mut();
        match s.page {
            Page::Chat => {
                let chat = &mut s.language.chat;
                chat.turns.push(Turn {
                    question: ui.get_query().to_string(),
                    ..Default::default()
                });
                chat.generating = true;
                chat.error.clear();
                chat.render(ui);
                s.replace_input(ui, "");
            }
            Page::Translation => {
                s.language.provider = crate::storage::Provider::Detail;
                s.prepare_translation(ui, false);
                super::state(&ui.global::<crate::Translation>(), "running", "", "停止");
            }
            _ => panic!("expected chat or translation"),
        }
        s.language.begin().0
    }
    pub fn fixture_stream_update(&self, ui: &App, id: u64, delta: Option<&str>) {
        let event = match delta {
            Some(part) => Update::Part(id, part.into()),
            None => Update::Finished(id, Ok(String::new())),
        };
        self.0.borrow_mut().language_update(ui, event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_updates_only_the_current_answer_and_keeps_older_rows() {
        let mut c = Conversation::default();
        for i in 0..10 {
            c.turns.push(Turn {
                question: format!("问题 {i}"),
                answer: format!("回答 {i}"),
                done: true,
            });
        }
        c.turns.push(Turn {
            question: "追问".into(),
            ..Default::default()
        });
        let rows = c.rows(ModelRc::default());
        assert_eq!(rows.row_count(), 22);
        for text in ["片段", "片段\n第二段", "", "已重试"] {
            c.turns.last_mut().unwrap().answer = text.into();
            let updated = c.rows(rows.clone());
            assert_eq!(rows, updated, "model replaced during streaming");
            assert_eq!(rows.row_data(1).unwrap(), "回答 0");
            assert_eq!(rows.row_data(20).unwrap(), "追问");
            assert_eq!(rows.row_data(21).unwrap(), text);
        }
        assert_eq!(rows, c.rows(rows.clone()));
        assert_eq!(Conversation::default().rows(rows).row_count(), 0);
    }
    #[test]
    fn absent_reply_has_no_copy_text_but_partial_output_is_preserved() {
        for (received, visible) in [
            ("", ""),
            (" \n\t", ""),
            ("  答复片段\n", "  答复片段\n"),
            ("未获得完整回复", "未获得完整回复"),
        ] {
            let turn = Turn {
                question: "问".into(),
                answer: received.into(),
                done: false,
            };
            assert_eq!(turn.messages(), ["问", visible]);
        }
    }

    #[test]
    fn chat_uses_current_prompt_once_even_on_retry_without_changing_rows() {
        let mut c = Conversation::default();
        c.turns.push(Turn {
            question: "问题".into(),
            answer: "未完成".into(),
            done: false,
        });
        let mut tools = Tools::default();
        tools.set_prompt(false, "用口语翻译").unwrap();
        for instruction in [Tools::default_prompt(true), "只回答重点。"] {
            tools.set_prompt(true, instruction).unwrap();
            assert_eq!(
                c.request_messages(&tools),
                [
                    ("system", instruction.to_owned()),
                    ("user", "问题".to_owned())
                ]
            );
            let rows = c.rows(ModelRc::default());
            assert_eq!(rows.row_count(), 2);
            assert_eq!(rows.row_data(0).unwrap(), "问题");
            assert_eq!(rows.row_data(1).unwrap(), "未完成");
        }
    }

    #[test]
    fn partial_turns_stay_private_and_context_is_bounded() {
        let mut c = Conversation::default();
        for i in 0..11 {
            c.turns.push(Turn {
                question: i.to_string(),
                answer: "a".into(),
                done: i != 8 && i != 10,
            });
        }
        let messages = c.request_messages(&Tools::default());
        assert_eq!(messages.len(), 12);
        assert_eq!(messages[0].0, "system");
        assert_eq!(messages[1], ("user", "4".to_owned()));
        assert_eq!(messages.last().unwrap().1, "10");
        assert!(!messages.iter().any(|(_, text)| text == "8"));
    }
}
