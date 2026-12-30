//! A reverse lookup is evidence for one particular sense, not the whole lemma.
use super::{Dictionary, Entry, normalize};
use std::io;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedSense {
    pub label: &'static str,
    pub english: String,
    pub chinese: String,
}

fn head(text: &str) -> (&str, bool) {
    let text = text.split(" (").next().unwrap_or(text).trim();
    match text.strip_prefix("to ") {
        Some(word) => (word, true),
        None => (text, false),
    }
}

fn category(label: &str) -> Option<&'static str> {
    match label {
        "动词" | "及物动词" | "不及物动词" => Some("动词"),
        "名词" => Some("名词"),
        "形容词" => Some("形容词"),
        "副词" => Some("副词"),
        _ => None,
    }
}

fn form_matches(label: &str, pos: &str) -> bool {
    matches!(
        (label, pos),
        ("复数", "名词")
            | ("过去式" | "过去分词" | "现在分词" | "第三人称单数", "动词")
            | ("比较级" | "最高级", "形容词" | "副词")
    )
}

// These equivalents occur in the two dictionaries with different wording.
// Scope each exception to both headwords and the grammatical category.
fn matches_gloss(zh: &str, en: &str, pos: &str, gloss: &str) -> bool {
    match (zh, en, pos) {
        ("引导", "guide", "动词") => matches!(gloss, "指导" | "带领" | "引导"),
        ("引导", "lead", "动词") => matches!(gloss, "引导" | "带领"),
        ("开", "open", "动词") => gloss == "打开",
        ("免费", "free", "形容词") => matches!(gloss, "免费" | "免费的"),
        _ => gloss == zh || (pos == "形容词" && gloss.strip_suffix('的') == Some(zh)),
    }
}

fn match_senses(zh: &str, en: &str, verb: bool, english: &Entry) -> Vec<LinkedSense> {
    let mut result = Vec::new();
    for sense in &english.senses {
        let Some(pos) = category(&sense.label) else {
            continue;
        };
        if verb != (pos == "动词") {
            continue;
        }
        let mut meanings = Vec::new();
        for gloss in sense
            .text
            .split([',', '，', ';', '；', '、'])
            .map(str::trim)
        {
            if matches_gloss(zh, en, pos, gloss) && !meanings.contains(&gloss) {
                meanings.push(gloss);
            }
        }
        if !meanings.is_empty() && !result.iter().any(|s: &LinkedSense| s.label == pos) {
            result.push(LinkedSense {
                label: pos,
                english: en.into(),
                chinese: meanings.join("、"),
            });
        }
    }
    result
}

fn simplified<'a>(entry: &'a Entry, word: &'a str) -> &'a str {
    entry
        .notes
        .iter()
        .find(|n| n.0 == "简繁")
        .and_then(|n| n.1.split_once(" · "))
        .map_or(word, |(s, _)| s)
}

impl Dictionary {
    // Always use records rather than recursively expanding the opposite entry.
    // Cap the number of seeks even on very long or malformed dictionary entries.
    pub(super) fn link_chinese(&self, word: &str, entry: &mut Entry) {
        let zh = simplified(entry, word).to_owned();
        let mut primary = head(&entry.primary).0.to_ascii_lowercase();
        let mut seen = Vec::new();
        for raw in entry.senses.iter().flat_map(|s| s.text.split("; ")) {
            if seen.len() >= 10 || entry.links.len() >= 6 {
                break;
            }
            let (en, verb) = head(raw);
            if en.len() < 2
                || !en.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
                || seen.contains(&(en, verb))
            {
                continue;
            }
            seen.push((en, verb));
            let Ok(Some(opposite)) = self.records(en, b"e") else {
                continue;
            };
            for linked in match_senses(&zh, en, verb, &opposite) {
                // Some first glosses are domain-specific (e.g. the orbit sense
                // of 运行). Prefer a verified built-in translation in that case.
                if en != primary
                    && !entry.links.iter().any(|s| s.english == primary)
                    && entry
                        .notes
                        .iter()
                        .any(|(kind, text)| kind == "对译" && text.eq_ignore_ascii_case(en))
                {
                    primary = en.to_owned();
                    entry.primary = if verb {
                        format!("to {en}")
                    } else {
                        primary.clone()
                    };
                }
                if en == primary && zh != "免费" {
                    for form in &opposite.forms {
                        if form_matches(&form.0, linked.label) && !entry.forms.contains(form) {
                            entry.forms.push(form.clone());
                        }
                    }
                }
                entry.links.push(linked);
                if entry.links.len() >= 6 {
                    break;
                }
            }
        }
    }

    /// Keep a reverse action anchored to a previously returned local translation.
    pub fn lookup_reverse(
        &self,
        query: &str,
        chinese: bool,
        original: &str,
    ) -> io::Result<Option<Entry>> {
        let Some(previous) = self.lookup_from(original, !chinese)? else {
            return Ok(None);
        };
        if previous.primary != query {
            return Ok(None);
        }
        let (zh, en) = if chinese {
            (query, original)
        } else {
            (original, query)
        };
        let key = normalize(head(en).0);
        let mut source = if chinese {
            self.lookup_from(zh, true)?.unwrap_or_default()
        } else {
            previous
        };
        let simple = simplified(&source, zh).to_owned();
        source.links.retain(|l| l.english == key);
        let mut result = Entry {
            chinese,
            primary: original.trim().into(),
            ..Entry::default()
        };
        if chinese {
            result.pronunciation = source.pronunciation;
            result.links = source.links;
            if head(&source.primary).0 == key {
                result.forms = source.forms;
            }
        } else if let Some(word) = self.records(&key, b"e")? {
            result.pronunciation = word.pronunciation;
            result.forms = source.forms;
        }
        // Only pairs explicitly annotated with BOTH source and target qualify.
        for row in include_str!("phrases.tsv").lines() {
            let mut fields = row.split('\t');
            let [
                Some(kind),
                Some(a),
                Some(english),
                Some(chinese_text),
                Some(b),
            ] = std::array::from_fn(|_| fields.next())
            else {
                continue;
            };
            if (a == simple && b.eq_ignore_ascii_case(&key))
                || (b == simple && a.eq_ignore_ascii_case(&key))
            {
                let text = if chinese {
                    format!("{chinese_text} · {english}")
                } else {
                    format!("{english} · {chinese_text}")
                };
                let note = (kind.into(), text);
                if !result.notes.contains(&note) {
                    result.notes.push(note);
                }
            }
        }
        Ok(Some(result))
    }
}
