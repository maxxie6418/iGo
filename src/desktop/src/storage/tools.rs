//! No credentials, translation text or conversation history in preferences.
use serde::{Deserialize, Serialize};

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
        }
    }
}
impl Tools {
    pub(super) fn unchanged(&self) -> bool {
        self == &Self::default()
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
