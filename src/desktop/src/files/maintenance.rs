//! One idle-only, resumable volume walk. Search and live updates continue on
//! the published generation. A second watcher bridges the whole survey.
use super::*;
use crate::platform::index_budget::{self, Load};
use std::time::{SystemTime, UNIX_EPOCH};

const DAY: u64 = 86400;
pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn due(p: &Partition, time: u64) -> bool {
    p.pending_check
        && !p.failed
        && !p.dirty
        && p.fingerprint.is_some()
        && (p.checked_at > time || time.saturating_sub(p.checked_at) >= DAY)
        && p.retry_after.is_none_or(|t| Instant::now() >= t)
}

struct Survey {
    root: PathBuf,
    index: Segments,
    skipped: usize,
}
struct Task {
    watch: Watcher,
    running: Arc<AtomicBool>,
    root: PathBuf,
    cancel: Arc<AtomicBool>,
    handle: thread::JoinHandle<Option<Survey>>,
}
#[derive(Default)]
pub(super) struct Scheduler {
    task: Option<Task>,
    ready: Option<(Survey, Watcher)>,
    next: Option<Instant>,
}
impl Scheduler {
    pub fn walking(&self) -> bool {
        self.task
            .as_ref()
            .is_some_and(|t| t.running.load(Ordering::Acquire))
    }
    pub fn cancel(&mut self) {
        if let Some(task) = self.task.take() {
            task.cancel.store(true, Ordering::Release);
            task.running.store(false, Ordering::Release);
        }
        self.ready = None;
    }
    pub fn poll(
        &mut self,
        roots: &[PathBuf],
        parts: &mut [Partition],
        signal: &Arc<Signal>,
        allow: bool,
    ) -> bool {
        if !signal.all_local || !signal.auto_index.load(Ordering::Acquire) {
            self.cancel();
            return false;
        }
        if let Some(task) = &self.task {
            if !roots.contains(&task.root) {
                self.cancel();
                return false;
            }
            if !task.handle.is_finished() {
                return false;
            }
            let task = self.task.take().unwrap();
            *signal.maintenance.lock().unwrap() = None;
            self.ready = task.handle.join().ok().flatten().map(|s| (s, task.watch));
            if self.ready.is_none()
                && let Some(i) = roots.iter().position(|p| p == &task.root)
            {
                parts[i].retry_after = Some(Instant::now() + Duration::from_secs(1800));
            }
            self.next = Some(Instant::now() + Duration::from_secs(60));
            return self.ready.is_some();
        }
        if !allow || self.next.is_some_and(|t| Instant::now() < t) {
            return false;
        }
        self.next = Some(Instant::now() + Duration::from_secs(30));
        let time = now();
        let Some(i) = parts
            .iter()
            .position(|p| p.watcher.is_some() && due(p, time))
        else {
            return false;
        };
        if !index_budget::maintenance_idle() {
            return false;
        }
        let root = roots[i].clone();
        let Ok(watch) = Watcher::listening(std::slice::from_ref(&root), signal.wake.clone()) else {
            return false;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let running = Arc::new(AtomicBool::new(false));
        let active = running.clone();
        let (path, stop, control) = (root.clone(), cancel.clone(), signal.clone());
        if let Ok(handle) = thread::Builder::new()
            .name("idle volume check".into())
            .spawn(move || {
                index_budget::lower_priority();
                survey(
                    path,
                    &control,
                    &stop,
                    &active,
                    index_budget::maintenance_idle,
                    Load::sample,
                    Load::quiet_since,
                )
            })
        {
            *signal.maintenance.lock().unwrap() = Some((root.clone(), running.clone()));
            self.task = Some(Task {
                root,
                cancel,
                handle,
                watch,
                running,
            });
        }
        false
    }

    pub fn publish(&mut self, roots: &[PathBuf], parts: &mut [Partition], signal: &Signal) -> bool {
        let Some((result, mut watch)) = self.ready.take() else {
            return false;
        };
        let Some(i) = roots.iter().position(|p| *p == result.root) else {
            return false;
        };
        let p = &mut parts[i];
        if !p.pending_check || p.dirty || !watch.current() {
            return false;
        }
        let events = watch
            .take_changes()
            .and_then(|events| scan::affected(&result.root, events, &signal.excluded));
        if events.as_ref().is_some_and(Vec::is_empty) || !watch.active() {
            p.retry_after = Some(Instant::now() + Duration::from_secs(1800));
            return false;
        }
        // Discard the old watch queue only with the replacement watch already live.
        p.watcher = Some(watch);
        let mut index = result.index;
        for (next, existing) in index.0.iter_mut().zip(&p.index.0) {
            if next.same_rows(existing) {
                *next = existing.clone();
            }
        }
        p.index = index;
        p.skipped = result.skipped;
        p.fingerprint = Some(0);
        p.cursor = None;
        p.resume = false;
        p.pending_check = false;
        p.checked_at = now();
        p.changes = events.unwrap_or_default();
        true
    }
}
impl Drop for Scheduler {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn survey<T>(
    root: PathBuf,
    signal: &Signal,
    cancel: &AtomicBool,
    running: &AtomicBool,
    idle: impl Fn() -> bool,
    measure: impl Fn(&std::path::Path) -> Option<T>,
    quiet_since: impl Fn(&T, &T) -> bool,
) -> Option<Survey> {
    let stop = || signal.stopped() || cancel.load(Ordering::Acquire);
    let mut reader = files::IdleReader::default();

    let mut pending = vec![root.clone()];
    let mut index = Segments::default();
    let mut db = Index::default();
    let mut skipped = 0;
    let mut sample = None;
    let mut next = Instant::now();
    let mut allocated = 0;
    let mut rows = Vec::<(String, bool)>::new();
    while !pending.is_empty() {
        if stop() {
            return None;
        }
        if Instant::now() >= next
            || signal.paused.load(Ordering::Acquire)
            || signal.searching.load(Ordering::Acquire)
        {
            reader.release();
            if signal.paused.load(Ordering::Acquire)
                || signal.searching.load(Ordering::Acquire)
                || !idle()
            {
                running.store(false, Ordering::Release);
                sample = None;
                for _ in 0..20 {
                    if stop() {
                        return None;
                    }
                    thread::sleep(Duration::from_millis(250));
                }
                continue;
            }
            let current = measure(&root)?;
            let quiet = sample.as_ref().is_some_and(|s| quiet_since(&current, s));
            running.store(quiet && !stop(), Ordering::Release);
            sample = Some(current);
            if !quiet {
                thread::sleep(Duration::from_secs(1));
                continue;
            }
            next = Instant::now() + Duration::from_secs(1);
        }
        let path = pending.last()?;
        if path != &root && !files::can_descend(&root, path) {
            skipped += 1;
            pending.pop();
            continue;
        }
        rows.clear();
        let interrupted = std::cell::Cell::new(false);
        let read = reader.read(
            path,
            &signal.excluded,
            |_, name, dir| rows.push((name.to_owned(), dir)),
            || {
                let pause = stop()
                    || signal.paused.load(Ordering::Acquire)
                    || signal.searching.load(Ordering::Acquire);
                interrupted.set(interrupted.get() || pause);
                pause
            },
        );
        if interrupted.get() {
            reader.release();
            next = Instant::now();
            continue;
        }
        let path = pending.pop()?;
        match read {
            Err(_) if path == root => return None,
            Err(_) => {
                skipped += 1;
                continue;
            }
            Ok(n) => skipped += n,
        }
        for (name, folder) in rows.drain(..) {
            if folder {
                pending.push(path.join(&name));
            }
            let before = db.len();
            db.add(&path, &name, folder);
            skipped += usize::from(before == db.len());
            if db.len() >= scan::ROWS {
                db.compact();
                allocated += db.allocated_bytes();
                if allocated > 512 << 20 {
                    return None;
                }
                index.0.push(Arc::new(std::mem::take(&mut db)));
            }
        }
    }
    if !db.is_empty() {
        db.compact();
        index.0.push(Arc::new(db))
    }
    Some(Survey {
        root,
        index,

        skipped,
    })
}

#[test]
fn only_offline_gaps_past_the_daily_limit_are_eligible() {
    let mut p = Partition {
        checked_at: DAY,
        fingerprint: Some(5),
        ..Default::default()
    };
    assert!(!due(&p, DAY * 2));
    p.pending_check = true;
    assert!(!due(&p, DAY * 2 - 1));
    assert!(due(&p, DAY * 2));
    p.retry_after = Some(Instant::now() + Duration::from_secs(30));
    assert!(!due(&p, DAY * 3));
}

#[test]
fn survey_waits_for_disk_and_publishes_only_finished_rows() {
    let tmp = tempfile::tempdir_in(crate::storage::test_base()).unwrap();
    let root = files::normalize(tmp.path()).unwrap();
    let inner = root.join("inner");
    let blocked = root.join("excluded");
    std::fs::create_dir(&inner).unwrap();
    std::fs::create_dir(&blocked).unwrap();
    std::fs::write(inner.join("visible.md"), []).unwrap();
    std::fs::write(blocked.join("hidden.md"), []).unwrap();
    let signal = Signal {
        all_local: true,
        excluded: vec![blocked],
        ..Default::default()
    };
    let cancel = AtomicBool::new(false);
    let running = AtomicBool::new(false);
    let watch = Watcher::new(std::slice::from_ref(&root)).unwrap();
    let samples = AtomicU64::new(0);
    let power_checks = AtomicU64::new(0);
    let result = survey(
        root.clone(),
        &signal,
        &cancel,
        &running,
        || power_checks.fetch_add(1, Ordering::Relaxed) > 0,
        |_| Some(samples.fetch_add(1, Ordering::Relaxed)),
        |n, _| *n >= 2,
    )
    .unwrap();
    assert!(power_checks.load(Ordering::Relaxed) > samples.load(Ordering::Relaxed));
    assert!(samples.load(Ordering::Relaxed) >= 3);
    assert!(running.load(Ordering::Relaxed));
    let mut scheduler = Scheduler::default();
    scheduler.ready.replace((result, watch));
    let mut partitions = [Partition {
        pending_check: true,
        ..Default::default()
    }];
    assert!(scheduler.publish(std::slice::from_ref(&root), &mut partitions, &signal));
    assert_eq!(partitions[0].index.iter().map(Index::len).sum::<usize>(), 2);
    assert!(!partitions[0].pending_check);
    assert!(partitions[0].checked_at > 0);
    cancel.store(true, Ordering::Release);
    assert!(
        survey(
            root,
            &signal,
            &cancel,
            &running,
            || true,
            |_| Some(()),
            |_, _| true
        )
        .is_none()
    );
}
