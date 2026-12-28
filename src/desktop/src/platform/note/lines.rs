//! RichEdit CR-delimited paragraphs and UTF-16 selection offsets.
use crate::platform::note_common::Marker;
use std::ops::Range;

const CR: u16 = b'\r' as u16;

pub(super) fn paragraph(text: &[u16], at: usize) -> Range<usize> {
    let at = at.min(text.len());
    let start = text[..at]
        .iter()
        .rposition(|&c| c == CR)
        .map_or(0, |i| i + 1);
    let end = text[at..]
        .iter()
        .position(|&c| c == CR)
        .map_or(text.len(), |i| at + i);
    start..end
}

pub(super) fn marker(line: &[u16]) -> Marker {
    // At most ten decimal digits and ". ".
    Marker::parse(&String::from_utf16_lossy(&line[..12.min(line.len())]))
}

pub(super) fn selected_lines(text: &[u16], sel: &Range<usize>) -> Range<usize> {
    let last = sel.start.max(sel.end.saturating_sub(1));
    paragraph(text, sel.start).start..paragraph(text, last).end
}

pub(super) struct Change {
    pub range: Range<usize>,
    pub prefix: String,
    added: usize,
}

impl Change {
    pub fn adjust(&self, selection: &mut Range<usize>) {
        let shift = |p: usize| {
            if p < self.range.start {
                p
            } else {
                self.range.start + self.added + p.saturating_sub(self.range.end)
            }
        };
        if selection.start == selection.end || selection.start != self.range.start {
            selection.start = shift(selection.start);
        }
        selection.end = shift(selection.end);
    }
}

// Work backwards to keep all remaining offsets valid. Check peak size
// before touching RichEdit so no replacement can be silently truncated.
pub(super) fn list_changes(
    text: &[u16],
    sel: &Range<usize>,
    op: &str,
    max: usize,
) -> Option<Vec<Change>> {
    let span = selected_lines(text, sel);
    let previous = span
        .start
        .checked_sub(1)
        .map(|i| marker(&text[paragraph(text, i)]));
    let mut next = match op {
        "bullet" => Marker::Bullet,
        "task" => Marker::Task(false),
        _ => match previous {
            Some(n @ Marker::Number(_)) => n.next(),
            _ => Marker::Number(1),
        },
    };
    let remove = marker(&text[span.clone()]).mask() == next.mask();
    let mut changes = Vec::new();
    let mut at = span.start;
    for line in text[span].split(|&c| c == CR) {
        let old = marker(line).prefix().encode_utf16().count();
        let after = if remove { String::new() } else { next.prefix() };
        let added = after.encode_utf16().count();
        changes.push(Change {
            range: at..at + old,
            prefix: after,
            added,
        });
        next = next.next();
        at += line.len() + 1;
    }

    let mut size = text.len();
    for change in changes.iter().rev() {
        size = size - change.range.len() + change.added;
        if size > max {
            return None;
        }
    }
    Some(changes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn convert(value: &str, mut sel: Range<usize>, op: &str) -> (String, Range<usize>) {
        let mut units: Vec<u16> = value.encode_utf16().collect();
        for change in list_changes(&units, &sel, op, 256)
            .unwrap()
            .into_iter()
            .rev()
        {
            change.adjust(&mut sel);
            units.splice(change.range, change.prefix.encode_utf16());
        }
        (String::from_utf16(&units).unwrap(), sel)
    }

    #[test]
    fn paragraphs_exclude_the_next_line_and_count_surrogates() {
        let value = "🐈\r猫\r";
        let units: Vec<_> = value.encode_utf16().collect();
        assert_eq!(selected_lines(&units, &(0..3)), 0..2);
        assert_eq!(selected_lines(&units, &(3..3)), 3..4);
        assert_eq!(paragraph(&units, 5), 5..5);
        assert_eq!(convert(value, 0..3, "bullet"), ("• 🐈\r猫\r".into(), 0..5));
        assert_eq!(convert(value, 5..5, "task"), ("🐈\r猫\r☐ ".into(), 7..7));
    }

    #[test]
    fn change_only_prefixes_and_keep_caret_aligned() {
        let value = "9. 🍎\r☑ 画\r• 写";
        let (changed, sel) = convert(value, 8..13, "number");
        assert_eq!(changed, "9. 🍎\r10. 画\r11. 写");
        assert_eq!(sel, 10..17);
        assert_eq!(convert("☑ 画", 3..3, "task"), ("画".into(), 1..1));
        assert_eq!(convert("🍎", 2..2, "number"), ("1. 🍎".into(), 5..5));
        assert_eq!(convert("", 0..0, "bullet"), ("• ".into(), 2..2));
    }

    #[test]
    fn refuse_peak_size_before_modifying_text() {
        let units: Vec<_> = "123. 一\r二".encode_utf16().collect();
        assert!(list_changes(&units, &(0..units.len()), "task", units.len()).is_none());
    }
}
