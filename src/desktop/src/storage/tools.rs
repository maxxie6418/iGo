//! No credentials, translation text or conversation history in preferences.
use serde::{Deserialize, Serialize};

const PROMPT_LIMIT: usize = 2000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub enum Provider {
    #[default]
    Local,
    Cloud,
    Detail,
}
impl Provider {
    pub fn label(self) -> &'static str {
        match self {
            Self::Local => "本地",
            Self::Cloud => "云端",
            Self::Detail => "AI 详译",
        }
    }
    pub const ALL: [Self; 3] = [Self::Local, Self::Cloud, Self::Detail];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub enum CloudService {
    #[default]
    Microsoft,
    Google,
    GoogleCloud,
    Baidu,
    // Optional compatible endpoint for explicitly configured installations
    // and the isolated loopback test. It is never a fallback destination.
    Libre,
}
impl CloudService {
    pub const CHOICES: [Self; 4] = [
        Self::Microsoft,
        Self::Google,
        Self::Baidu,
        Self::GoogleCloud,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Microsoft => "微软",
            Self::Google => "谷歌 · 试验",
            Self::GoogleCloud => "Google Cloud",
            Self::Baidu => "百度",
            Self::Libre => "LibreTranslate",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Tools {
    pub media: bool,
    pub local: bool,
    pub cloud: bool,
    pub detail: bool,
    pub chat: bool,
    pub enter_send: bool,
    pub preferred: Option<Provider>,
    pub last: Provider,
    pub model: String,
    pub endpoint: String,
    pub cloud_endpoint: String,
    pub cloud_service: CloudService,
    pub google_configured: bool,
    pub baidu_id: String,
    pub model_ids: std::collections::BTreeMap<String, String>,
    // Empty means use the current built-in prompt, including after an upgrade.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub translation_prompt: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub chat_prompt: String,
}
impl Default for Tools {
    fn default() -> Self {
        Self {
            // Apple Events may prompt for automation access. Only request it after opt-in.
            media: !cfg!(target_os = "macos"),
            local: true,
            cloud: true,
            detail: true,
            chat: true,
            enter_send: true,
            preferred: Some(Provider::Local),
            last: Provider::Local,
            model: String::new(),
            endpoint: String::new(),
            cloud_endpoint: String::new(),
            cloud_service: CloudService::default(),
            google_configured: false,
            baidu_id: String::new(),
            model_ids: Default::default(),
            translation_prompt: String::new(),
            chat_prompt: String::new(),
        }
    }
}
impl Tools {
    pub(super) fn unchanged(&self) -> bool {
        self == &Self::default()
    }
    pub fn default_prompt(chat: bool) -> &'static str {
        if chat {
            "你是 iGo 的 AI 对话助手。结合当前对话理解追问，用用户指定的语言回答，未指定时沿用用户的语言，无法判断时用简体中文。先给出直接、简洁的回答，必要时补充步骤或示例。不确定时说明原因，不要声称已查看或操作用户的设备。"
        } else {
            "你是专业的中英翻译。结合上下文辨别词义，准确传达原意，保留原文的语气和体裁。译文自然流畅，专有名词和术语前后一致。"
        }
    }
    pub fn prompt(&self, chat: bool) -> &str {
        let text = if chat {
            &self.chat_prompt
        } else {
            &self.translation_prompt
        }
        .trim();
        if text.is_empty() || text.chars().count() > PROMPT_LIMIT {
            Self::default_prompt(chat)
        } else {
            text
        }
    }
    pub fn set_prompt(&mut self, chat: bool, text: &str) -> Result<(), &'static str> {
        let text = text.trim();
        if text.chars().count() > PROMPT_LIMIT {
            return Err("提示词不能超过 2000 个字符");
        }
        let slot = if chat {
            &mut self.chat_prompt
        } else {
            &mut self.translation_prompt
        };
        if text == Self::default_prompt(chat) {
            slot.clear();
        } else {
            text.clone_into(slot);
        }
        Ok(())
    }
    pub fn enabled(&self, p: Provider) -> bool {
        match p {
            Provider::Local => self.local,
            Provider::Cloud => self.cloud,
            Provider::Detail => self.detail,
        }
    }
    pub fn providers(&self) -> Vec<Provider> {
        Provider::ALL
            .into_iter()
            .filter(|&p| self.enabled(p))
            .collect()
    }
    pub fn translate(&self) -> bool {
        self.local || self.cloud || self.detail
    }
    pub fn initial(&self) -> Option<Provider> {
        let p = self.preferred.unwrap_or(self.last);
        if self.enabled(p) {
            Some(p)
        } else {
            self.providers().first().copied()
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prompts_load_old_preferences_and_only_store_overrides() {
        let mut tools: Tools = serde_json::from_str(r#"{"model":"kept","cloud":false}"#).unwrap();
        assert_eq!(tools.prompt(false), Tools::default_prompt(false));
        assert_eq!(tools.prompt(true), Tools::default_prompt(true));
        assert_ne!(tools.prompt(false), tools.prompt(true));
        let before = serde_json::to_value(&tools).unwrap();
        assert!(before.get("chat_prompt").is_none() && before.get("translation_prompt").is_none());

        tools
            .set_prompt(false, "  语气自然。\n保持术语一致。  ")
            .unwrap();
        tools.set_prompt(true, "简洁回答。").unwrap();
        let mut restored: Tools =
            serde_json::from_value(serde_json::to_value(&tools).unwrap()).unwrap();
        assert_eq!(restored.prompt(false), "语气自然。\n保持术语一致。");
        assert_eq!(restored.prompt(true), "简洁回答。");
        restored
            .set_prompt(false, Tools::default_prompt(false))
            .unwrap();
        assert_eq!(restored.prompt(true), "简洁回答。");
        restored.set_prompt(true, "   \n").unwrap();
        assert_eq!(serde_json::to_value(restored).unwrap(), before);
    }

    #[test]
    fn prompt_limit_counts_unicode_characters_without_truncating_edits() {
        let mut tools = Tools::default();
        let text = "🌏".repeat(PROMPT_LIMIT);
        tools.set_prompt(true, &text).unwrap();
        assert!(tools.set_prompt(true, &format!("{text}字")).is_err());
        assert_eq!(tools.prompt(true), text);
        assert_eq!(tools.prompt(false), Tools::default_prompt(false));
    }

    #[test]
    fn enabled_default_or_last_only() {
        let mut t = Tools {
            cloud: false,
            preferred: None,
            last: Provider::Cloud,
            ..Tools::default()
        };
        assert_eq!(t.initial(), Some(Provider::Local));
        t.cloud = true;
        assert_eq!(t.initial(), Some(Provider::Cloud));
        t.preferred = Some(Provider::Detail);
        assert_eq!(t.initial(), Some(Provider::Detail));
        t.local = false;
        t.cloud = false;
        t.detail = false;
        assert_eq!(t.initial(), None);
        assert!(!t.translate());
    }
}
