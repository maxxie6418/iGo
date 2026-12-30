//! A worker owns the watches and publishes results. A bounded pool walks the
//! disks, so the query path never has to wait for a slow directory read.
use super::{Partition, Signal, files};
use igo_core::files::Index;
use std::{
    collections::BTreeSet,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

pub(super) const ROWS: usize = 16 * 1024;

#[derive(Clone, Default)]
pub(super) struct Segments(pub Vec<Arc<Index>>);
impl Segments {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn iter(&self) -> impl Iterator<Item = &Index> {
        self.0.iter().map(Arc::as_ref)
    }
    #[cfg(test)]
    pub fn add(&mut self, parent: &Path, name: &str, dir: bool) {
        if self.0.is_empty() {
            self.0.push(Arc::default());
        }
        Arc::get_mut(&mut self.0[0]).unwrap().add(parent, name, dir);
    }

    // Reuse immutable segments outside the change set, including siblings of
    // moved directories. Work on the scanner, never on the query thread.
    fn retain(&self, delta: &Delta, signal: &Signal) -> Self {
        let mut kept = Vec::new();
        for segment in &self.0 {
            if signal.stopped() {
                break;
            }
            if !segment.parents().any(|path| delta.replaces(path)) {
                kept.push(segment.clone());
                continue;
            }
            let mut remaining = segment.copy_groups(|path| !delta.replaces(path));
            if !remaining.is_empty() {
                remaining.compact();
                kept.push(Arc::new(remaining));
            }
        }
        Self(kept)
    }
}

struct Delta {
    parents: BTreeSet<PathBuf>,
    items: BTreeSet<PathBuf>,
}

impl Delta {
    fn new(changes: Vec<PathBuf>) -> Self {
        let mut items = BTreeSet::new();
        let mut parents = BTreeSet::new();
        // A changed directory is enumerated recursively. Descendants must
        // not become independent jobs or their rows could be published twice.
        for item in changes {
            if !items.last().is_some_and(|p: &PathBuf| item.starts_with(p)) {
                parents.insert(item.parent().unwrap().to_owned());
                items.insert(item);
            }
        }
        Self { parents, items }
    }

    fn replaces(&self, parent: &Path) -> bool {
        // With disjoint subtrees only the closest predecessor can cover it.
        self.parents.contains(parent)
            || self
                .items
                .range::<Path, _>((
                    std::ops::Bound::Unbounded,
                    std::ops::Bound::Included(parent),
                ))
                .next_back()
                .is_some_and(|root| parent.starts_with(root))
    }

    fn scan(
        &self,
        signal: &Signal,
        mut emit: impl FnMut(&Path, &str, bool),
    ) -> Result<usize, String> {
        let mut subtrees = Vec::new();
        let mut skipped = 0;
        for parent in &self.parents {
            if signal.stopped() {
                return Err("扫描已取消".into());
            }
            skipped += files::scan_filtered(
                std::slice::from_ref(parent),
                &signal.excluded,
                false,
                |dir, name, folder| {
                    if folder {
                        let child = dir.join(name);
                        if self.items.contains(&child) {
                            subtrees.push(child);
                        }
                    }
                    emit(dir, name, folder);
                },
                || signal.stopped(),
            )?;
        }
        if !subtrees.is_empty() {
            skipped +=
                files::scan_filtered(&subtrees, &signal.excluded, true, emit, || signal.stopped())?;
        }
        Ok(skipped)
    }
}

// None means no relevant change. Empty explicitly requests a full walk.
pub(super) fn affected(
    root: &Path,
    mut changes: Vec<PathBuf>,
    excluded: &[PathBuf],
) -> Option<Vec<PathBuf>> {
    if changes.is_empty() {
        return Some(vec![]);
    }
    if changes.iter().any(|path| {
        !path.starts_with(root)
            || path == root
            || path
                .components()
                .any(|c| c == std::path::Component::ParentDir)
    }) {
        return Some(vec![]);
    }
    changes.retain(|path| !files::is_excluded(path, excluded));
    changes.sort_unstable();
    changes.dedup();
    (!changes.is_empty()).then_some(changes)
}

struct Job {
    old_cursor: Option<super::Cursor>,
    replay: Option<Segments>,
    queued: Vec<PathBuf>,
    slot: usize,
    root: PathBuf,
    delta: Option<(Delta, Segments)>,
    preview: bool,
}
enum Event {
    Anchor(usize, Option<super::Cursor>),
    Reused(usize),
    Deferred(usize),
    Kept(usize, Segments),
    Block(usize, Arc<Index>),
    Complete(usize, Result<(usize, u64), String>),
}

fn walk(job: &Job, signal: &Signal, tx: &mpsc::SyncSender<Event>) {
    let mut update = None;
    #[cfg(windows)]
    let mut fast = None;
    if job.delta.is_none() {
        // The engine preference controls the optional Windows service only.
        let end = (signal.all_local
            && (!cfg!(windows) || signal.engine != crate::storage::IndexEngine::Standard))
            .then(|| files::checkpoint(&job.root))
            .flatten();
        #[cfg(windows)]
        {
            fast = end.clone();
        }
        let _ = tx.send(Event::Anchor(job.slot, end.clone()));
        if let (Some(old), Some(end), Some(index)) = (&job.old_cursor, &end, &job.replay)
            && old.continues(end)
            && let Some(mut paths) = files::replay(&job.root, old, end, &signal.excluded)
        {
            paths.extend_from_slice(&job.queued);
            if paths.is_empty() {
                let _ = tx.send(Event::Reused(job.slot));
                return;
            }
            match affected(&job.root, paths, &signal.excluded) {
                None => {
                    let _ = tx.send(Event::Reused(job.slot));
                    return;
                }
                Some(paths) if !paths.is_empty() => {
                    update = Some((Delta::new(paths), index.clone()))
                }
                _ => (),
            }
        }
        // Missing or discontinuous history must not convert every restart
        // into a foreground walk. Keep the verified cache and live events.
        if update.is_none()
            && let Some(index) = &job.replay
        {
            let _ = tx.send(Event::Deferred(job.slot));
            if job.queued.is_empty() {
                let _ = tx.send(Event::Reused(job.slot));
                return;
            }
            update = Some((Delta::new(job.queued.clone()), index.clone()));
        }
    }
    #[cfg(windows)]
    if update.is_none()
        && let Some(anchor) = fast
    {
        let mut db = Index::default();
        let mut built = Vec::new();
        let mut hash = DefaultHasher::new();
        let mut count = 0usize;
        let mut invalid = 0;
        // Stage the service result privately. Never mix an interrupted stream
        // with a second enumeration from the standard fallback.
        let result = files::enumerate(
            &job.root,
            &anchor,
            &signal.excluded,
            |dir, name, folder| {
                if count.is_multiple_of(256) {
                    while signal.paused.load(Ordering::Acquire) && !signal.stopped() {
                        thread::sleep(Duration::from_millis(60))
                    }
                    if count > 0 {
                        signal.scanned.fetch_add(256, Ordering::Relaxed);
                    }
                }
                count += 1;
                (dir, name, folder).hash(&mut hash);
                let before = db.len();
                db.add(dir, name, folder);
                invalid += usize::from(db.len() == before);
                if db.len() == ROWS {
                    db.compact();
                    built.push(Arc::new(std::mem::take(&mut db)));
                }
            },
            || signal.stopped(),
        );
        if signal.stopped() {
            return;
        }
        if result.is_ok() {
            if !db.is_empty() {
                db.compact();
                built.push(Arc::new(db));
            }
            signal.scanned.fetch_add(
                ((count.saturating_sub(1) % 256) + usize::from(count > 0)) as u64,
                Ordering::Relaxed,
            );
            if let Some(end) = files::checkpoint(&job.root)
                && let Some(paths) = files::replay(&job.root, &anchor, &end, &signal.excluded)
            {
                let _ = tx.send(Event::Anchor(job.slot, Some(end)));
                let pending = if paths.is_empty() {
                    None
                } else {
                    affected(&job.root, paths, &signal.excluded)
                };
                match pending {
                    None => {
                        for segment in built {
                            if tx.send(Event::Block(job.slot, segment)).is_err() {
                                return;
                            }
                        }
                        let _ = tx.send(Event::Complete(job.slot, Ok((invalid, hash.finish()))));
                        return;
                    }
                    Some(paths) if !paths.is_empty() && invalid == 0 => {
                        update = Some((Delta::new(paths), Segments(built)));
                    }
                    _ => (),
                }
            }
            if update.is_none() {
                signal.scanned.fetch_sub(count as u64, Ordering::Relaxed);
            }
        } else {
            signal.scanned.fetch_sub(
                (count.saturating_sub(1) / 256 * 256) as u64,
                Ordering::Relaxed,
            );
        }
        if update.is_none() {
            let _ = tx.send(Event::Anchor(job.slot, None));
        }
    }
    let mut pace = crate::platform::index_budget::Budget::new();
    let mut entries = 0usize;
    let mut hash = DefaultHasher::new();
    let mut last = PathBuf::new();
    let mut invalid = 0;
    let mut db = Index::default();
    let flush = |db: &mut Index| {
        if !db.is_empty() {
            db.compact();
            let _ = tx.send(Event::Block(job.slot, Arc::new(std::mem::take(db))));
        }
    };
    let mut emit = |parent: &Path, name: &str, folder: bool| {
        if entries.is_multiple_of(256) {
            if signal.paused.load(Ordering::Acquire) {
                while signal.paused.load(Ordering::Acquire) && !signal.stopped() {
                    thread::sleep(Duration::from_millis(60));
                }
                pace.resume();
            }
            if signal.stopped() {
                return;
            }
            let typing = signal
                .interactive
                .lock()
                .unwrap()
                .is_some_and(|t| t.elapsed() < Duration::from_millis(950));
            pace.yield_to_user(typing);
        }
        entries += 1;
        if entries.is_multiple_of(256) {
            signal.scanned.fetch_add(256, Ordering::Relaxed);
        }
        if parent.as_os_str() != last.as_os_str() {
            last.clear();
            last.push(parent);
            parent.hash(&mut hash);
        }
        (name, folder).hash(&mut hash);
        let before = db.len();
        db.add(parent, name, folder);
        invalid += usize::from(before == db.len());
        if db.len() >= ROWS {
            flush(&mut db);
        }
    };
    let outcome = if let Some((delta, old)) = job.delta.as_ref().or(update.as_ref()) {
        let kept = old.retain(delta, signal);
        if tx.send(Event::Kept(job.slot, kept)).is_err() {
            return;
        }
        delta.scan(signal, &mut emit)
    } else if signal.all_local {
        #[cfg(test)]
        signal.walks.fetch_add(1, Ordering::Relaxed);
        super::parallel::walk(&job.root, signal, &mut emit)
    } else {
        files::scan_filtered(
            std::slice::from_ref(&job.root),
            &signal.excluded,
            true,
            &mut emit,
            || signal.stopped(),
        )
    };
    if signal.stopped() {
        return;
    }
    signal
        .scanned
        .fetch_add((entries % 256) as u64, Ordering::Relaxed);
    flush(&mut db);
    let _ = tx.send(Event::Complete(
        job.slot,
        outcome.map(|skipped| (skipped + invalid, hash.finish())),
    ));
}

/// Publish cold segments progressively. A reconciled tree replaces the
/// previous generation atomically to avoid duplicate or missing entries.
pub(super) fn round(
    roots: &[PathBuf],
    parts: &mut [Partition],
    signal: &Signal,
    mut pump: impl FnMut(&[Partition], bool),
) -> bool {
    let mut jobs = Vec::new();
    for (slot, p) in parts.iter_mut().enumerate() {
        if p.dirty || !p.changes.is_empty() {
            let changes = std::mem::take(&mut p.changes);
            let resume = std::mem::take(&mut p.resume);
            let (delta, queued) = if resume {
                (None, changes)
            } else {
                (
                    (!changes.is_empty()).then(|| (Delta::new(changes), p.index.clone())),
                    vec![],
                )
            };
            jobs.push(Job {
                old_cursor: p.cursor.clone(),
                replay: resume.then(|| p.index.clone()),
                queued,
                slot,
                root: roots[slot].clone(),
                preview: !resume && p.index.is_empty() && delta.is_none(),
                delta,
            });
        }
    }
    let mut replaying = vec![false; parts.len()];
    let mut staging = vec![Segments::default(); parts.len()];
    let mut changed = false;
    let next = AtomicUsize::new(0);
    thread::scope(|scope| {
        let (tx, rx) = mpsc::sync_channel(8);
        for _ in 0..jobs.len().min(4) {
            let tx = tx.clone();
            let jobs = &jobs;
            let next = &next;
            scope.spawn(move || {
                crate::platform::index_budget::lower_priority();
                while !signal.stopped() {
                    let Some(job) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) else {
                        break;
                    };
                    walk(job, signal, &tx);
                }
            });
        }
        drop(tx);
        let mut last = None::<Instant>;
        while !signal.stopped() {
            let mut publish = false;
            match rx.recv_timeout(Duration::from_millis(12)) {
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Ok(Event::Anchor(i, cursor)) => {
                    changed |= parts[i].cursor != cursor;
                    parts[i].cursor = cursor;
                }
                Ok(Event::Deferred(i)) => {
                    parts[i].pending_check = true;
                    parts[i].cursor = None;
                    changed = true;
                }
                Ok(Event::Reused(i)) => {
                    parts[i].dirty = false;
                    parts[i].failed = false;
                    publish = true;
                }
                Ok(Event::Kept(i, kept)) => {
                    replaying[i] = true;
                    staging[i] = kept
                }
                Ok(Event::Block(i, segment)) => {
                    let job = jobs.iter().find(|j| j.slot == i).unwrap();
                    if job.preview && !replaying[i] {
                        parts[i].index.0.push(segment);
                        publish = last.is_none_or(|t| t.elapsed() >= Duration::from_millis(280));
                    } else if !replaying[i]
                        && job.delta.is_none()
                        && let Some(old) = parts[i].index.0.get(staging[i].0.len())
                        && old.same_rows(&segment)
                    {
                        staging[i].0.push(old.clone());
                    } else {
                        staging[i].0.push(segment);
                    }
                }
                Ok(Event::Complete(i, result)) => {
                    let job = jobs.iter().find(|j| j.slot == i).unwrap();
                    let p = &mut parts[i];
                    p.dirty = false;
                    let fresh = std::mem::take(&mut staging[i]);
                    if !replaying[i] && job.delta.is_none() {
                        if let Ok((skipped, hash)) = result {
                            changed |= p.fingerprint != Some(hash);
                            if !job.preview {
                                p.index = fresh;
                            }
                            if skipped > 0 {
                                p.cursor = None;
                            }
                            p.skipped = skipped;
                            p.failed = false;
                            p.fingerprint = Some(hash);
                            p.pending_check = p.watcher.is_none();
                            // Refresh the timestamp even when the listing is unchanged.
                            if signal.all_local {
                                p.checked_at = super::maintenance::now();
                                changed = true;
                            }
                        } else {
                            *p = Partition {
                                failed: true,
                                ..Default::default()
                            };
                        }
                        // Start the retry window after the walk, even on a slow
                        // or disconnected disk with no usable watcher.
                        p.retry_after = Some(
                            Instant::now()
                                + Duration::from_secs(if signal.all_local { 300 } else { 12 }),
                        );
                    } else if let Ok((skipped, _)) = result {
                        p.index = fresh;
                        if skipped > 0 {
                            p.cursor = None;
                        }
                        p.skipped = p.skipped.max(skipped);
                        p.fingerprint = Some(0);
                        changed = true;
                    } else {
                        // Never publish a half-enumerated batch. Old rows
                        // still require live verification while we reconcile.
                        p.cursor = None;
                        p.retry_full = true;
                    }
                    publish = true;
                }
            }
            if publish {
                last = Some(Instant::now());
            }
            pump(parts, publish);
        }
        // Disconnect even when cancelled with a full producer queue.
        drop(rx);
    });
    changed
}
