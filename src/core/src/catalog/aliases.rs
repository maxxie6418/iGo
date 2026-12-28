//! Search keys generated from display names, without expanding every possible
//! combination of initials, syllables and literal characters.
use super::Rank;
use pinyin::ToPinyin;
use std::borrow::Cow;

// Correct high-confidence phrases only. Keep the library reading elsewhere.
pub(crate) fn reading(prev: char, ch: char, next: Option<char>, default: &str) -> &str {
    match (prev, ch, next) {
        ('音' | '声', '乐', _) | (_, '乐', Some('谱' | '器' | '队')) => "yue",
        ('银' | '排', '行', _) | (_, '行', Some('业' | '情')) => "hang",
        ('行', '长', _) => "zhang",
        (_, '重', Some('庆' | '启' | '装' | '复' | '置' | '新' | '命' | '建')) => "chong",
        (_, '长', Some('城' | '安' | '沙' | '江' | '途' | '图' | '度')) => "chang",
        (_, '弹', Some('窗' | '出' | '奏')) => "tan",
        (_, '弹', Some('幕')) => "dan",
        (_, '调', Some('试' | '节' | '整' | '音')) => "tiao",
        (_, '调', Some('度' | '用')) => "diao",
        (_, '还', Some('原')) => "huan",
        (_, '会', Some('计')) => "kuai",
        _ => default,
    }
}

struct Part {
    start: usize,
    han: Option<char>,
}

pub(super) struct Aliases {
    full: Box<str>,
    initials: Box<str>,
    parts: Box<[Part]>,
    letters: u32,
    uses_pinyin: bool,
}

// A cheap rejection test. Positive results always need a real match.
fn letters(s: &str) -> u32 {
    s.bytes()
        .filter(u8::is_ascii_lowercase)
        .fold(0, |bits, b| bits | 1 << (b - b'a'))
}

pub(super) struct Query<'a> {
    compact: Cow<'a, str>,
    letters: u32,
    pinyin: bool,
    current: Vec<(usize, bool)>,
    next: Vec<(usize, bool)>,
}

impl<'a> Query<'a> {
    pub(super) fn new(q: &'a str, pinyin: bool) -> Self {
        let separator = |ch: char| ch.is_whitespace() || matches!(ch, '-' | '_');
        let compact = if q.contains(separator) {
            Cow::Owned(q.chars().filter(|&c| !separator(c)).collect())
        } else {
            Cow::Borrowed(q)
        };
        Self {
            compact,
            letters: letters(q),
            pinyin,
            current: Vec::new(),
            next: Vec::new(),
        }
    }
}

impl Aliases {
    pub(super) fn new(name: &str) -> Self {
        let mut full = String::with_capacity(name.len());
        let mut initials = String::new();
        let mut parts = Vec::new();
        let mut uses_pinyin = false;
        let mut prev = ' ';
        let mut chars = name.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch.is_ascii_alphanumeric() {
                let lower = ch.to_ascii_lowercase();
                // Preserve consecutive capitals and digits (QQ音乐, VS Code, Office 365).
                if !prev.is_ascii_alphabetic() || !ch.is_ascii_lowercase() {
                    parts.push(Part {
                        start: full.len(),
                        han: None,
                    });
                    initials.push(lower);
                }
                full.push(lower);
            } else if let Some(syllable) = ch.to_pinyin() {
                let word = reading(prev, ch, chars.peek().copied(), syllable.plain());
                if let Some(first) = word.chars().next() {
                    uses_pinyin = true;
                    parts.push(Part {
                        start: full.len(),
                        han: Some(ch),
                    });
                    full.push_str(word);
                    initials.push(first);
                }
            }
            prev = ch;
        }
        Self {
            letters: letters(&full),
            full: full.into(),
            initials: initials.into(),
            parts: parts.into(),
            uses_pinyin,
        }
    }

    pub(super) fn rank(&self, query: &mut Query) -> Option<Rank> {
        let q = query.compact.as_ref();
        if q.is_empty() || query.letters & !self.letters != 0 {
            return None;
        }
        if (query.pinyin || !self.uses_pinyin) && q.is_ascii() {
            if self.full.as_ref() == q || self.initials.as_ref() == q {
                return Some(Rank::AliasExact);
            }
            if self.full.starts_with(q) || self.initials.starts_with(q) {
                return Some(Rank::AliasPrefix);
            }
            if self.initials.contains(q) || (q.len() > 1 && self.full.contains(q)) {
                return Some(Rank::AliasSubstring);
            }
        }
        if self.parts.len() < 2 || (query.letters == 0 && matches!(query.compact, Cow::Borrowed(_)))
        {
            return None;
        }
        self.mixed(query)
    }

    // For each adjacent part, consume a literal Han character, one initial,
    // or the whole word. Track both paths if a word is also a valid initial.
    // Reuse two small frontiers across the entire search.
    fn mixed(&self, query: &mut Query) -> Option<Rank> {
        let q = query.compact.as_ref();
        let mut best = None;
        query.current.clear();
        for (i, part) in self.parts.iter().enumerate() {
            let end = self.parts.get(i + 1).map_or(self.full.len(), |p| p.start);
            let word = &self.full[part.start..end];
            let allow_alias = query.pinyin || part.han.is_none();
            query.current.push((0, i == 0));
            query.next.clear();
            for &(offset, head) in &query.current {
                let tail = &q[offset..];
                let mut consume = |len: usize| {
                    let pos = offset + len;
                    if pos == q.len() {
                        let rank = if !head {
                            Rank::AliasSubstring
                        } else if i + 1 == self.parts.len() {
                            Rank::AliasExact
                        } else {
                            Rank::AliasPrefix
                        };
                        best = Some(best.map_or(rank, |old: Rank| old.min(rank)));
                    } else if !query.next.contains(&(pos, head)) {
                        query.next.push((pos, head));
                    }
                };
                if let Some(ch) = part.han
                    && tail.starts_with(ch)
                {
                    consume(ch.len_utf8());
                } else if allow_alias
                    && tail.as_bytes()[0].is_ascii()
                    && tail.as_bytes()[0] == word.as_bytes()[0]
                {
                    consume(1);
                    if word.len() > 1 && tail.starts_with(word) {
                        consume(word.len());
                    } else if tail.len() > 1 && word.starts_with(tail) {
                        // Keep a hit visible while typing the final word (vsco → vscode).
                        let rank = if head {
                            Rank::AliasPrefix
                        } else {
                            Rank::AliasSubstring
                        };
                        best = Some(best.map_or(rank, |old: Rank| old.min(rank)));
                    }
                }
            }
            std::mem::swap(&mut query.current, &mut query.next);
        }
        best
    }
}
