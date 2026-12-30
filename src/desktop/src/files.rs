//! One process-local index service shared by background maintenance and foreground queries.
#[path = "files/maintenance.rs"]
mod maintenance;
#[path = "files/parallel.rs"]
mod parallel;
#[path = "files/recall.rs"]
mod recall;
#[path = "files/scan.rs"]
mod scan;
pub(crate) use recall::Recall;
use scan::Segments;
#[cfg(test)]
#[path = "files/measure.rs"]
mod measure;
#[path = "files/snapshot.rs"]
mod snapshot;
#[cfg(test)]
#[path = "files/tests.rs"]
mod tests;

use crate::platform::files::{self, Watcher};
use crate::storage::FilePreferences;
use igo_core::files::{FileScope, Hit, Index};
use std::{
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

#[derive(Clone, PartialEq, Eq)]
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
    scope: FileScope,
    revision: u64,
}

#[derive(Default)]
struct Signal {
    blocks: snapshot::BlockKeys,
    excluded: Vec<PathBuf>,
    all_local: bool,
    auto_index: AtomicBool,
    searching: AtomicBool,
    maintenance: std::sync::Mutex<Option<(PathBuf, Arc<AtomicBool>)>>,
    stop: AtomicBool,
    revision: AtomicU64,
    paused: AtomicBool,
    scanned: AtomicU64,
    #[cfg(test)]
    walks: AtomicU64,
    engine: crate::storage::IndexEngine,
    wake: Wake,
    notified: Arc<AtomicBool>,
    parked: Arc<AtomicBool>,
    interactive: std::sync::Mutex<Option<Instant>>,
    progress: std::sync::Mutex<Progress>,
}
impl Signal {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
    fn stale(&self, q: &Query) -> bool {
        self.stopped() || self.revision.load(Ordering::Acquire) != q.revision
    }
}

#[derive(Clone, Default)]
pub(crate) struct Wake(Option<Arc<dyn Fn() + Send + Sync>>);
impl Wake {
    pub(crate) fn notify(&self) {
        if let Some(send) = &self.0 {
            send();
        }
    }
}

enum Command {
    Changed,
    Search(Query),
    Refresh,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    pub roots: Vec<RootProgress>,
    pub paused: bool,
    pub scanned: u64,
    pub unresolved: bool,
    pub save_failed: bool,
    pub ready: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RootProgress {
    pub path: PathBuf,
    pub count: usize,
    pub scanning: bool,
    pub failed: bool,
    pub skipped: usize,
    pub watching: bool,
    pub incremental: bool,
    pub pending_check: bool,
}

// The owner supplies the result sink at construction. Neither the presentation
// nor callers of these commands depend on threads, channels or index segments.
pub trait IndexService {
    fn search(&self, serial: u64, text: String, scope: FileScope);
    fn warm_up(&self) {
        self.search(0, String::new(), FileScope::All);
    }
    fn refresh(&self);
    fn pause(&self, paused: bool);
    fn set_auto_index(&self, enabled: bool);
    fn progress(&self) -> Progress;
}

impl IndexService for Worker {
    fn search(&self, serial: u64, text: String, scope: FileScope) {
        self.query(serial, text, scope)
    }
    fn refresh(&self) {
        Worker::refresh(self)
    }
    fn set_auto_index(&self, enabled: bool) {
        self.signal.auto_index.store(enabled, Ordering::Release);
        let _ = self.tx.send(Command::Changed);
    }
    fn pause(&self, paused: bool) {
        self.signal.paused.store(paused, Ordering::Release);
    }
    fn progress(&self) -> Progress {
        let mut p = self.signal.progress.lock().unwrap().clone();
        p.scanned = self.signal.scanned.load(Ordering::Relaxed);
        p.paused = self.signal.paused.load(Ordering::Acquire);
        if let Some((root, active)) = self.signal.maintenance.lock().unwrap().as_ref()
            && active.load(Ordering::Acquire)
            && let Some(item) = p.roots.iter_mut().find(|r| &r.path == root)
        {
            item.scanning = true;
            p.scanned = 0;
        }
        p
    }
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
        defaults: impl FnMut([bool; 3]) -> [Option<PathBuf>; 3] + Send + 'static,
        notify: impl Fn(Update) + Send + 'static,
    ) -> Self {
        Self::with_sources(cache, config, defaults, files::local_roots, notify)
    }
    fn with_sources(
        cache: PathBuf,
        config: FilePreferences,
        mut defaults: impl FnMut([bool; 3]) -> [Option<PathBuf>; 3] + Send + 'static,
        mut disks: impl FnMut() -> (Vec<PathBuf>, bool) + Send + 'static,
        notify: impl Fn(Update) + Send + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let changes = tx.clone();
        let notified = Arc::new(AtomicBool::new(false));
        let queued = notified.clone();
        let parked = Arc::new(AtomicBool::new(false));
        let cold = parked.clone();
        let signal = Arc::new(Signal {
            engine: config.engine,
            auto_index: AtomicBool::new(config.auto_index),
            notified,
            parked,
            wake: Wake(Some(Arc::new(move || {
                if !cold.load(Ordering::Acquire) && !queued.swap(true, Ordering::AcqRel) {
                    let _ = changes.send(Command::Changed);
                }
            }))),
            excluded: config.excluded.clone(),
            all_local: config.all_local,
            ..Default::default()
        });
        let token = signal.clone();
        let resolve = move || {
            let mut paths = Vec::new();
            let mut unresolved = false;
            if config.all_local {
                (paths, unresolved) = disks();
            } else if config.standard.contains(&true) {
                for (enabled, path) in config.standard.into_iter().zip(defaults(config.standard)) {
                    match (enabled, path) {
                        (true, Some(p)) => paths.push(p),
                        (true, None) => unresolved = true,
                        (false, _) => {}
                    }
                }
            }
            if !config.all_local {
                paths.extend_from_slice(&config.extra);
            }
            let mut roots = unique_roots(paths);
            roots.retain(|p| !files::is_excluded(p, &config.excluded));
            (roots, unresolved)
        };
        thread::spawn(move || run(cache, resolve, &token, rx, notify));
        Self { tx, signal }
    }
    pub fn query(&self, serial: u64, text: String, scope: impl Into<FileScope>) {
        self.signal
            .searching
            .store(!text.trim().is_empty(), Ordering::Release);
        if !text.trim().is_empty() {
            *self.signal.interactive.lock().unwrap() = Some(Instant::now());
        }
        let revision = self
            .signal
            .revision
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        let _ = self.tx.send(Command::Search(Query {
            serial,
            text,
            scope: scope.into(),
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
        let _ = self.tx.send(Command::Changed);
    }
}

pub const VISIBLE: usize = 60;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Cursor {
    pub device: String,
    pub journal: u64,
    pub next: u64,
}
impl Cursor {
    pub fn continues(&self, end: &Self) -> bool {
        self.device == end.device
            && self.journal == end.journal
            && self.next != 0
            && self.next <= end.next
    }
}
#[derive(Default)]
struct Partition {
    resume: bool,
    cursor: Option<Cursor>,
    index: Segments,
    changes: Vec<PathBuf>,
    checked_at: u64,
    pending_check: bool,
    retry_full: bool,
    retry_after: Option<Instant>,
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
    #[cfg(target_os = "macos")]
    use files::covers;
    #[cfg(windows)]
    let covers = |root: &std::path::Path, child: &std::path::Path| child.starts_with(root);
    let mut unique: Vec<PathBuf> = Vec::new();
    for root in roots {
        let normalized = files::normalize(&root).unwrap_or(root);
        if unique.iter().any(|existing| covers(existing, &normalized)) {
            continue;
        }
        unique.retain(|child| !covers(&normalized, child));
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
            Command::Changed => (),
        }
    }
    respond
}

fn run(
    cache: PathBuf,
    mut resolve: impl FnMut() -> (Vec<PathBuf>, bool),
    signal: &Arc<Signal>,
    rx: mpsc::Receiver<Command>,
    notify: impl Fn(Update),
) {
    // A watcher batch often leaves the visible page unchanged. Avoid rebuilding
    // the Slint model, selection and preview for the same verified answer.
    let mut last = None;
    let mut publish = |update: Update| {
        if update.unavailable || last.as_ref() != Some(&update) {
            last = Some(update.clone());
            notify(update);
        }
    };
    let mut roots = Vec::new();
    let mut warnings = IndexWarnings::default();
    let mut query = None;
    let mut partitions: Vec<Partition> = Vec::new();
    let mut initial = true;
    let mut manual = false;
    let mut retry = Instant::now();
    let mut changed = false;
    let mut saver = snapshot::Saver::default();
    let mut quiet = Instant::now();
    let mut asleep = false;
    let mut scheduler = maintenance::Scheduler::default();
    while !signal.stopped() {
        // A notification arriving during a scan can already have been drained
        // by pending(). Do not sleep before checking the actual watcher queues.
        let timeout = if signal.notified.swap(false, Ordering::AcqRel)
            || manual
            || partitions.iter().any(|p| p.retry_full)
        {
            Duration::ZERO
        } else if changed || saver.busy() {
            Duration::from_millis(250)
        } else if initial || asleep {
            Duration::from_secs(12)
        } else {
            retry
                .saturating_duration_since(Instant::now())
                .min(Duration::from_secs(12))
        };
        let next = match rx.recv_timeout(timeout) {
            Ok(value) => Some(value),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(_) => return,
        };
        if matches!(next, Some(Command::Changed)) && !signal.stopped() {
            signal.notified.store(false, Ordering::Release);
        }
        // Coalesce a burst without delaying a search, F5, or shutdown.
        let extra =
            if matches!(next, Some(Command::Changed)) && signal.all_local && !signal.stopped() {
                rx.recv_timeout(Duration::from_millis(180)).ok()
            } else {
                None
            };
        let mut respond = pending(
            &mut query,
            &mut manual,
            next.into_iter().chain(extra).chain(rx.try_iter()),
        );
        if respond || manual {
            quiet = Instant::now();
        }
        if manual {
            scheduler.cancel();
        }
        let completed = scheduler.poll(
            &roots,
            &mut partitions,
            signal,
            !initial
                && !manual
                && !respond
                && !signal.paused.load(Ordering::Acquire)
                && !signal.searching.load(Ordering::Acquire)
                && !changed
                && !saver.busy()
                && !warnings.save_failed,
        );
        if asleep {
            // The original watchers remain attached and maintain bounded
            // change queues. Overflow is handled by the usual full fallback.
            // A blank query cancels work when hiding or changing mode. It
            // must not reload a parked multi-million-row snapshot.
            if !manual
                && !completed
                && (!respond || query.as_ref().is_none_or(|q| q.text.trim().is_empty()))
            {
                continue;
            }
            asleep = false;
            signal.parked.store(false, Ordering::Release);
            let previous = partitions
                .iter_mut()
                .map(|p| {
                    p.dirty = true;
                    p.fingerprint.take()
                })
                .collect::<Vec<_>>();
            snapshot::restore(
                &cache,
                &roots,
                signal,
                &mut partitions,
                |parts, progress| {
                    let input = pending(&mut query, &mut manual, rx.try_iter());
                    if (input || progress)
                        && let Some(q) = query.as_ref()
                        && let Some(update) = answer(&roots, parts, q, signal, warnings)
                    {
                        publish(update);
                    }
                },
            );
            for (p, hash) in partitions.iter_mut().zip(previous) {
                p.resume = false;
                p.dirty = manual
                    || p.fingerprint.is_none()
                    || p.fingerprint != hash
                    || !p.watcher.as_ref().is_some_and(Watcher::current);
            }
            // current() was just checked above. Let the first answer precede
            // the next periodic volume discovery, including slow drives.
            retry = Instant::now();
            if partitions.iter().all(|p| !p.dirty) {
                retry += Duration::from_secs(1);
            }
            respond = true;
        }
        let Some(q) = query.as_ref() else {
            continue;
        };
        if signal.stopped() {
            return;
        }
        if let Some(failed) = saver.poll() {
            changed |= failed;
            respond |= failed != warnings.save_failed;
            warnings.save_failed = failed;
        }
        if manual {
            scheduler.cancel()
        }
        if completed && scheduler.publish(&roots, &mut partitions, signal) {
            respond = true;
            changed = true;
            quiet = Instant::now();
        }
        // Background file churn is not user activity.
        if signal.all_local
            && !changed
            && !respond
            && !manual
            && !warnings.save_failed
            && !scheduler.walking()
            && quiet.elapsed() >= Duration::from_secs(90)
            && query.as_ref().is_some_and(|q| q.text.trim().is_empty())
            && !signal.paused.load(Ordering::Acquire)
            && partitions.iter().all(|p| {
                p.fingerprint.is_some()
                    && !p.dirty
                    && !p.failed
                    && !p.retry_full
                    && p.watcher.is_some()
            })
            && partitions
                .iter()
                .flat_map(|p| p.index.iter())
                .map(Index::allocated_bytes)
                .sum::<usize>()
                >= 64 << 20
        {
            // Leave new notifications on their bounded watcher queues until
            // the snapshot is committed. Never park a partially saved index.
            if saver.busy() {
                continue;
            }
            for p in &mut partitions {
                p.index = Segments::default();
            }
            asleep = true;
            signal.parked.store(true, Ordering::Release);
            continue;
        }
        let mut replaced = false;
        if manual || Instant::now() >= retry {
            for p in &mut partitions {
                if p.watcher.as_ref().is_some_and(|w| !w.current()) {
                    // A successful F5 scan does not prove the old notification
                    // handle still belongs to this name. Rebind before scanning.
                    *p = Partition {
                        dirty: true,
                        ..Default::default()
                    };
                    replaced = true;
                }
            }
        }
        if initial || manual || replaced || (signal.all_local && Instant::now() >= retry) {
            // F5 also retries shell lookups. Keep the existing index for
            // unchanged scopes, and drop every stale watcher on remapping.
            let (paths, missing) = resolve();
            respond |=
                initial || manual || replaced || roots != paths || warnings.unresolved != missing;
            warnings.unresolved = missing;
            if roots != paths {
                if !initial && signal.all_local {
                    // Hotplug must not discard valid indexes and watchers on
                    // other volumes while the newly attached one is loading.
                    let mut previous: std::collections::HashMap<_, _> =
                        roots.into_iter().zip(partitions).collect();
                    partitions = paths
                        .iter()
                        .map(|path| {
                            previous.remove(path).unwrap_or_else(|| Partition {
                                dirty: true,
                                ..Default::default()
                            })
                        })
                        .collect();
                    changed = true;
                } else {
                    partitions.clear();
                    initial = true;
                    changed = false;
                }
                roots = paths;
                warnings.save_failed = false;
            }
        }
        if initial {
            if !signal.stale(q) {
                publish(Update {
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
                    watcher: Watcher::listening(std::slice::from_ref(root), signal.wake.clone())
                        .ok(),
                    dirty: true,
                    ..Default::default()
                });
            }
            if !manual && (!warnings.unresolved || signal.all_local) {
                snapshot::restore(
                    &cache,
                    &roots,
                    signal,
                    &mut partitions,
                    |current, progress| {
                        let input = pending(&mut query, &mut manual, rx.try_iter());
                        if (input || progress)
                            && let Some(q) = query.as_ref()
                            && let Some(update) = answer(&roots, current, q, signal, warnings)
                        {
                            publish(update);
                        }
                    },
                );
            }
            // Only V2 frames have a verified root identity and a fingerprint.
            // A live watcher covers changes from before decoding onwards.
            for p in &mut partitions {
                #[cfg(windows)]
                if signal.engine == crate::storage::IndexEngine::Standard
                    || !files::service_preview()
                {
                    p.resume = false;
                    p.cursor = None;
                }
                if signal.all_local
                    && !manual
                    && p.fingerprint.is_some()
                    && (!p.resume || p.watcher.is_none())
                {
                    p.resume = false;
                    p.cursor = None;
                    p.dirty = false;
                    p.pending_check = true;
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
            let mut changes = p
                .watcher
                .as_mut()
                .and_then(Watcher::take_changes)
                .and_then(|v| scan::affected(root, v, &signal.excluded));
            if !p.changes.is_empty() && !p.resume {
                let mut queued = std::mem::take(&mut p.changes);
                if let Some(more) = changes {
                    if more.is_empty() {
                        queued.clear()
                    } else {
                        queued.extend(more)
                    }
                }
                changes = scan::affected(root, queued, &signal.excluded);
            }
            if p.watcher.as_ref().is_some_and(|w| !w.active()) {
                p.watcher = None;
            }
            let retry_watch = (p.watcher.is_none() || p.failed)
                && p.retry_after.is_none_or(|when| Instant::now() >= when);
            if signal.all_local && !manual && !p.dirty && p.fingerprint.is_some() {
                // A queue overflow or a transient missing parent is not a
                // reason to repeatedly walk an entire volume.
                if changes.as_ref().is_some_and(Vec::is_empty) || p.retry_full {
                    p.pending_check = true;
                    p.cursor = None;
                    p.retry_full = false;
                    respond = true;
                    changes = changes.filter(|v| !v.is_empty());
                }
                if retry_watch {
                    p.watcher =
                        Watcher::listening(std::slice::from_ref(root), signal.wake.clone()).ok();
                    p.retry_after = Some(Instant::now() + Duration::from_secs(300));
                    p.pending_check = true;
                    respond = true;
                }
            }
            if manual || p.watcher.is_none() {
                p.resume = false;
            }
            let full = manual
                || p.dirty
                || p.retry_full
                || (retry_watch && (!signal.all_local || p.fingerprint.is_none()));
            if full || changes.is_some() {
                // Preserve live events queued while the old generation decoded.
                if p.resume
                    && let Some(events) = changes.as_ref()
                {
                    if events.is_empty() {
                        p.resume = false;
                        p.pending_check = true;
                        p.dirty = false;
                        p.cursor = None;
                        changed = true;
                        respond = true;
                        continue;
                    } else {
                        p.changes.extend_from_slice(events);
                    }
                }
                if !p.resume {
                    p.changes = if full {
                        vec![]
                    } else {
                        changes.unwrap_or_default()
                    };
                }
                p.retry_full = false;
                // Live deltas keep the published generation searchable. Only
                // a full walk or journal replay should put queries in limbo.
                p.dirty = full || p.resume || p.changes.is_empty();
                if p.watcher.is_none() {
                    p.watcher =
                        Watcher::listening(std::slice::from_ref(root), signal.wake.clone()).ok();
                }
            }
        }
        manual = false;
        let dirty = partitions.iter().any(|p| p.dirty);
        if dirty {
            signal.scanned.store(0, Ordering::Relaxed);
        }
        if (dirty || respond)
            && let Some(q) = query.as_ref()
            && let Some(update) = answer(&roots, &partitions, q, signal, warnings)
        {
            publish(update);
        }
        if dirty || partitions.iter().any(|p| !p.changes.is_empty()) {
            changed |= scan::round(&roots, &mut partitions, signal, |current, progress| {
                let queued = manual;
                let input = pending(&mut query, &mut manual, rx.try_iter());
                if (input || progress || manual != queued)
                    && let Some(q) = query.as_ref()
                    && let Some(mut update) = answer(&roots, current, q, signal, warnings)
                {
                    // F5 can arrive while a live delta is paused. Acknowledge
                    // it now, even if the full pass cannot start yet.
                    if manual && !update.busy {
                        update.busy = true;
                        update.status = "正在核对文件索引…".into();
                    }
                    publish(update);
                }
            });
        }
        if changed
            && (!warnings.unresolved || signal.all_local)
            && !partitions.iter().any(|p| p.failed || p.retry_full)
            && !signal.stopped()
            && saver.start(&cache, &roots, &partitions, signal)
        {
            changed = false;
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
    *signal.progress.lock().unwrap() = Progress {
        ready: true,
        unresolved: warnings.unresolved,
        save_failed: warnings.save_failed,
        roots: roots
            .iter()
            .zip(parts)
            .map(|(root, p)| RootProgress {
                path: root.clone(),
                count: p.index.iter().map(Index::len).sum(),
                scanning: p.dirty || p.retry_full,
                failed: p.failed,
                skipped: p.skipped,
                watching: p.watcher.is_some(),
                incremental: p.cursor.is_some(),
                pending_check: p.pending_check,
            })
            .collect(),
        ..Default::default()
    };
    let stale = || signal.stale(q);
    if stale() {
        return None;
    }
    let busy = parts
        .iter()
        .any(|p| p.dirty || (p.retry_full && !(signal.all_local && p.fingerprint.is_some())));
    // Counting unchecked matches can disclose an inaccessible name. Only
    // publish verified results, including the file-only alternative count.
    let verified = |scope| {
        let allowed = |hit: &Hit| {
            !(q.scope == FileScope::Folders && scope == FileScope::All && hit.is_dir)
                && !files::is_excluded(&hit.path, &signal.excluded)
        };
        let candidates = Index::search_segments(
            parts.iter().flat_map(|p| p.index.iter()),
            &q.text,
            scope,
            VISIBLE,
            stale,
            allowed,
        )?;
        if candidates.is_empty() {
            return Some(Vec::new());
        }
        let check = |checks: &mut files::Checks, hit: &Hit| -> Option<Verified> {
            let (path, identity, time) = checks.resolve_result(&hit.path, hit.is_dir)?;
            if files::is_excluded(&path, &signal.excluded) {
                return None;
            }
            let modified = time
                .and_then(|v| v.duration_since(std::time::UNIX_EPOCH).ok())
                .and_then(|v| crate::platform::reminder_time::format(v.as_secs()))
                .map(|s| s[..10].to_owned())
                .unwrap_or_default();
            Some(Verified {
                modified,
                identity,
                hit: Hit {
                    path,
                    ..hit.clone()
                },
            })
        };
        // Overlap metadata reads on long result pages. Each group owns its
        // ancestor guards. Merge in rank order, not IO completion order.
        let batch = |hits: &[Hit]| {
            let mut checks = files::Checks::new(roots);
            hits.iter()
                .map(|hit| {
                    if stale() {
                        None
                    } else {
                        check(&mut checks, hit)
                    }
                })
                .collect::<Vec<_>>()
        };
        let page = if candidates.len() < 24 {
            batch(&candidates)
        } else {
            thread::scope(|pool| {
                let mut chunks = candidates.chunks(candidates.len().div_ceil(3));
                let first = chunks.next().unwrap();
                let jobs = chunks
                    .map(|chunk| {
                        (
                            chunk,
                            thread::Builder::new().spawn_scoped(pool, move || batch(chunk)),
                        )
                    })
                    .collect::<Vec<_>>();
                let mut page = batch(first);
                for (chunk, job) in jobs {
                    page.extend(match job {
                        Ok(h) => h.join().expect("metadata worker failed"),
                        Err(_) => batch(chunk),
                    });
                }
                page
            })
        };
        if stale() {
            return None;
        }
        let mut result = page.into_iter().flatten().collect::<Vec<_>>();
        if candidates.len() == VISIBLE && result.len() < VISIBLE {
            // Only rejected candidates need a tail. Do not touch the disk a
            // second time for the prefix already checked by this request.
            let mut skip = candidates.len();
            let mut checked = 0;
            let mut checks = files::Checks::new(roots);
            Index::search_segments(
                parts.iter().flat_map(|p| p.index.iter()),
                &q.text,
                scope,
                VISIBLE - result.len(),
                stale,
                |hit| {
                    if !allowed(hit) {
                        return false;
                    }
                    if skip > 0 {
                        skip -= 1;
                        return false;
                    }
                    if checked == VISIBLE {
                        checks = files::Checks::new(roots);
                        checked = 0
                    }
                    checked += 1;
                    if let Some(item) = check(&mut checks, hit) {
                        result.push(item);
                        true
                    } else {
                        false
                    }
                },
            )?;
        }
        (!stale()).then_some(result)
    };
    // Keep indexing and reporting progress, but never inspect candidates
    // or publish file names and alternative counts until the user types.
    let blank = q.text.trim().is_empty();
    let hits = if blank {
        Vec::new()
    } else {
        verified(q.scope)?
    };
    let count = hits.len();
    let alternatives = if !blank && q.scope == FileScope::Folders && count == 0 {
        verified(FileScope::All)?.len()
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
        "监听不可用，按 F5 核对".into()
    } else if count == 0 && !blank && parts.iter().any(|p| p.pending_check) {
        "离线变化待核对，按 F5 更新".into()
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
