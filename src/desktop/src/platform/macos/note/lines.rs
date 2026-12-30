//! Plain-text markers survive native copy, paste, accessibility reading and
//! RTF export. All positions passed back to AppKit are UTF-16 offsets.
use super::document::{self, Face};
use objc2::{AnyThread, rc::Retained};
use objc2_foundation::{NSAttributedString, NSMutableAttributedString, NSRange, NSString};

use crate::platform::note_common::Marker;

// Match Editor::paragraphs, excluding list prefixes, checkboxes and newlines.
pub(super) fn pin_range(text: &str, index: usize) -> Option<NSRange> {
    let mut lines = text.split('\n');
    let mut offset = 0;
    for _ in 0..index {
        offset += lines.next()?.encode_utf16().count() + 1;
    }
    let line = lines.next()?;
    let marker = Marker::parse(line);
    let body = line[marker.prefix().len()..].trim_start();
    offset += line[..line.len() - body.len()].encode_utf16().count();
    let length = body.trim_end().encode_utf16().count();
    (length > 0).then_some(NSRange::new(offset, length))
}

#[test]
fn pin_excludes_markers_and_uses_utf16_across_lines() {
    let text = "🍎\r\n☐  开会📌  \n\n12. 交付";
    assert_eq!(pin_range(text, 0), Some(NSRange::new(0, 2)));
    assert_eq!(pin_range(text, 1), Some(NSRange::new(7, 4)));
    assert_eq!(pin_range(text, 2), None);
    assert_eq!(pin_range(text, 3), Some(NSRange::new(19, 2)));
    assert_eq!(pin_range(text, 4), None);
}

pub fn current(value: &NSString, index: usize) -> (NSRange, Marker) {
    let span = value.lineRangeForRange(NSRange::new(index, 0));
    let marker = Marker::parse(&value.substringWithRange(span).to_string());
    (span, marker)
}

// Change every intersecting line in one attributed replacement, so one undo
// restores all source text, formatting and markers together.
pub fn convert(
    source: &NSAttributedString,
    mut selection: NSRange,
    op: &str,
    triggered: bool,
    heading: bool,
) -> (NSRange, Retained<NSMutableAttributedString>, NSRange) {
    let text = source.string();
    let span = text.lineRangeForRange(selection);
    let value = source.attributedSubstringFromRange(span);
    let mut mutable = NSMutableAttributedString::initWithAttributedString(
        NSMutableAttributedString::alloc(),
        &value,
    );
    if triggered {
        // Strip the typed command in the same edit as its effect. Undo will
        // restore the user's exact prefix, including any existing styling.
        mutable.deleteCharactersInRange(NSRange::new(
            selection.location - span.location,
            selection.length,
        ));
        selection.length = 0;
    }
    if matches!(op, "heading" | "plain") {
        mutable = document::styled(&mutable, false, |face| Face { heading, ..face });
        if op == "heading" {
            return (span, mutable, selection);
        }
    }
    let mut number = match span.location.checked_sub(1).map(|i| current(&text, i).1) {
        Some(Marker::Number(n)) => n.saturating_add(1),
        _ => 1,
    };
    let original = mutable.string();
    let mut changes = Vec::new();
    let mut offset = 0;
    let mut first = None;
    loop {
        // NSString treats CRLF from Windows as one logical newline.
        let (line, before) = current(&original, offset);
        let target = match op {
            "bullet" => Marker::Bullet,
            "number" => Marker::Number(number),
            "task" => Marker::Task(false),
            "quote" => Marker::Quote,
            _ => Marker::None,
        };
        let remove = *first.get_or_insert(before.mask() == target.mask());
        let after = if remove { Marker::None } else { target };
        if before != after {
            let old = before.prefix().encode_utf16().count();
            changes.push((NSRange::new(offset, old), after.prefix()));
        }
        offset = line.end();
        number = number.saturating_add(1);
        if offset >= original.length() {
            break;
        }
    }
    let (mut start, mut end) = (selection.location, selection.end());
    for (range, prefix) in changes.into_iter().rev() {
        let added = prefix.encode_utf16().count();
        let at = span.location + range.location;
        let adjust = |point: usize| {
            if point < at {
                point
            } else {
                at + added + point.saturating_sub(at + range.length)
            }
        };
        if selection.is_empty() || start != at {
            start = adjust(start)
        }
        end = adjust(end);
        mutable
            .replaceCharactersInRange_withAttributedString(range, &Face::default().string(&prefix));
    }
    (
        span,
        mutable,
        NSRange::new(start, end.saturating_sub(start)),
    )
}

#[cfg(test)]
pub(super) fn check_editing() {
    let face = Face {
        underline: true,
        strike: true,
        ..Face::default()
    };
    for (input, op, prefix) in [
        ("## ", "heading", ""),
        ("• [ ] ", "task", "☐ "),
        ("/引用", "quote", "│ "),
    ] {
        let source = face.string(&format!("🍎\n{input}正文"));
        let trigger = NSRange::new(3, input.encode_utf16().count());
        let (span, line, caret) = convert(&source, trigger, op, true, op == "heading");
        assert_eq!(span.location, 3);
        assert_eq!(line.string().to_string(), format!("{prefix}正文"));
        let start = prefix.encode_utf16().count();
        assert_eq!(caret, NSRange::new(3 + start, 0));
        let encoded = document::encode(&line).unwrap();
        let restored = document::decode(&encoded.to_vec()).unwrap();
        let style = Face::at(&restored, start, &mut NSRange::default());
        assert!(style.underline && style.strike);
        assert_eq!(style.heading, op == "heading");
    }
    let source = Face {
        heading: true,
        ..face
    }
    .string("│ 猫🍎\n☐ 写");
    let (_, line, selection) = convert(&source, NSRange::from(2..9), "plain", false, false);
    assert_eq!(line.string().to_string(), "猫🍎\n写");
    assert_eq!(selection, NSRange::from(0..5));
    assert!(Face::at(&line, 0, &mut NSRange::default()) == face);
}
