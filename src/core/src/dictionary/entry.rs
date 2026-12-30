use super::{invalid, io, normalize};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sense {
    pub label: String,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entry {
    pub chinese: bool,
    pub primary: String,
    pub pronunciation: String,
    pub senses: Vec<Sense>,
    pub links: Vec<super::LinkedSense>,
    pub forms: Vec<(String, String)>,
    pub notes: Vec<(String, String)>,
}

pub(super) fn render(source: u8, word: &str, rows: &[String]) -> io::Result<Entry> {
    let mut entry = Entry {
        chinese: source == b'c',
        ..Entry::default()
    };
    for row in rows {
        let columns = row.split('\t').collect::<Vec<_>>();
        if entry.chinese {
            entry.chinese_record(word, &columns, rows.len() > 1)?;
        } else {
            entry.english_record(word, &columns, source == b'f')?;
        }
    }
    if entry.primary.is_empty() {
        entry.primary = entry.senses.first().ok_or_else(invalid)?.text.clone();
    }
    Ok(entry)
}

impl Entry {
    fn sense(&mut self, label: &str, text: &str) {
        let text = text.trim();
        if !text.is_empty() {
            self.senses.push(Sense {
                label: label.to_owned(),
                text: text.to_owned(),
            });
        }
    }

    fn note(&mut self, label: &str, text: &str) {
        if !text.is_empty() && !self.notes.iter().any(|(l, t)| l == label && t == text) {
            self.notes.push((label.to_owned(), text.to_owned()));
        }
    }

    fn english_record(&mut self, word: &str, f: &[&str], inflection: bool) -> io::Result<()> {
        if f.len() != 13 || f[3].is_empty() {
            return Err(invalid());
        }
        let mut matches = !inflection && normalize(f[0]) == word;
        if inflection {
            self.note("原形", f[0]);
        }
        if !f[1].is_empty() && self.pronunciation.is_empty() {
            self.pronunciation = f[1].to_owned();
        }
        // ECDICT's English definitions and Chinese translations are independent
        // lists. Keep them separate instead of inferring a relationship by row.
        for line in f[3].split("\\n") {
            let (label, text) = part_of_speech(line.trim());
            if self.primary.is_empty() {
                self.primary = text
                    .split([',', '，', ';', '；'])
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_owned();
            }
            self.sense(label, text);
        }
        for field in f[10].split('/') {
            let Some((kind, value)) = field.split_once(':') else {
                continue;
            };
            if value.is_empty() {
                continue;
            }
            let label = match kind {
                "s" => "复数",
                "p" => "过去式",
                "d" => "过去分词",
                "i" => "现在分词",
                "3" => "第三人称单数",
                "r" => "比较级",
                "t" => "最高级",
                "f" => "其他形式",
                "0" if value != f[0] => {
                    self.note("原形", value);
                    continue;
                }
                _ => continue,
            };
            if inflection && normalize(value) == word {
                matches = true;
                self.note("匹配词形", label);
            }
            self.forms.push((label.to_owned(), value.to_owned()));
        }
        if !matches {
            return Err(invalid());
        }
        // Establish a consistent order even if the provider reorders tags.
        self.forms.sort_by_key(|(label, _)| match label.as_str() {
            "复数" => 0,
            "比较级" => 1,
            "最高级" => 2,
            "过去式" => 3,
            "过去分词" => 4,
            "现在分词" => 5,
            "第三人称单数" => 6,
            _ => 7,
        });
        for line in f[2].split("\\n") {
            self.note("英释", line.trim());
        }
        let tags = f[7]
            .split_whitespace()
            .map(|tag| match tag {
                "zk" => "中考".to_owned(),
                "gk" => "高考".to_owned(),
                "ky" => "考研".to_owned(),
                "cet4" => "四级".to_owned(),
                "cet6" => "六级".to_owned(),
                _ => tag.to_uppercase(),
            })
            .collect::<Vec<_>>();
        self.note("标签", &tags.join(" · "));
        let mut ranks = Vec::new();
        for (code, value) in [("当代", f[9]), ("BNC", f[8])] {
            if !value.is_empty() && value != "0" {
                ranks.push(format!("{code} {value}"));
            }
        }
        self.note("词频", &ranks.join(" · "));
        if !f[5].is_empty() {
            self.note("柯林斯", &format!("{} 星", f[5]));
        }
        if f[6] == "1" {
            self.note("牛津", "核心词汇");
        }
        Ok(())
    }

    fn chinese_record(&mut self, word: &str, f: &[&str], multiple: bool) -> io::Result<()> {
        if f.len() != 4 || f[3].is_empty() || (normalize(f[0]) != word && normalize(f[1]) != word) {
            return Err(invalid());
        }
        let pronunciation = f[2]
            .split_whitespace()
            .map(tone)
            .collect::<Vec<_>>()
            .join(" ");
        if self.pronunciation.is_empty() {
            self.pronunciation = pronunciation.clone();
        }
        let mut label = if multiple { pronunciation.as_str() } else { "" };
        for gloss in f[3].split('/') {
            let text = gloss.trim();
            if text.starts_with("CL:") {
                self.note("量词", text.trim_start_matches("CL:").trim());
                continue;
            }
            // Retain usages and names but prefer a short, general meaning for Enter.
            if self.primary.is_empty()
                && !["surname ", "old variant of ", "variant of ", "abbr. for "]
                    .iter()
                    .any(|prefix| text.starts_with(prefix))
            {
                let mut first = text.split("; ").next().unwrap_or(text);
                if first.starts_with('(')
                    && let Some((_, rest)) = first.split_once(") ")
                {
                    first = rest;
                }
                first = first.split(" (").next().unwrap_or(first).trim();
                if !first.is_empty() {
                    self.primary = first.to_owned();
                    self.pronunciation = pronunciation.clone();
                }
            }
            self.sense(label, text);
            label = "";
        }
        if f[0] != f[1] {
            self.note("简繁", &format!("{} · {}", f[1], f[0]));
        }
        Ok(())
    }
}

fn part_of_speech(line: &str) -> (&str, &str) {
    let Some((abbr, meaning)) = line.split_once(' ') else {
        return ("", line);
    };
    let label = match abbr {
        "n." => "名词",
        "a." | "adj." => "形容词",
        "v." | "vt.vi." | "vi.vt." => "动词",
        "vt." => "及物动词",
        "vi." => "不及物动词",
        "adv." => "副词",
        "pron." => "代词",
        "prep." => "介词",
        "conj." => "连词",
        "num." => "数词",
        "interj." | "int." => "感叹词",
        "art." => "冠词",
        "abbr." => "缩写",
        "aux." => "助动词",
        "pl." => "复数",
        _ if abbr.starts_with('[') && abbr.ends_with(']') => abbr,
        _ => return ("", line),
    };
    (label, meaning.trim())
}

// CC-CEDICT uses numbered syllables, u: for ü and 5 for neutral tone.
// Preserve unknown readings and non-syllabic text instead of guessing.
pub(super) fn tone(raw: &str) -> String {
    let Some(last @ b'1'..=b'5') = raw.as_bytes().last().copied() else {
        return raw.to_owned();
    };
    let mut word = raw[..raw.len() - 1].replace("u:", "ü").replace("U:", "Ü");
    if last == b'5' && word.chars().any(char::is_alphabetic) {
        return word;
    }
    let at = word
        .find(['a', 'A'])
        .or_else(|| word.find(['e', 'E']))
        .or_else(|| word.to_ascii_lowercase().find("ou"))
        .or_else(|| word.rfind(['i', 'I', 'o', 'O', 'u', 'U', 'ü', 'Ü']));
    let Some(at) = at else { return raw.to_owned() };
    let vowel = word[at..].chars().next().unwrap();
    let accents = match vowel.to_lowercase().next().unwrap() {
        'a' => "āáǎà",
        'e' => "ēéěè",
        'i' => "īíǐì",
        'o' => "ōóǒò",
        'u' => "ūúǔù",
        'ü' => "ǖǘǚǜ",
        _ => return raw.to_owned(),
    };
    let marked = accents.chars().nth((last - b'1') as usize).unwrap();
    let replacement = if vowel.is_uppercase() {
        marked.to_uppercase().to_string()
    } else {
        marked.to_string()
    };
    word.replace_range(at..at + vowel.len_utf8(), &replacement);
    word
}
