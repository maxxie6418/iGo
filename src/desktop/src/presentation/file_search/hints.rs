//! Only the two display hints may be shortened. Keep Entry.id intact for
//! actions, F2 and restoring selection after the panel reopens.
use crate::Entry;
use slint::SharedString;
use std::{collections::HashMap, path::Path};

// Approximate glyph budgets for the 510/270 px available at 12 px.
pub(super) const WIDE: usize = 72;
pub(super) const NARROW: usize = 38;

fn width(c: char) -> usize {
    if c.is_ascii() { 1 } else { 2 }
}

fn tail(s: &str, mut budget: usize) -> &str {
    for (i, c) in s.char_indices().rev() {
        if width(c) > budget {
            return &s[i + c.len_utf8()..];
        }
        budget -= width(c);
    }
    s
}

// A backslash is a legal character in a macOS filename.
fn posix(path: &str) -> bool {
    cfg!(target_os = "macos") && path.starts_with('/')
}

// Prefer whole trailing components, keeping the end of an exceptionally long
// folder when not even one complete component fits.
fn suffix(s: &str, budget: usize) -> &str {
    let last = tail(s, budget);
    if posix(s) {
        return last.find('/').map_or(last, |i| &last[i..]);
    }
    last.find(['\\', '/']).map_or(last, |i| &last[i..])
}

pub(super) fn parent_hint(parent: &str, budget: usize) -> SharedString {
    if tail(parent, budget) == parent {
        return parent.into();
    }
    if posix(parent) {
        return format!("/…{}", suffix(parent, budget - 3)).into();
    }
    let drive = parent
        .get(..3)
        .filter(|s| s.ends_with(['/', '\\']))
        .unwrap_or("");
    format!("{drive}…{}", suffix(parent, budget - 5)).into()
}

fn parent(row: &Entry) -> &str {
    Path::new(row.id.as_str())
        .parent()
        .and_then(Path::to_str)
        .unwrap_or_default()
}

fn common_end(a: &str, b: &str) -> usize {
    a.chars()
        .rev()
        .zip(b.chars().rev())
        .take_while(|(x, y)| x == y)
        .map(|(c, _)| c.len_utf8())
        .sum()
}

// Reserve space for the directory where the longest shared suffix diverges.
// For a very long component include the differing character itself.
fn distinct_hint(path: &str, shared: usize, group_shared: usize, budget: usize) -> SharedString {
    let split = path.len() - shared;
    let (prefix, separator) = if posix(path) { (1, '/') } else { (3, '\\') };
    if split <= prefix || path.get(..prefix).is_none() {
        return parent_hint(path, budget);
    }
    let start = path[..split].rfind(separator).map_or(prefix, |i| i + 1);
    let end = path[split..]
        .find(separator)
        .map_or(path.len(), |i| split + i);
    let room = (budget / 2 - 4).max(6);
    // A report can be repeated across both years and branches. Keeping
    // just the year would collapse two rows. Retain the whole varying
    // segment when it fits, falling back to the nearest difference.
    let group_split = path.len() - group_shared;
    let group_end = path[group_split..]
        .find(separator)
        .map_or(path.len(), |i| group_split + i);
    // A single-row preview may fit the varying part ("2025/杭州") but
    // not the shared suffix of the branch name ("分部") and trailing path.
    if group_end > end && tail(&path[start..group_end], room) != &path[start..group_end] {
        let varying = &path[start..group_split];
        let short = tail(varying, budget - prefix - 4);
        if group_split - short.len() < split {
            return format!("{}…{short}…", &path[..prefix]).into();
        }
    }
    let end = if tail(&path[start..group_end], room) == &path[start..group_end] {
        group_end
    } else {
        end
    };
    let part = &path[start..end];
    let mut hint = format!("{}…{separator}", &path[..prefix]);
    if tail(part, room) == part {
        hint.push_str(part);
    } else {
        let before = &path[start..split];
        let fragment = tail(before, room - 4);
        if fragment != before {
            hint.push('…');
        }
        hint.push_str(fragment);
        if split < end {
            hint.push('…');
        }
    }
    let rest = &path[end..];
    let left = budget.saturating_sub(hint.chars().map(width).sum());
    if tail(rest, left) == rest {
        hint.push_str(rest);
    } else {
        hint.push(separator);
        hint.push('…');
        hint.push_str(suffix(rest, left.saturating_sub(3)));
    }
    hint.into()
}

pub(super) fn distinguish(rows: &mut [Entry], budgets: [usize; 2]) {
    // Only compare equally named results with identical shortened paths.
    // The 60 result cap bounds this work independently of the index size.
    for budget in budgets {
        let mut groups = HashMap::<_, Vec<usize>>::new();
        for (i, row) in rows.iter().enumerate() {
            let hint = if budget == budgets[0] {
                &row.hint
            } else {
                &row.compact_hint
            };
            if hint.contains('…') {
                groups
                    .entry((row.label.clone(), hint.clone()))
                    .or_default()
                    .push(i);
            }
        }
        for peers in groups.values().filter(|g| g.len() > 1) {
            let base = parent(&rows[peers[0]]);
            let group_shared = peers[1..]
                .iter()
                .map(|&j| common_end(base, parent(&rows[j])))
                .min()
                .unwrap_or(0);
            for &i in peers {
                let path = parent(&rows[i]);
                let shared = peers
                    .iter()
                    .filter(|&&j| j != i)
                    .map(|&j| common_end(path, parent(&rows[j])))
                    .max()
                    .unwrap_or(0);
                let hint = distinct_hint(path, shared, group_shared, budget);
                if budget == budgets[0] {
                    rows[i].hint = hint
                } else {
                    rows[i].compact_hint = hint
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parent_hint_keeps_drive_and_distinguishing_tail_in_both_widths() {
        assert_eq!(parent_hint(r"C:\资料\Photos", 38), r"C:\资料\Photos");
        assert_eq!(parent_hint(r"D:\", 38), r"D:\");
        let single = format!(r"F:\{}\原片", "a".repeat(64));
        assert_eq!(parent_hint(&single, 38), r"F:\…\原片");
        let long = format!(r"C:\{}\ProjectX\川西\原片", "存档".repeat(40));
        for width in [38, 72] {
            let hint = parent_hint(&long, width);
            assert!(hint.starts_with("C:\\…"));
            assert!(hint.ends_with(r"ProjectX\川西\原片"));
            assert!(hint.chars().count() <= width);
        }
    }

    fn entry(dir: &str, file: &str) -> Entry {
        // Run the same branch/year cases with native paths on each OS.
        #[cfg(target_os = "macos")]
        let mac = dir
            .strip_prefix(r"F:\")
            .map(|s| format!("/{}", s.replace('\\', "/")));
        #[cfg(target_os = "macos")]
        let dir = mac.as_deref().unwrap_or(dir);
        Entry {
            label: file.into(),
            id: Path::new(dir).join(file).to_str().unwrap().into(),
            hint: parent_hint(dir, WIDE),
            compact_hint: parent_hint(dir, NARROW),
            ..Default::default()
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn posix_names_keep_literal_backslashes_and_multibyte_root_components() {
        let make = |city| {
            entry(
                &format!(r"/项目/{city}/{}处/预算\终版", "存档".repeat(30)),
                "同名.txt",
            )
        };
        let mut rows = [make("上海"), make("杭州")];
        let original = rows.clone();
        distinguish(&mut rows, [WIDE, NARROW]);
        for (i, city) in ["上海", "杭州"].into_iter().enumerate() {
            assert_eq!(rows[i].id, original[i].id);
            for hint in [&rows[i].hint, &rows[i].compact_hint] {
                assert!(hint.starts_with("/…/"));
                assert!(hint.contains(city));
                assert!(hint.ends_with(r"/预算\终版"));
            }
        }
    }

    #[test]
    fn single_rows_keep_year_and_branch_distinct_with_preview() {
        let mut rows = Vec::new();
        for year in ["2025", "2026"] {
            for branch in ["杭州", "成都"] {
                let dir = format!(
                    r"F:\项目\{year}\{branch}分部\{}\预算汇总",
                    "归档".repeat(28)
                );
                let mut row = entry(&dir, "报告.xlsx");
                row.hint = parent_hint(parent(&row), 27);
                row.compact_hint = parent_hint(parent(&row), 16);
                rows.push(row);
            }
        }
        let initial = rows.clone();
        distinguish(&mut rows, [27, 16]);
        for (i, row) in rows.iter().enumerate() {
            assert_eq!(row.id, initial[i].id);
            for (hint, limit) in [(&row.hint, 27), (&row.compact_hint, 16)] {
                assert!(hint.contains(["2025", "2026"][i / 2]), "{hint}");
                assert!(hint.contains(["杭州", "成都"][i % 2]), "{hint}");
                assert!(hint.chars().map(width).sum::<usize>() <= limit, "{hint}");
            }
        }
    }

    #[test]
    fn same_report_in_two_years_and_two_branches_keeps_both_differences() {
        let mut rows = Vec::new();
        for year in ["2025", "2026"] {
            for branch in ["杭州", "成都"] {
                let dir = format!(
                    r"F:\项目\{year}\{branch}分部\{}\预算汇总",
                    "归档".repeat(28)
                );
                rows.push(entry(&dir, "报告.xlsx"));
            }
        }
        distinguish(&mut rows, [WIDE, NARROW]);
        for budget in [WIDE, NARROW] {
            let mut seen = std::collections::HashSet::new();
            for row in &rows {
                let hint = if budget == WIDE {
                    &row.hint
                } else {
                    &row.compact_hint
                };
                assert!(seen.insert(hint.as_str()), "duplicate {hint}");
                assert!(hint.chars().map(width).sum::<usize>() <= budget);
                assert!(hint.ends_with("预算汇总"));
            }
        }
    }

    #[test]
    fn same_name_discloses_branch_without_changing_the_target_or_unrelated_rows() {
        let make = |city, file| {
            entry(
                &format!(r"F:\项目\{city}分部\{}\预算汇总", "文档".repeat(25)),
                file,
            )
        };
        let mut rows = [
            make("杭州", "报告.pdf"),
            make("成都", "报告.pdf"),
            make("上海", "计划.pdf"),
        ];
        let initial = rows.clone();
        assert_eq!(rows[0].hint, rows[1].hint);
        assert_eq!(rows[0].compact_hint, rows[1].compact_hint);
        distinguish(&mut rows, [WIDE, NARROW]);
        for (row, city) in rows.iter().zip(["杭州", "成都"]) {
            for (hint, limit) in [(&row.hint, WIDE), (&row.compact_hint, NARROW)] {
                assert!(hint.contains(city) && hint.ends_with("预算汇总"));
                assert!(hint.chars().map(width).sum::<usize>() <= limit);
            }
        }
        for (row, prior) in rows.iter().zip(initial.iter()) {
            assert_eq!(row.id, prior.id);
        }
        assert_eq!(rows[2].hint, initial[2].hint);
        assert_eq!(rows[2].compact_hint, initial[2].compact_hint);
    }
}
