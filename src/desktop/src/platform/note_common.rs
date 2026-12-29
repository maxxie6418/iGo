//! Shared single-page note conventions for AppKit and RichEdit.
pub const RULE: &str = "────────────────────────────────────────";

/// Text from the start of the paragraph, just before the typed space.
pub fn markdown(prefix: &str) -> Option<&'static str> {
    Some(match prefix {
        "##" => "heading",
        "-" | "*" => "bullet",
        "1." => "number",
        // A typed "- " has already turned into a bullet by this point.
        "[]" | "[ ]" | "- [ ]" | "- []" | "• [ ]" | "• []" => "task",
        ">" => "quote",
        "---" => "rule",
        _ => return None,
    })
}

pub fn slash_commands(query: &str) -> Vec<(&'static str, &'static str)> {
    const COMMANDS: &[(&str, &str, &str)] = &[
        ("plain", "正文", "text zhengwen zw"),
        ("heading", "标题", "h2 biaoti bt"),
        ("bullet", "无序列表", "list wuxuliebiao wxlb"),
        ("number", "有序列表", "ordered list youxuliebiao yxlb"),
        ("task", "待办事项", "todo checkbox daibanshixiang db"),
        ("quote", "引用", "yinyong yy"),
        ("rule", "分割线", "divider hr fengexian fgx"),
    ];
    let query = query.to_ascii_lowercase();
    COMMANDS
        .iter()
        .filter_map(|&(op, label, aliases)| {
            (label.contains(&query)
                || op.starts_with(&query)
                || aliases.split_whitespace().any(|a| a.starts_with(&query)))
            .then_some((op, label))
        })
        .collect()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Marker {
    Bullet,
    Number(u32),
    Task(bool),
    Quote,
    None,
}

impl Marker {
    pub fn parse(text: &str) -> Self {
        if text.starts_with("☐ ") {
            Self::Task(false)
        } else if text.starts_with("☑ ") {
            Self::Task(true)
        } else if text.starts_with("• ") {
            Self::Bullet
        } else if text.starts_with("│ ") {
            Self::Quote
        } else if let Some((n, _)) = text.split_once(". ")
            && !n.starts_with('0')
            && n.bytes().all(|b| b.is_ascii_digit())
            && let Ok(n) = n.parse::<u32>()
        {
            Self::Number(n)
        } else {
            Self::None
        }
    }

    pub fn prefix(self) -> String {
        match self {
            Self::Bullet => "• ".into(),
            Self::Quote => "│ ".into(),
            Self::Task(false) => "☐ ".into(),
            Self::Task(true) => "☑ ".into(),
            Self::Number(n) => format!("{n}. "),
            Self::None => String::new(),
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Number(n) => Self::Number(n.saturating_add(1)),
            Self::Task(_) => Self::Task(false),
            m => m,
        }
    }

    pub fn mask(self) -> i32 {
        match self {
            Self::Bullet => 8,
            Self::Number(_) => 16,
            Self::Task(_) => 32,
            Self::Quote => 512,
            Self::None => 0,
        }
    }
}

pub fn length(value: &str) -> usize {
    value
        .split(['\r', '\n'])
        .filter(|s| *s != RULE)
        .map(|line| {
            let start = Marker::parse(line).prefix().len();
            line[start..].chars().filter(|c| !c.is_whitespace()).count()
        })
        .sum()
}

// Only the text subset of RTF is useful here. Refuse resource-bearing controls
// before passing bytes to AppKit. Escaped braces and backslashes are text.
pub fn text_rtf(bytes: &[u8]) -> bool {
    if !bytes.starts_with(b"{\\rtf1") || bytes.get(6).is_some_and(u8::is_ascii_digit) {
        return false;
    }
    let mut depth = 0i32;
    let mut data = bytes;
    while let Some((&byte, rest)) = data.split_first() {
        data = rest;
        match byte {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return data.iter().all(|b| *b == 0 || b.is_ascii_whitespace());
                }
            }
            0 => return false,
            b'\\' => {
                let size = data.iter().take_while(|c| c.is_ascii_alphabetic()).count();
                if data.first() == Some(&0) {
                    return false;
                }
                if size == 0 {
                    let Some(rest) = data.get(1..) else {
                        return false;
                    };
                    data = rest;
                    continue;
                }
                let (word, rest) = data.split_at(size);
                data = rest;
                if [
                    "field",
                    "fldinst",
                    "object",
                    "objdata",
                    "pict",
                    "NeXTGraphic",
                    "filetbl",
                    "attachment",
                    "bin",
                    "fontemb",
                    "htmltag",
                    "datastore",
                    "includepicture",
                ]
                .iter()
                .any(|name| word.eq_ignore_ascii_case(name.as_bytes()))
                {
                    return false;
                }
            }
            _ => {}
        }
        if !(0..=128).contains(&depth) {
            return false;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_commands_require_an_exact_marker_and_offer_one_heading() {
        assert_eq!(markdown("##"), Some("heading"));
        for raw in ["#", "###", "文字 ##", " -", "1.5", "/"] {
            assert_eq!(markdown(raw), None);
        }
        for marker in ["[]", "[ ]", "- [ ]", "• [ ]"] {
            assert_eq!(markdown(marker), Some("task"));
        }
        assert_eq!(Marker::parse("│ 中文").next().prefix(), "│ ");
        assert_eq!(length("│ 中文"), 2);
        assert_eq!(slash_commands("").len(), 7);
        for q in ["H2", "标", "bt", "heading"] {
            assert_eq!(slash_commands(q), [("heading", "标题")]);
        }
        assert_eq!(slash_commands("列表").len(), 2);
        assert!(slash_commands("usr/bin").is_empty());
    }

    #[test]
    fn rtf_is_text_only_and_handles_escaped_control_words() {
        assert!(text_rtf(br"{\rtf1 actual text \\field \{ ok \}}"));
        for bytes in [
            br"{\rtf1 {\field \fldinst hi}}".as_slice(),
            br"{\rtf1\NeXTGraphic a}",
            br"{\rtf1\PICT data}",
            br"{\rtf1 open",
            br"{\rtf1}{junk}",
            br"{\rtf10 junk}",
            b"{\\rtf1 embedded\0nul}",
            b"<html>",
        ] {
            assert!(!text_rtf(bytes));
        }
    }
    #[test]
    fn rtf_accepts_cocoa_and_richedit_text_envelopes() {
        let cocoa = br"{\rtf1\ansi\ansicpg936\cocoartf2909
{\fonttbl\f0\fnil\fcharset0 HelveticaNeue-BoldItalic;}
\pard\sl420\slleading60\sa80\f0\i\b\fs30 \uc0\u20013 \u25991 ABC}";
        let rich_edit = b"{\\rtf1\\ansi\\ansicpg1252\\deff0{\\fonttbl{\\f0\\fnil Segoe UI;}}\r\n\\viewkind4\\uc1\\pard\\f0\\fs22 Test\\par\r\n}\r\n\0";
        assert!(text_rtf(cocoa));
        assert!(text_rtf(rich_edit));
    }

    #[test]
    fn marker_lengths_count_only_the_note() {
        assert_eq!(length(&format!("☑ 散 步\n9. 😊\n• 煮 茶\n{RULE}")), 5);
        assert_eq!(Marker::parse("☑ done").next().prefix(), "☐ ");
        assert_eq!(Marker::parse("9. item").next().prefix(), "10. ");
        assert_eq!(Marker::parse("12.5 kg"), Marker::None);
        assert_eq!(Marker::parse("012. issue"), Marker::None);
    }
}
