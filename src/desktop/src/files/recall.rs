//! Recent successful choices live only in the current application session.
use super::{FileScope, Verified};
use std::collections::VecDeque;

const CAPACITY: usize = 64;
const MAX_QUERY_BYTES: usize = 256;

#[derive(Default)]
pub(crate) struct Recall {
    choices: VecDeque<(Box<str>, FileScope, Verified)>,
}

impl Recall {
    fn position(&self, text: &str, scope: FileScope) -> Option<usize> {
        self.choices
            .iter()
            .position(|(query, kind, _)| scope == *kind && query.eq_ignore_ascii_case(text))
    }

    pub(crate) fn remember(&mut self, text: &str, scope: FileScope, item: Verified) {
        let text = text.trim();
        if text.is_empty() || text.len() > MAX_QUERY_BYTES {
            return;
        }
        if let Some(index) = self.position(text, scope) {
            self.choices.remove(index);
        } else if self.choices.len() == CAPACITY {
            self.choices.pop_back();
        }
        self.choices.push_front((text.into(), scope, item));
    }

    pub(crate) fn promote(&self, text: &str, scope: FileScope, hits: &mut [Verified]) {
        let Some(index) = self.position(text.trim(), scope) else {
            return;
        };
        // Keep the freshly verified row, including its current modification date.
        let chosen = &self.choices[index].2;
        if let Some(i) = hits
            .iter()
            .position(|row| row.hit == chosen.hit && row.identity == chosen.identity)
        {
            hits[..=i].rotate_right(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::files::Identity;
    use igo_core::files::Hit;

    fn item(name: &str, id: u128) -> Verified {
        Verified {
            hit: Hit {
                path: name.into(),
                is_dir: false,
            },
            identity: Identity::fixture(id),
            modified: String::new(),
        }
    }

    #[test]
    fn exact_query_and_scope_promote_only_the_live_row_in_stable_order() {
        let mut recall = Recall::default();
        let mut chosen = item("报告.pdf", 3);
        recall.remember("  BG É ", FileScope::Pdf, chosen.clone());
        chosen.modified = "2026-12-29".into();
        let mut hits = [item("a.pdf", 1), item("b.pdf", 2), chosen, item("d.pdf", 4)];
        let [a, b, c, d] = hits.clone();
        for (text, scope) in [
            ("bg É", FileScope::All),
            ("bg é", FileScope::Pdf),
            ("bg  É", FileScope::Pdf),
            ("bg", FileScope::Pdf),
        ] {
            recall.promote(text, scope, &mut hits);
            assert_eq!(hits[0], a);
        }
        recall.promote("\tbg É\n", FileScope::Pdf, &mut hits);
        assert_eq!(hits, [c, a, b, d]);
    }

    #[test]
    fn replacements_renames_and_missing_rows_are_never_promoted() {
        let mut recall = Recall::default();
        recall.remember("test", FileScope::All, item("test", 2));
        let mut folder = item("test", 2);
        folder.hit.is_dir = true;
        let mut hits = [item("a", 1), item("test", 3), item("test-old", 2), folder];
        let before = hits.clone();
        recall.promote("test", FileScope::All, &mut hits);
        assert_eq!(hits, before);
        recall.promote("test", FileScope::All, &mut []);
    }

    #[test]
    fn repeated_choices_replace_and_refresh_the_oldest_entry() {
        let mut recall = Recall::default();
        for i in 0..CAPACITY {
            recall.remember(&format!("q{i}"), FileScope::All, item("old", 1));
        }
        recall.remember(" Q0 ", FileScope::All, item("new", 2));
        recall.remember("q0", FileScope::Pdf, item("pdf", 3));
        recall.remember(" \n\t ", FileScope::All, item("invalid", 4));
        recall.remember(
            &"x".repeat(MAX_QUERY_BYTES + 1),
            FileScope::All,
            item("invalid", 4),
        );
        assert_eq!(recall.choices.len(), CAPACITY);
        assert!(recall.position("q1", FileScope::All).is_none());
        assert!(recall.position("q2", FileScope::All).is_some());
        let mut hits = [item("old", 1), item("new", 2), item("pdf", 3)];
        recall.promote("q0", FileScope::All, &mut hits);
        assert_eq!(hits[0], item("new", 2));
        recall.promote("q0", FileScope::Pdf, &mut hits);
        assert_eq!(hits[0], item("pdf", 3));
    }
}
