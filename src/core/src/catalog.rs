//! Application search uses display names only. Source paths and launch arguments
//! never enter the matching keys. The caller keeps the selected stable ID.
use crate::AppEntry;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub(crate) mod aliases;
use aliases::{Aliases, Query};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Usage {
    pub favorites: Vec<String>,
    pub recent: Vec<String>,
}

impl Usage {
    /// Call only after a successful launch. Zero disables recent history.
    pub fn launched(&mut self, id: &str, limit: usize) {
        if limit == 0 {
            self.recent.clear();
            return;
        }
        self.recent.retain(|entry| entry != id);
        self.recent.truncate(limit - 1);
        self.recent.insert(0, id.to_owned());
    }

    /// Favorites keep their insertion order regardless of the visible grid size.
    pub fn toggle_favorite(&mut self, id: &str) -> bool {
        let before = self.favorites.len();
        self.favorites.retain(|entry| entry != id);
        if self.favorites.len() != before {
            return false;
        }
        self.favorites.push(id.to_owned());
        true
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchPolicy {
    pub pinyin: bool,
    pub prefer_recent: bool,
    pub prefer_favorites: bool,
}

impl Default for SearchPolicy {
    fn default() -> Self {
        Self {
            pinyin: true,
            prefer_recent: true,
            prefer_favorites: true,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    Exact,
    Prefix,
    Substring,
    AliasExact,
    AliasPrefix,
    AliasSubstring,
}

struct Keys {
    index: usize,
    name: Box<str>,
    aliases: Aliases,
    #[cfg(target_os = "macos")]
    bundle_name: Option<Aliases>,
}

impl Keys {
    fn new(index: usize, entry: &AppEntry) -> Self {
        let name = entry.name.trim();
        Self {
            index,
            name: name.to_lowercase().into(),
            aliases: Aliases::new(name),
            // Finder shows a localized name. Also index the bundle name, never its parent path.
            #[cfg(target_os = "macos")]
            bundle_name: (entry.kind == crate::AppKind::Bundle)
                .then(|| std::path::Path::new(&entry.source).file_stem()?.to_str())
                .flatten()
                .filter(|s| !s.eq_ignore_ascii_case(name))
                .map(Aliases::new),
        }
    }

    fn rank(&self, q: &str, aliases: &mut Query) -> Option<Rank> {
        if q.is_empty() || self.name.as_ref() == q {
            Some(Rank::Exact)
        } else if self.name.starts_with(q) {
            Some(Rank::Prefix)
        } else if self.name.contains(q) {
            Some(Rank::Substring)
        } else {
            let rank = self.aliases.rank(aliases);
            #[cfg(target_os = "macos")]
            if let Some(other) = &self.bundle_name {
                return rank.into_iter().chain(other.rank(aliases)).min();
            }
            rank
        }
    }
}

pub struct Catalog {
    entries: Vec<AppEntry>,
    keys: Vec<Keys>,
    by_id: Vec<usize>,
}

impl Catalog {
    pub fn new(entries: Vec<AppEntry>) -> Self {
        let mut keys: Vec<_> = entries
            .iter()
            .enumerate()
            .map(|(i, item)| Keys::new(i, item))
            .collect();
        // Establish deterministic tie order once. Keep entries in source order.
        keys.sort_unstable_by(|a, b| {
            a.name
                .cmp(&b.name)
                .then_with(|| entries[a.index].id.cmp(&entries[b.index].id))
                .then(a.index.cmp(&b.index))
        });
        let mut by_id: Vec<_> = (0..entries.len()).collect();
        by_id.sort_unstable_by_key(|&i| &entries[i].id);
        Self {
            entries,
            keys,
            by_id,
        }
    }

    pub fn entries(&self) -> &[AppEntry] {
        &self.entries
    }

    pub fn get(&self, id: &str) -> Option<&AppEntry> {
        let pos = self
            .by_id
            .binary_search_by(|&i| self.entries[i].id.as_str().cmp(id))
            .ok()?;
        Some(&self.entries[self.by_id[pos]])
    }

    /// Return indices into this catalog. Rank always wins over usage. Within
    /// a rank, prefer favorites, then recent launches, then name and stable ID.
    pub fn search(&self, query: &str, usage: &Usage, policy: &SearchPolicy) -> Vec<usize> {
        let q = query.trim().to_lowercase();
        let mut aliases = Query::new(&q, policy.pinyin);
        let mut favorites = HashSet::new();
        let mut recent = HashMap::new();
        if policy.prefer_favorites {
            favorites.extend(&usage.favorites);
        }
        if policy.prefer_recent {
            for (position, id) in usage.recent.iter().enumerate() {
                recent.entry(id).or_insert(position);
            }
        }
        let mut hits = Vec::new();
        for key in &self.keys {
            if let Some(rank) = key.rank(&q, &mut aliases) {
                let i = key.index;
                let id = &self.entries[i].id;
                let ordinary = !favorites.contains(id);
                let recency = recent.get(id).copied().unwrap_or(usize::MAX);
                hits.push((rank, ordinary, recency, i));
            }
        }
        hits.sort_by_key(|&(rank, ordinary, recency, _)| (rank, ordinary, recency));
        hits.into_iter().map(|(_, _, _, i)| i).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AppKind;

    #[test]
    #[cfg(target_os = "macos")]
    fn localized_bundle_matches_both_names_without_indexing_parent() {
        let catalog = Catalog::new(vec![AppEntry {
            name: "活动监视器".into(),
            kind: AppKind::Bundle,
            source: "/System/Applications/Utilities/Activity Monitor.app".into(),
            id: "activity".into(),
        }]);
        let search = |q| catalog.search(q, &Usage::default(), &SearchPolicy::default());
        for q in ["活动", "hdjsq", "activity", "AM", "Monitor"] {
            assert_eq!(search(q), [0], "{q}");
        }
        assert!(search("Utilities").is_empty());
    }

    fn app(id: &str, name: &str) -> AppEntry {
        AppEntry {
            id: id.into(),
            name: name.into(),
            source: format!("test-only/{id}"),
            kind: AppKind::Shortcut,
        }
    }

    fn ids<'a>(
        catalog: &'a Catalog,
        q: &str,
        usage: &Usage,
        policy: &SearchPolicy,
    ) -> Vec<&'a str> {
        catalog
            .search(q, usage, policy)
            .into_iter()
            .map(|i| catalog.entries()[i].id.as_str())
            .collect()
    }

    #[test]
    fn name_match_strength_always_precedes_usage_and_aliases() {
        let c = Catalog::new(vec![
            app("initials", "微信"),
            app("within", "OpenWX"),
            app("prefix", "WX Studio"),
            app("exact", "wX"),
        ]);
        let mut usage = Usage::default();
        usage.launched("within", 6);
        usage.toggle_favorite("initials");
        let policy = SearchPolicy::default();
        assert_eq!(
            ids(&c, " WX ", &usage, &policy),
            ["exact", "prefix", "within", "initials"]
        );
        assert!(c.search("test-only", &usage, &policy).is_empty());
        assert!(c.search("initials", &usage, &policy).is_empty());
    }

    #[test]
    fn query_case_preserves_aliases_order_and_launch_identity() {
        let c = Catalog::new(vec![
            app("Shell.A", "PowerShell 7"),
            app("Shell.B", "PS7"),
            app("Music", "QQ音乐"),
        ]);
        let usage = Usage::default();
        let policy = SearchPolicy::default();
        for q in ["PS7", "ps7", "pS7"] {
            assert_eq!(ids(&c, q, &usage, &policy), ["Shell.B", "Shell.A"]);
        }
        for q in ["Qq音乐", "qQyY", "QQYinYue"] {
            assert_eq!(ids(&c, q, &usage, &policy), ["Music"]);
        }
        assert_eq!(c.get("Shell.A").unwrap().name, "PowerShell 7");
        assert!(c.get("shell.a").is_none());
    }

    #[test]
    fn habits_are_independent_and_do_not_change_the_underlying_order() {
        let c = Catalog::new(vec![
            app("a", "Tool A"),
            app("b", "Tool B"),
            app("c", "Tool C"),
        ]);
        let mut usage = Usage::default();
        usage.launched("a", 6);
        usage.launched("b", 6);
        usage.toggle_favorite("c");
        let mut policy = SearchPolicy::default();
        assert_eq!(ids(&c, "tool", &usage, &policy), ["c", "b", "a"]);
        policy.prefer_favorites = false;
        assert_eq!(ids(&c, "tool", &usage, &policy), ["b", "a", "c"]);
        policy.prefer_recent = false;
        assert_eq!(ids(&c, "tool", &usage, &policy), ["a", "b", "c"]);
        policy.prefer_favorites = true;
        assert_eq!(ids(&c, "tool", &usage, &policy), ["c", "a", "b"]);
        assert_eq!(c.entries()[0].id, "a");
    }

    #[test]
    fn same_names_are_addressed_by_id_across_refreshes() {
        let first = app("one", "编辑器");
        let second = AppEntry {
            kind: AppKind::Packaged,
            ..app("two", "编辑器")
        };
        let c = Catalog::new(vec![second.clone(), first.clone()]);
        let new = Catalog::new(vec![first.clone(), second.clone()]);
        let policy = SearchPolicy::default();
        let mut usage = Usage::default();
        for catalog in [&c, &new] {
            assert_eq!(ids(catalog, "编辑器", &usage, &policy), ["one", "two"]);
            assert_eq!(catalog.get("one"), Some(&first));
            assert_eq!(catalog.get("two"), Some(&second));
            assert_eq!(catalog.get("missing"), None);
        }
        usage.launched("two", 6);
        usage.toggle_favorite("missing");
        assert_eq!(ids(&new, "编辑器", &usage, &policy), ["two", "one"]);
        assert_eq!(usage.favorites, ["missing"]);
    }

    #[test]
    fn compact_mixed_names_acronyms_digits_and_plain_pinyin() {
        let c = Catalog::new(vec![
            app("chat", "微信"),
            app("music", "QQ音乐"),
            app("bank", "重庆银行"),
            app("code", "Visual Studio Code"),
            app("office", "Microsoft Office 365"),
            app("shell", "PowerShell 7"),
        ]);
        let usage = Usage::default();
        let mut policy = SearchPolicy::default();
        for (q, target) in [
            ("weixin", "chat"),
            ("WX", "chat"),
            ("xin", "chat"),
            ("qqyy", "music"),
            ("yinyue", "music"),
            ("qqyinyue", "music"),
            ("cqyh", "bank"),
            ("chongqingyinhang", "bank"),
            ("mo365", "office"),
            ("PS7", "shell"),
            ("vsc", "code"),
        ] {
            assert_eq!(ids(&c, q, &usage, &policy), [target], "{q}");
        }
        policy.pinyin = false;
        assert!(c.search("wx", &usage, &policy).is_empty());
        assert!(c.search("yinyue", &usage, &policy).is_empty());
        assert_eq!(ids(&c, "微信", &usage, &policy), ["chat"]);
        assert_eq!(ids(&c, "vsc", &usage, &policy), ["code"]);
    }

    #[test]
    fn mixed_aliases_are_contiguous_and_follow_the_pinyin_switch() {
        let c = Catalog::new(vec![
            app("chat", "微信"),
            app("music", "网易云音乐"),
            app("code", "Visual Studio Code"),
            app("mixed", "Visual Studio 工具"),
            app("drive", "百度网盘"),
        ]);
        let usage = Usage::default();
        let mut policy = SearchPolicy::default();
        for (q, target) in [
            ("wei x", "chat"),
            ("w xin", "chat"),
            ("微 信", "chat"),
            ("wyy音乐", "music"),
            ("网易云yy", "music"),
            ("vsco", "code"),
            ("VS Code", "code"),
            ("vs-code", "code"),
            ("VS工具", "mixed"),
            ("vs_gj", "mixed"),
            ("bdwangpan", "drive"),
            ("百度wp", "drive"),
        ] {
            assert_eq!(ids(&c, q, &usage, &policy), [target], "{q}");
        }
        for q in ["v code", "百度p", "w音乐"] {
            assert!(c.search(q, &usage, &policy).is_empty(), "{q}");
        }
        policy.pinyin = false;
        for q in ["w xin", "网易云yy", "vs_gj", "百度wp"] {
            assert!(c.search(q, &usage, &policy).is_empty(), "{q}");
        }
        assert_eq!(ids(&c, "VS工具", &usage, &policy), ["mixed"]);
        assert_eq!(ids(&c, "VS Code", &usage, &policy), ["code"]);
    }

    #[test]
    fn phrase_readings_and_alias_ties_are_stable() {
        let apps = vec![
            app("a", "重启工具"),
            app("b", "重启工具"),
            app("city", "长沙银行"),
            app("restore", "系统还原"),
            app("invoice", "会计助手"),
            app("music", "乐器调音"),
            app("task", "任务调度"),
            app("quote", "行情分析"),
            app("video", "弹幕工具"),
            app("popup", "弹窗管理"),
        ];
        let policy = SearchPolicy::default();
        let usage = Usage::default();
        for c in [
            Catalog::new(apps.clone()),
            Catalog::new(apps.into_iter().rev().collect()),
        ] {
            assert_eq!(ids(&c, "c q gj", &usage, &policy), ["a", "b"]);
            for (q, target) in [
                ("changshayinhang", "city"),
                ("huanyuan", "restore"),
                ("kuaiji", "invoice"),
                ("yueqitiaoyin", "music"),
                ("diaodu", "task"),
                ("hangqing", "quote"),
                ("danmu", "video"),
                ("tanchuang", "popup"),
            ] {
                assert_eq!(ids(&c, q, &usage, &policy), [target], "{q}");
            }
        }
    }

    #[test]
    fn all_apps_are_reachable_and_favorites_are_not_a_grid() {
        let mut usage = Usage::default();
        let apps = (0..128)
            .map(|i| {
                let id = format!("app-{i:03}");
                assert!(usage.toggle_favorite(&id));
                app(&id, &id)
            })
            .collect();
        let c = Catalog::new(apps);
        let policy = SearchPolicy::default();
        for q in ["", "   ", "app-"] {
            assert_eq!(c.search(q, &usage, &policy), (0..128).collect::<Vec<_>>());
        }
        assert!(!usage.toggle_favorite("app-001"));
        assert_eq!(usage.favorites[1], "app-002");
        assert!(usage.toggle_favorite("app-001"));
        assert_eq!(usage.favorites.len(), 128);
        assert_eq!(usage.favorites[127], "app-001");
    }

    #[test]
    fn recent_promotes_deduplicates_and_obeys_changed_limits() {
        let mut usage = Usage::default();
        for id in ["a", "b", "c", "b"] {
            usage.launched(id, 3);
        }
        assert_eq!(usage.recent, ["b", "c", "a"]);
        usage.launched("d", 2);
        assert_eq!(usage.recent, ["d", "b"]);
        usage.launched("a", 0);
        assert!(usage.recent.is_empty());
        assert!(usage.favorites.is_empty());
    }

    #[test]
    fn persisted_policy_keeps_explicit_values_and_defaults_missing_fields() {
        let policy: SearchPolicy = serde_json::from_str(r#"{"prefer_recent":false}"#).unwrap();
        assert!(policy.pinyin && policy.prefer_favorites && !policy.prefer_recent);
        let mut usage: Usage = serde_json::from_str(r#"{"favorites":["a","b"]}"#).unwrap();
        assert!(usage.recent.is_empty());
        usage.launched("b", 5);
        let saved = serde_json::to_vec(&usage).unwrap();
        assert_eq!(serde_json::from_slice::<Usage>(&saved).unwrap(), usage);
    }

    // cargo test --release -p igo-core measure_catalog -- --ignored --nocapture
    #[test]
    #[ignore = "release-mode measurements, no timing assertions"]
    fn measure_catalog() {
        use std::time::Instant;
        const NAMES: [&str; 4] = ["微信", "QQ音乐", "Visual Studio Code", "PowerShell"];
        for n in [512, 10_000] {
            let apps = (0..n)
                .map(|i| {
                    let k = (i * 7919) % n;
                    app(&k.to_string(), &format!("{} {k}", NAMES[k % 4]))
                })
                .collect();
            let start = Instant::now();
            let catalog = Catalog::new(apps);
            println!("entries={n} build_us={}", start.elapsed().as_micros());
            let mut usage = Usage::default();
            let policy = SearchPolicy::default();
            for id in ["0", "1", "2", "3"] {
                usage.toggle_favorite(id);
                usage.launched(id, 6);
            }
            for (query, count, first) in [
                ("", n, Some("3")),
                ("微信", n / 4, Some("0")),
                ("wx", n / 4, Some("0")),
                ("qqyinyue", n / 4, Some("1")),
                ("vsc", n / 4, Some("2")),
                ("nomatch", 0, None),
            ] {
                let mut times = Vec::new();
                for _ in 0..100 {
                    let start = Instant::now();
                    let results = catalog.search(query, &usage, &policy);
                    times.push(start.elapsed().as_nanos());
                    assert_eq!(results.len(), count);
                    assert_eq!(
                        results.first().map(|&i| catalog.entries()[i].id.as_str()),
                        first
                    );
                }
                times.sort_unstable();
                println!(
                    "query={query:?} hits={count} p50_ns={} p95_ns={}",
                    times[49], times[94]
                );
            }
        }
    }
}
