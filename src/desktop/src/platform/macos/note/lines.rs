//! Plain-text markers survive native copy, paste, accessibility reading and
//! RTF export. All positions passed back to AppKit are UTF-16 offsets.
use super::document::Face;
use objc2::{AnyThread, rc::Retained};
use objc2_foundation::{NSAttributedString, NSMutableAttributedString, NSRange, NSString};

use crate::platform::note_common::Marker;
pub fn current(value: &NSString, index: usize) -> (NSRange, Marker) {
    let span = value.lineRangeForRange(NSRange::new(index, 0));
    let marker = Marker::parse(&value.substringWithRange(span).to_string());
    (span, marker)
}

// Change every intersecting line in one attributed replacement, so one undo
// restores all source text, formatting and markers together.
pub fn convert(
    source: &NSAttributedString,
    selection: NSRange,
    op: &str,
) -> (NSRange, Retained<NSMutableAttributedString>, NSRange) {
    let text = source.string();
    let span = text.lineRangeForRange(selection);
    let value = source.attributedSubstringFromRange(span);
    let mutable = NSMutableAttributedString::initWithAttributedString(
        NSMutableAttributedString::alloc(),
        &value,
    );
    let mut number = match span.location.checked_sub(1).map(|i| current(&text, i).1) {
        Some(Marker::Number(n)) => n.saturating_add(1),
        _ => 1,
    };
    let original = value.string();
    let mut changes = Vec::new();
    let mut offset = 0;
    let mut first = None;
    loop {
        // NSString treats CRLF from Windows as one logical newline.
        let (line, before) = current(&original, offset);
        let target = match op {
            "bullet" => Marker::Bullet,
            "number" => Marker::Number(number),
            _ => Marker::Task(false),
        };
        let remove = *first.get_or_insert(before.mask() == target.mask());
        let after = if remove { Marker::None } else { target };
        let old = before.prefix().encode_utf16().count();
        changes.push((NSRange::new(offset, old), after.prefix()));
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
