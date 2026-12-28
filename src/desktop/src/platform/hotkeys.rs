/// Canonical modifier order is shared by both native registries.
pub fn parse(name: &str) -> Option<(u32, u8)> {
    let mut rest = name;
    let mut flags = 0;
    for (prefix, flag) in [("Ctrl+", 1), ("Alt+", 2), ("Shift+", 4)] {
        if let Some(tail) = rest.strip_prefix(prefix) {
            rest = tail;
            flags |= flag;
        }
    }
    if flags & 3 == 0 {
        return None;
    }
    match rest.as_bytes() {
        b"Space" => Some((flags, b' ')),
        [key @ (b'A'..=b'Z' | b'0'..=b'9')] => Some((flags, *key)),
        _ => None,
    }
}
#[test]
fn canonical_hotkeys() {
    assert_eq!(parse("Ctrl+Alt+Shift+8"), Some((7, b'8')));
    assert_eq!(parse("Alt+Space"), Some((2, b' ')));
    for bad in ["Shift+A", "Ctrl+Ctrl+K", "Alt+", "Ctrl+F12"] {
        assert!(parse(bad).is_none());
    }
}
