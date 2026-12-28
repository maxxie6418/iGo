//! One short-lived file session per active panel. No scanner or watcher is
//! created at application startup. Queries cancel older searches, not scans.
#[path = "files/snapshot.rs"]
mod snapshot;
#[cfg(test)]
#[path = "files/tests.rs"]
mod tests;

use crate::platform::files::{self, Watcher};
use crate::storage::FilePreferences;
use igo_core::files::{Hit, Index};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified {
    pub modified: String,
    pub hit: Hit,
    pub identity: files::Identity,
}

pub struct Update {
    pub serial: u64,
    // Use the same canonical roots for action checks as for result checks.
    pub roots: Vec<PathBuf>,
    pub hits: Vec<Verified>,
    pub count: usize,
    pub alternatives: usize,
    pub status: String,
    pub busy: bool,
    pub unavailable: bool,
}

struct Query {
    serial: u64,
    text: String,
    folders: bool,
    revision: u64,
}

#[derive(Default)]
struct Signal {
    stop: AtomicBool,
    revision: AtomicU64,
}
impl Signal {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
    fn stale(&self, q: &Query) -> bool {
        self.stopped() || self.revision.load(Ordering::Acquire) != q.revision
    }
}

enum Command {
    Search(Query),
    Refresh,
}

pub struct Worker {
    tx: mpsc::Sender<Command>,
    signal: Arc<Signal>,
}

impl Worker {
    pub fn new(
        cache: PathBuf,
        config: FilePreferences,
        notify: impl Fn(Update) + Send + 'static,
    ) -> Self {
        Self::with_resolver(cache, config, files::defaults, notify)
    }
    fn with_resolver(
        cache: PathBuf,
        config: FilePreferences,
        mut defaults: impl FnMut([bool; 3]) -> [Option<PathBuf>; 3] + Send + 'static,
        notify: impl Fn(Update) + Send + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let signal = Arc::new(Signal::default());
        let token = signal.clone();
        let resolve = move || {
            let mut paths = Vec::new();
            let mut unresolved = false;
            if config.standard.contains(&true) {
                for (enabled, path) in config.standard.into_iter().zip(defaults(config.standard)) {
                    match (enabled, path) {
                        (true, Some(p)) => paths.push(p),
                        (true, None) => unresolved = true,
                        (false, _) => {}
                    }
                }
            }
            paths.extend_from_slice(&config.extra);
            (unique_roots(paths), unresolved)
        };
        thread::spawn(move || run(cache, resolve, &token, rx, notify));
        Self { tx, signal }
    }
    pub fn query(&self, serial: u64, text: String, folders_only: bool) {
        let revision = self
            .signal
            .revision
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        let _ = self.tx.send(Command::Search(Query {
            serial,
            text,
            folders: folders_only,
            revision,
        }));
    }
    pub fn refresh(&self) {
        let _ = self.tx.send(Command::Refresh);
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.signal.stop.store(true, Ordering::Release);
        // Dropping the sole sender also wakes recv_timeout. Never join on UI.
    }
}

#[derive(Default)]
struct Partition {
    index: Index,
    watcher: Option<Watcher>,
    dirty: bool,
    failed: bool,
    skipped: usize,
    fingerprint: Option<u64>,
}

#[derive(Clone, Copy, Default)]
struct IndexWarnings {
    unresolved: bool,
    save_failed: bool,
}

// Preserve user priority for disjoint roots. A parent already covers every
// visible child. Candidate names therefore appear at most once.
fn unique_roots(roots: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut unique: Vec<PathBuf> = Vec::new();
    for root in roots {
        let normalized = files::normalize(&root).unwrap_or(root);
        if unique
            .iter()
            .any(|existing| normalized.starts_with(existing))
        {
            continue;
        }
        unique.retain(|child| !child.starts_with(&normalized));
        unique.push(normalized);
    }
    unique
}

fn pending(
    query: &mut Option<Query>,
    manual: &mut bool,
    commands: impl Iterator<Item = Command>,
) -> bool {
    let mut respond = false;
    for command in commands {
        match command {
            Command::Search(q) => {
                *query = Some(q);
                respond = true
            }
            Command::Refresh => *manual = true,
        }
    }
    respond
}

fn run(
    cache: PathBuf,
    mut resolve: impl FnMut() -> (Vec<PathBuf>, bool),
    signal: &Signal,
    rx: mpsc::Receiver<Command>,
    notify: impl Fn(Update),
) {
    let mut roots = Vec::new();
    let mut warnings = IndexWarnings::default();
    let mut query = None;
    let mut partitions: Vec<Partition> = Vec::new();
    let mut initial = true;
    let mut manual = false;
    let mut retry = Instant::now();
    let mut changed = false;
    while !signal.stopped() {
        let next = match rx.recv_timeout(Duration::from_millis(170)) {
            Ok(value) => Some(value),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(_) => return,
        };
        let mut respond = pending(
            &mut query,
            &mut manual,
            next.into_iter().chain(rx.try_iter()),
        );
        let Some(q) = query.as_ref() else {
            continue;
        };
        if signal.stopped() {
            return;
        }
        let mut replaced = false;
        if manual || Instant::now() >= retry {
            for p in &mut partitions {
                if p.watcher.as_ref().is_some_and(|w| !w.current()) {
                    // A successful F5 scan does not prove the old notification
                    // handle still belongs to this name. Rebind before scanning.
                    *p = Partition::default();
                    replaced = true;
                }
            }
        }
        if initial || manual || replaced {
            // F5 also retries shell lookups. Keep the existing index for
            // unchanged scopes, and drop every stale watcher on remapping.
            let (paths, missing) = resolve();
            warnings.unresolved = missing;
            respond = true;
            if roots != paths {
                roots = paths;
                partitions.clear();
                initial = true;
                changed = false;
                warnings.save_failed = false;
            }
        }
        if initial {
            if !signal.stale(q) {
                notify(Update {
                    serial: q.serial,
                    roots: vec![],
                    hits: vec![],
                    count: 0,
                    alternatives: 0,
                    status: "正在加载文件索引…".into(),
                    busy: true,
                    unavailable: false,
                });
            }
            for root in &roots {
                if signal.stopped() {
                    return;
                }
                partitions.push(Partition {
                    watcher: Watcher::new(std::slice::from_ref(root)).ok(),
                    dirty: true,
                    ..Default::default()
                });
            }
            if !manual
                && !warnings.unresolved
                && let Ok(data) = snapshot::load(&cache, &roots, signal)
            {
                for (p, (index, fingerprint)) in partitions.iter_mut().zip(data) {
                    p.index = index;
                    p.fingerprint = Some(fingerprint);
                }
            }
            initial = false;
            retry = Instant::now() + Duration::from_secs(12);
        }
        let due = Instant::now() >= retry;
        if due {
            retry = Instant::now() + Duration::from_secs(12);
        }
        for (root, p) in roots.iter().zip(&mut partitions) {
            let notified = p.watcher.as_mut().is_some_and(Watcher::changed);
            if p.watcher.as_ref().is_some_and(|w| !w.active()) {
                p.watcher = None;
            }
            if manual || notified || (due && (p.watcher.is_none() || p.failed)) {
                p.dirty = true;
                if p.watcher.is_none() {
                    p.watcher = Watcher::new(std::slice::from_ref(root)).ok();
                }
            }
        }
        manual = false;
        let dirty = partitions.iter().any(|p| p.dirty);
        if (dirty || respond)
            && let Some(update) = answer(&roots, &partitions, q, signal, warnings)
        {
            notify(update);
        }
        if !dirty {
            continue;
        }
        for (i, root) in roots.iter().enumerate() {
            if !partitions[i].dirty {
                continue;
            }
            if signal.stopped() {
                return;
            }
            let mut fresh = Index::default();
            let mut hash = DefaultHasher::new();
            let mut emitted = 0usize;
            let mut last_parent = PathBuf::new();
            let result = files::scan(
                std::slice::from_ref(root),
                |parent, name, folder| {
                    // Interleave quick queries against the last complete index
                    // during a slow rescan. Typing never restarts the walk.
                    if emitted.is_multiple_of(128)
                        && pending(&mut query, &mut manual, rx.try_iter())
                        && let Some(q) = &query
                        && let Some(update) = answer(&roots, &partitions, q, signal, warnings)
                    {
                        notify(update);
                    }
                    if parent.as_os_str() != last_parent.as_os_str() {
                        last_parent.clear();
                        last_parent.push(parent);
                        parent.hash(&mut hash);
                    }
                    emitted += 1;
                    (name, folder).hash(&mut hash);
                    fresh.add(parent, name, folder);
                },
                || signal.stopped(),
            );
            if signal.stopped() {
                return;
            }
            let p = &mut partitions[i];
            p.dirty = false;
            p.failed = result.is_err();
            p.skipped = result.unwrap_or(0) + emitted.saturating_sub(fresh.len());
            if p.failed {
                p.index = Index::default();
                p.fingerprint = None;
                p.watcher = None;
            } else {
                let fingerprint = hash.finish();
                changed |= p.fingerprint != Some(fingerprint);
                p.index = fresh;
                p.fingerprint = Some(fingerprint);
            }
            pending(&mut query, &mut manual, rx.try_iter());
            if let Some(q) = &query
                && let Some(update) = answer(&roots, &partitions, q, signal, warnings)
            {
                notify(update);
            }
        }
        if changed
            && !warnings.unresolved
            && !partitions.iter().any(|p| p.failed)
            && !signal.stopped()
        {
            warnings.save_failed = snapshot::save(&cache, &roots, &partitions, signal).is_err();
            changed = false;
            if warnings.save_failed
                && let Some(q) = &query
                && let Some(update) = answer(&roots, &partitions, q, signal, warnings)
            {
                notify(update);
            }
        }
    }
}

fn answer(
    roots: &[PathBuf],
    parts: &[Partition],
    q: &Query,
    signal: &Signal,
    warnings: IndexWarnings,
) -> Option<Update> {
    let stale = || signal.stale(q);
    if stale() {
        return None;
    }
    let busy = parts.iter().any(|p| p.dirty);
    // Counting unchecked matches can disclose an inaccessible name. Only
    // publish verified results, including the file-only alternative count.
    const VISIBLE: usize = 60;
    let verified = |folders| {
        let mut checks = files::Checks::new(roots);
        let mut checked = 0;
        let mut resolved = Vec::new();
        let hits = Index::search_verified(
            parts.iter().map(|p| &p.index),
            &q.text,
            folders,
            VISIBLE,
            stale,
            |hit| {
                if q.folders && !folders && hit.is_dir {
                    return false;
                }
                // Bound the number of retained ancestor handles even when a
                // restored index has many deleted or inaccessible candidates.
                if checked == VISIBLE {
                    checks = files::Checks::new(roots);
                    checked = 0;
                }
                checked += 1;
                let Some(target) = checks.resolve_result(&hit.path, hit.is_dir) else {
                    return false;
                };
                resolved.push(target);
                true
            },
        )?;
        debug_assert_eq!(hits.len(), resolved.len());
        Some(
            hits.into_iter()
                .zip(resolved)
                .map(|(mut hit, (path, identity, time))| {
                    hit.path = path;
                    let modified = time
                        .and_then(|v| v.duration_since(std::time::UNIX_EPOCH).ok())
                        .and_then(|v| crate::platform::reminder_time::format(v.as_secs()))
                        .map(|s| s[..10].to_owned())
                        .unwrap_or_default();
                    Verified {
                        hit,
                        identity,
                        modified,
                    }
                })
                .collect::<Vec<_>>(),
        )
    };
    let hits = verified(q.folders)?;
    let count = hits.len();
    let alternatives = if q.folders && count == 0 {
        verified(false)?.len()
    } else {
        0
    };
    let unavailable = parts.iter().all(|p| p.failed);
    let status = if busy && parts.iter().all(|p| p.index.is_empty()) {
        "正在建立文件索引…".into()
    } else if busy {
        "正在核对文件索引…".into()
    } else if unavailable {
        "目录不可用，按 F5 重试".into()
    } else if warnings.unresolved || parts.iter().any(|p| p.failed) {
        "部分目录不可用，按 F5 重试".into()
    } else if parts.iter().any(|p| p.skipped > 0) {
        "部分项目不可用".into()
    } else if warnings.save_failed {
        "未能缓存索引".into()
    } else if parts.iter().any(|p| p.watcher.is_none()) {
        "索引定时更新".into()
    } else if count == VISIBLE {
        "显示前 60 项".into()
    } else {
        String::new()
    };
    (!stale()).then_some(Update {
        serial: q.serial,
        roots: roots.to_vec(),
        hits,
        count,
        alternatives,
        status,
        busy,
        unavailable,
    })
}
