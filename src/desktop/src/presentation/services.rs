//! Offer a small set of presets. Endpoint and credential scope come from
//! this table, never from editable field values supplied by the view.
use super::{Page, State};
use crate::{App, platform::model, storage::CloudService};
use slint::{ModelRc, SharedString, VecModel};

struct Preset {
    name: &'static str,
    endpoint: &'static str,
    default_model: &'static str,
}
const MODELS: [Preset; 2] = [
    Preset {
        name: "DeepSeek",
        endpoint: "https://api.deepseek.com/v1",
        default_model: "deepseek-flash",
    },
    Preset {
        name: "MiMo",
        endpoint: "https://api.xiaomimimo.com/v1",
        default_model: "mimo-v2.6-flash",
    },
];

fn labels(iter: impl Iterator<Item = &'static str>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(
        iter.map(SharedString::from).collect::<Vec<_>>(),
    ))
}

// A restored preference might refer to another machine's credential store.
// Probe only the configured identity, and never pass the secret to Slint.
fn key_state(
    configured: bool,
    check: impl FnOnce() -> Result<bool, &'static str>,
) -> (bool, &'static str) {
    if !configured {
        return (false, "");
    }
    match check() {
        Ok(true) => (true, ""),
        Ok(false) => (false, "本机未找到对应密钥，请重新填写"),
        Err(message) => (false, message),
    }
}

impl State {
    pub(super) fn setup(&mut self, ui: &App, cloud: bool) {
        if !self.workspace.embedded() {
            self.open_workspace(ui, 7);
            self.workspace_action(
                ui,
                if cloud {
                    "cloud-config"
                } else {
                    "model-config"
                },
            );
            return;
        }
        self.change(ui, Page::Settings);
        self.category = 4;
        self.settings_rows(ui);
        self.open_service(ui, cloud);
    }
    pub(super) fn open_service(&self, ui: &App, cloud: bool) {
        let tools = &self.prefs.tools;
        let current = if cloud {
            ui.set_services(labels(CloudService::CHOICES.iter().map(|s| s.label())));
            CloudService::CHOICES
                .iter()
                .position(|s| *s == tools.cloud_service)
        } else {
            ui.set_services(labels(MODELS.iter().map(|p| p.name)));
            MODELS.iter().position(|p| p.endpoint == tools.endpoint)
        };
        ui.set_connection(if cloud { "cloud" } else { "model" }.into());
        self.pick_service(ui, current.unwrap_or(0) as i32);
    }
    pub(super) fn pick_service(&self, ui: &App, index: i32) {
        if self.page != Page::Settings {
            return;
        }
        let t = &self.prefs.tools;
        let (url, name, requires) = match ui.get_connection().as_str() {
            "model" => {
                let Some(p) = MODELS.get(index as usize) else {
                    return;
                };
                let name = if t.endpoint == p.endpoint && !t.model.is_empty() {
                    t.model.as_str()
                } else {
                    t.model_ids
                        .get(p.name)
                        .map_or(p.default_model, String::as_str)
                };
                (p.endpoint, name, true)
            }
            "cloud" => match CloudService::CHOICES.get(index as usize) {
                Some(CloudService::Microsoft) => ("edge.microsoft.com", "", false),
                Some(CloudService::GoogleCloud) => (model::google_cloud::HOST, "", true),
                Some(CloudService::Google) => ("translate.googleapis.com", "", false),
                Some(CloudService::Baidu) => ("fanyi-api.baidu.com", t.baidu_id.as_str(), true),
                _ => return,
            },
            _ => return,
        };
        let cloud = ui.get_connection() == "cloud";
        let active = !cloud && t.endpoint == url && !t.model.is_empty();
        let current = active
            || (cloud && CloudService::CHOICES.get(index as usize) == Some(&t.cloud_service));
        let (saved, warning) = if cloud && url == model::google_cloud::HOST {
            key_state(t.google_configured, model::google_cloud::configured)
        } else if cloud {
            key_state(requires && !name.is_empty(), || model::has_baidu_key(name))
        } else {
            let configured = active || t.model_ids.contains_key(MODELS[index as usize].name);
            key_state(configured, || model::has_key(url, name))
        };
        ui.set_saved_key(saved);
        ui.set_service_verified(current && (!requires || saved) && self.language.verified(cloud));
        ui.set_active_model(if active { name } else { "" }.into());
        ui.set_model_name(name.into());
        ui.set_needs_key(requires);
        ui.set_url(url.into());
        ui.set_config_error(warning.into());
        ui.set_service(index);
    }
    pub(super) fn close_service(&self, ui: &App) {
        ui.set_connection("".into());
        ui.set_prompt_text("".into());
        ui.set_config_error("".into());
        ui.set_service_verified(false);
        ui.invoke_activate();
    }
    pub(super) fn save_prompt(&mut self, ui: &App) {
        if self.page != Page::Settings {
            return;
        }
        let chat = match ui.get_connection().as_str() {
            "translation-prompt" => false,
            "chat-prompt" if self.chat_available => true,
            _ => return,
        };
        if let Err(message) = self.prefs.tools.set_prompt(chat, &ui.get_prompt_text()) {
            ui.set_config_error(message.into());
            return;
        }
        // Keep the current conversation, translations and credentials intact.
        self.persist_service();
        self.settings_rows(ui);
        self.close_service(ui);
        self.toast(ui, "提示词将在下次请求时生效");
    }
    fn apply_service(
        &mut self,
        ui: &App,
        url: &str,
        name: &str,
        key: &str,
        remove: bool,
    ) -> Result<(), &'static str> {
        let changed = "服务已更改，请重新选择";
        if ui.get_url() != url {
            return Err(changed);
        }
        let t = &mut self.prefs.tools;
        let index = ui.get_service() as usize;
        let name = name.trim();
        if ui.get_connection() == "cloud" {
            let service = *CloudService::CHOICES.get(index).ok_or(changed)?;
            if service == CloudService::GoogleCloud {
                if url != model::google_cloud::HOST || !name.is_empty() {
                    return Err(changed);
                }
                if remove {
                    if !t.google_configured {
                        return Err(changed);
                    }
                    model::google_cloud::save("")?;
                    t.google_configured = false;
                    if service == t.cloud_service {
                        t.cloud = false;
                        self.language.service_changed(ui, true);
                    }
                    return Ok(());
                }
                if key.is_empty() {
                    if !t.google_configured || !model::google_cloud::configured()? {
                        return Err("请填写 Google Cloud API Key");
                    }
                } else {
                    model::google_cloud::save(key)?;
                }
                t.google_configured = true;
            } else if service == CloudService::Baidu {
                model::validate_baidu(name)?;
                if remove {
                    if name != t.baidu_id {
                        return Err(changed);
                    }
                    model::save_baidu_key(name, "")?;
                    if service == t.cloud_service {
                        t.cloud = false;
                        self.language.service_changed(ui, true);
                    }
                    t.baidu_id.clear();
                    return Ok(());
                }
                if key.is_empty() {
                    if name != t.baidu_id {
                        return Err("请填写新 APP ID 对应的密钥");
                    }
                    if !model::has_baidu_key(name)? {
                        ui.set_saved_key(false);
                        return Err("请填写对应百度 APP ID 的密钥");
                    }
                } else {
                    model::save_baidu_key(name, key)?;
                }
                t.baidu_id = name.into();
            } else if remove || !key.is_empty() {
                return Err(changed);
            }
            if t.cloud_service != service || !key.is_empty() {
                self.language.service_changed(ui, true);
            }
            t.cloud_service = service;
        } else {
            let preset = MODELS
                .get(index)
                .filter(|p| p.endpoint == url)
                .ok_or(changed)?;
            model::validate(url, name)?;
            if remove {
                if t.model_ids.get(preset.name).map(String::as_str) != Some(name)
                    && (url != t.endpoint || name != t.model)
                {
                    return Err(changed);
                }
                model::save_key(url, name, "")?;
                t.model_ids.remove(preset.name);
                if t.endpoint == url && t.model == name {
                    t.endpoint.clear();
                    t.model.clear();
                    self.language.service_changed(ui, false);
                }
                return Ok(());
            }
            if key.is_empty() {
                if t.model_ids.get(preset.name).map(String::as_str) != Some(name)
                    && (url != t.endpoint || name != t.model)
                {
                    return Err("请填写此模型的 API Key");
                }
                if !model::has_key(url, name)? {
                    ui.set_saved_key(false);
                    return Err("请填写此模型的 API Key");
                }
            } else {
                model::save_key(url, name, key)?;
            }
            if t.endpoint != url || t.model != name || !key.is_empty() {
                self.language.service_changed(ui, false);
            }
            t.endpoint = url.into();
            t.model = name.into();
            t.model_ids.insert(preset.name.into(), name.into());
        }
        Ok(())
    }
    pub(super) fn save_service(
        &mut self,
        ui: &App,
        url: &str,
        name: &str,
        key: &str,
        remove: bool,
    ) {
        if self.page != Page::Settings || !matches!(ui.get_connection().as_str(), "cloud" | "model")
        {
            return;
        }
        if let Err(e) = self.apply_service(ui, url, name, key, remove) {
            ui.set_config_error(e.into());
            return;
        }
        self.reconcile_enabled(ui);
        self.persist_service();
        self.settings_rows(ui);
        let cloud_off = ui.get_connection() == "cloud" && !self.prefs.tools.cloud;
        self.close_service(ui);
        self.toast(
            ui,
            if remove {
                "已删除该密钥"
            } else if cloud_off {
                "服务已切换，云端翻译仍关闭"
            } else {
                "配置已生效，正在保存"
            },
        );
    }
}
#[cfg(test)]
mod tests {
    use super::key_state;

    #[test]
    fn saved_key_requires_a_matching_vault_entry() {
        assert_eq!(key_state(false, || panic!("unconfigured")), (false, ""));
        assert_eq!(key_state(true, || Ok(true)), (true, ""));
        assert!(!key_state(true, || Ok(false)).1.is_empty());
        assert_eq!(key_state(true, || Err("locked")), (false, "locked"));
    }

    #[test]
    fn presets_have_distinct_valid_destinations() {
        for preset in &super::MODELS {
            assert!(preset.endpoint.starts_with("https://"));
            assert!(super::model::validate(preset.endpoint, preset.default_model).is_ok());
        }
        assert_ne!(super::MODELS[0].endpoint, super::MODELS[1].endpoint);
    }
}
