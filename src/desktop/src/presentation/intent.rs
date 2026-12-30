//! Default search only. Explicit modes never consult cross-category history.
use super::State;
use crate::{App, files::Verified};
use std::{collections::VecDeque, path::Path};

#[derive(Default)]
pub(super) struct Intent {
    pub apps_only: bool,
    pub comparing: Option<u8>,
    opening: Option<(String, bool)>,
    recent: VecDeque<(String, bool)>,
}

impl Intent {
    pub fn opening(&mut self, text: &str, file: bool) {
        let text = text.trim();
        self.opening = (!text.is_empty() && text.len() <= 256).then(|| (text.to_lowercase(), file));
    }
    pub fn complete(&mut self, success: bool) {
        if let Some(choice) = self.opening.take()
            && success
        {
            self.recent.push_front(choice);
            self.recent.truncate(64);
        }
    }
    fn bias(&self, text: &str) -> i16 {
        let text = text.trim().to_lowercase();
        self.recent
            .iter()
            .filter(|(q, _)| *q == text)
            .take(3)
            .map(|(_, file)| if *file { 2 } else { -2 })
            .sum()
    }
    pub fn prefer_file(&self, text: &str, score: u8, hits: &[Verified]) -> bool {
        let q = text.trim().to_lowercase();
        hits.iter()
            .map(|item| file_score(&item.hit.path, item.hit.is_dir, &q))
            .max()
            .is_some_and(|best| best + self.bias(&q) > i16::from(score))
    }
}

fn file_score(path: &Path, folder: bool, q: &str) -> i16 {
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    if name == q || path.to_string_lossy().to_lowercase() == q {
        10
    } else if !folder
        && path
            .file_stem()
            .is_some_and(|s| s.to_string_lossy().to_lowercase() == q)
    {
        9
    } else if name.starts_with(q) {
        7
    } else if name.contains(q) {
        6
    } else {
        4
    }
}

impl State {
    pub(super) fn want_files(&mut self, ui: &App, apps: &[(usize, u8)], preserve: bool) -> bool {
        // Do not replace a manually chosen result on an application index refresh.
        if preserve
            && (self.choosing_result
                || !ui.get_menu().is_empty()
                || (ui.get_file_mode() && self.files.has_target()))
        {
            return ui.get_file_mode();
        }
        self.intent.comparing = None;
        let Some(score) = apps.iter().map(|x| x.1).max() else {
            return true;
        };
        if !self.v2.smart_search {
            return false;
        }
        let config = &self.prefs.files;
        if !config.all_local && !config.standard.contains(&true) && config.extra.is_empty() {
            return false;
        }
        if i16::from(score) >= 10 + self.intent.bias(&ui.get_query()) {
            return false;
        }
        self.intent.comparing = Some(score);
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn learning_is_session_scoped_and_requires_success() {
        let mut history = Intent::default();
        history.opening("ps", true);
        history.complete(false);
        assert_eq!(history.bias("ps"), 0);
        for _ in 0..100 {
            history.opening("PS", true);
            history.complete(true);
        }
        assert_eq!(history.recent.len(), 64);
        assert_eq!(history.bias(" ps "), 6);
        assert_eq!(history.bias("p"), 0);
        history.opening("ps", false);
        history.complete(true);
        assert_eq!(history.bias("ps"), 2);
    }
    #[test]
    fn precise_file_beats_contains_and_directory_extension_is_not_stripped() {
        assert_eq!(file_score(Path::new("路牌.fbx"), false, "路牌"), 9);
        assert_eq!(file_score(Path::new("路牌.fbx"), true, "路牌"), 7);
        assert_eq!(file_score(Path::new("路牌.fbx"), false, "路牌.fbx"), 10);
    }
}
