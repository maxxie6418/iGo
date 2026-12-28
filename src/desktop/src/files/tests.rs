use super::*;
use std::{fs, path::Path, sync::mpsc::Receiver};

struct Fixture {
    base: PathBuf,
    cache: PathBuf,
    roots: Vec<PathBuf>,
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = std::env::temp_dir().join(format!(
            "igo-files-worker-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&base).unwrap();
        #[cfg(target_os = "macos")]
        let base = base.canonicalize().unwrap();
        let roots = ["desktop", "docs"]
            .map(|name| {
                let path = base.join(name);
                fs::create_dir(&path).unwrap();
                files::normalize(&path).unwrap()
            })
            .to_vec();
        let cache = base.join("private").join("files.bin");
        Self { base, cache, roots }
    }
    fn start(&self) -> (Worker, Receiver<Update>) {
        let (tx, rx) = mpsc::channel();
        let config = FilePreferences {
            standard: [false; 3],
            extra: self.roots.clone(),
            ..Default::default()
        };
        let worker = Worker::new(self.cache.clone(), config, move |update| {
            let _ = tx.send(update);
        });
        (worker, rx)
    }
    fn wait_cache(&self) {
        let start = Instant::now();
        while snapshot::load(&self.cache, &self.roots, &Signal::default()).is_err() {
            assert!(start.elapsed() < Duration::from_secs(4));
            thread::sleep(Duration::from_millis(10));
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        #[cfg(windows)]
        assert_eq!(self.base.parent(), Some(std::env::temp_dir().as_path()));
        #[cfg(target_os = "macos")]
        assert_eq!(
            self.base.parent(),
            Some(std::env::temp_dir().canonicalize().unwrap().as_path())
        );
        assert!(
            self.base
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("igo-files-worker-")
        );
        fs::remove_dir_all(&self.base).unwrap();
    }
}

fn wait(rx: &Receiver<Update>, serial: u64, ready: impl Fn(&Update) -> bool) -> Update {
    let start = Instant::now();
    loop {
        let update = rx
            .recv_timeout(Duration::from_secs(5).saturating_sub(start.elapsed()))
            .unwrap();
        assert!(update.serial <= serial);
        if update.serial == serial && ready(&update) {
            return update;
        }
    }
}

fn stop(worker: Worker, rx: Receiver<Update>) {
    drop(worker);
    let start = Instant::now();
    loop {
        match rx.recv_timeout(Duration::from_secs(4).saturating_sub(start.elapsed())) {
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
            Ok(_) => (),
            _ => panic!("file session retained its callback after cancellation"),
        }
    }
}

#[test]
fn manual_refresh_retries_missing_known_folders_without_changing_query() {
    let test = Fixture::new();
    for root in &test.roots {
        fs::write(root.join("report.txt"), b"").unwrap();
    }
    let config = FilePreferences {
        standard: [true, false, true],
        ..Default::default()
    };
    let (tx, rx) = mpsc::channel();
    let [a, b] = [test.roots[0].clone(), test.roots[1].clone()];
    let mut attempts = [
        [None, None, None],
        [None, None, None],
        [None, None, Some(b.clone())],
        [Some(a), None, Some(b)],
        [None, None, None],
    ]
    .into_iter();
    let worker = Worker::with_resolver(
        test.cache.clone(),
        config,
        move |enabled| {
            assert_eq!(enabled, [true, false, true]);
            attempts.next().expect("only resolve on entry and F5")
        },
        move |u| tx.send(u).unwrap(),
    );
    worker.query(1, "report".into(), false);
    let unavailable = || {
        let view = wait(&rx, 1, |u| !u.busy);
        assert!(view.unavailable && view.status.contains("F5"));
        assert!(view.roots.is_empty() && view.hits.is_empty());
    };
    unavailable();
    worker.refresh();
    unavailable();
    worker.refresh();
    let partial = wait(&rx, 1, |u| !u.busy);
    assert!(!partial.unavailable && partial.status.contains("部分目录不可用"));
    assert_eq!(partial.roots, test.roots[1..]);
    assert_eq!(partial.hits.len(), 1);
    assert_eq!(partial.hits[0].hit.path, test.roots[1].join("report.txt"));
    assert!(!test.cache.exists());
    worker.refresh();
    let restored = wait(&rx, 1, |u| !u.busy);
    assert_eq!(restored.count, 2);
    assert_eq!(restored.roots, test.roots);
    assert!(!restored.status.contains("不可用"));
    test.wait_cache();
    worker.refresh();
    unavailable();
    stop(worker, rx);
}

#[test]
fn missing_known_folder_keeps_valid_explicit_roots_and_last_good_snapshot() {
    let test = Fixture::new();
    for root in &test.roots {
        fs::write(root.join("report.txt"), b"").unwrap();
    }
    let (worker, rx) = test.start();
    worker.query(1, "report".into(), false);
    assert_eq!(wait(&rx, 1, |u| !u.busy).count, 2);
    test.wait_cache();
    stop(worker, rx);
    let original = fs::read(&test.cache).unwrap();
    let config = FilePreferences {
        standard: [true, false, false],
        extra: vec![test.roots[1].clone()],
        ..Default::default()
    };
    let (tx, rx) = mpsc::channel();
    let worker = Worker::with_resolver(
        test.cache.clone(),
        config,
        |_| [None, None, None],
        move |u| tx.send(u).unwrap(),
    );
    worker.query(1, "report".into(), false);
    let view = wait(&rx, 1, |u| !u.busy);
    assert_eq!(view.roots, test.roots[1..]);
    assert_eq!(view.count, 1);
    assert!(view.status.contains("部分目录不可用"));
    worker.query(2, "no-match".into(), false);
    let empty = wait(&rx, 2, |u| !u.busy);
    assert_eq!(empty.count, 0);
    assert!(empty.status.contains("F5") && !empty.unavailable);
    stop(worker, rx);
    assert_eq!(fs::read(&test.cache).unwrap(), original);
}

#[test]
fn coalesces_changes_and_releases_watchers() {
    let test = Fixture::new();
    let a = test.roots[0].join("年度报告.txt");
    let b = test.roots[1].join("报告");
    fs::write(&a, b"").unwrap();
    fs::create_dir(&b).unwrap();
    let (worker, rx) = test.start();
    for n in 0..50 {
        worker.query(n, format!("unused{n}"), false);
    }
    worker.query(50, "报告".into(), false);
    let update = wait(&rx, 50, |u| !u.busy);
    assert_eq!(update.count, 2);
    assert_eq!(update.hits.len(), 2);
    worker.query(51, "报告".into(), true);
    let update = wait(&rx, 51, |u| !u.busy);
    assert_eq!(
        update.hits.into_iter().map(|v| v.hit).collect::<Vec<_>>(),
        [Hit {
            path: b.clone(),
            is_dir: true
        }]
    );
    fs::rename(&b, test.roots[1].join("已归档")).unwrap();
    wait(&rx, 51, |u| !u.busy && u.count == 0);
    fs::create_dir(&b).unwrap();
    wait(&rx, 51, |u| !u.busy && u.count == 1);
    fs::remove_dir(&b).unwrap();
    wait(&rx, 51, |u| !u.busy && u.count == 0);
    worker.refresh();
    wait(&rx, 51, |u| u.busy);
    wait(&rx, 51, |u| !u.busy);
    stop(worker, rx);
    // Renaming a watched directory immediately now succeeds.
    fs::rename(&test.roots[1], test.base.join("moved")).unwrap();
}

#[test]
fn refresh_tracks_a_replaced_root_even_when_its_name_is_unchanged() {
    let f = Fixture::new();
    let root = &f.roots[0];
    fs::write(root.join("report-old.txt"), []).unwrap();
    let (worker, rx) = f.start();
    worker.query(1, "report".into(), false);
    wait(&rx, 1, |u| !u.busy && u.count == 1);
    f.wait_cache();
    fs::rename(root, f.base.join("moved")).unwrap();
    fs::create_dir(root).unwrap();
    let first = root.join("report-new.txt");
    fs::write(&first, []).unwrap();
    worker.refresh();
    wait(&rx, 1, |u| {
        !u.busy && u.hits.iter().any(|h| h.hit.path == first)
    });
    let second = root.join("report-later.txt");
    fs::write(&second, []).unwrap();
    // No extra key or refresh. New writes belong to the replacement directory.
    let updated = wait(&rx, 1, |u| !u.busy && u.count == 2);
    assert!(updated.hits.iter().any(|h| h.hit.path == second));
    stop(worker, rx);
}

#[test]
fn cached_name_keeps_actual_case_after_a_case_only_rename() {
    let f = Fixture::new();
    let dir = &f.roots[0];
    let before = dir.join("report.txt");
    let after = dir.join("Report.TXT");
    fs::write(&before, []).unwrap();
    let mut partition = Partition::default();
    partition.index.add(dir, "report.txt", false);
    fs::rename(&before, &after).unwrap();
    let q = Query {
        serial: 1,
        text: "REPORT".into(),
        folders: false,
        revision: 0,
    };
    let updated = answer(
        &f.roots,
        &[partition],
        &q,
        &Signal::default(),
        IndexWarnings::default(),
    )
    .unwrap();
    assert_eq!(updated.count, 1);
    assert_eq!(updated.hits[0].hit.path, after);
}

#[test]
fn restores_only_scoped_snapshots_and_rechecks_every_returned_hit() {
    let test = Fixture::new();
    let kept = test.roots[0].join("sample.txt");
    let removed = test.roots[1].join("sample.txt");
    fs::write(&kept, b"").unwrap();
    fs::write(&removed, b"").unwrap();
    let (worker, rx) = test.start();
    worker.query(1, "sample".into(), false);
    assert_eq!(wait(&rx, 1, |u| !u.busy).count, 2);
    test.wait_cache();
    stop(worker, rx);
    assert!(snapshot::load(&test.cache, &test.roots[..1], &Signal::default()).is_err());
    let mut reversed = test.roots.clone();
    reversed.reverse();
    assert!(snapshot::load(&test.cache, &reversed, &Signal::default()).is_err());
    fs::remove_file(&removed).unwrap();
    let (worker, rx) = test.start();
    worker.query(2, "sample".into(), false);
    let cached = wait(&rx, 2, |u| u.busy && !u.hits.is_empty());
    assert_eq!(
        cached.hits.into_iter().map(|v| v.hit).collect::<Vec<_>>(),
        [Hit {
            path: kept.clone(),
            is_dir: false
        }]
    );
    assert_eq!(wait(&rx, 2, |u| !u.busy).count, 1);
    stop(worker, rx);
    fs::write(&test.cache, b"obsolete").unwrap();
    let (worker, rx) = test.start();
    worker.query(3, "sample".into(), false);
    assert_eq!(wait(&rx, 3, |u| !u.busy).count, 1);
    test.wait_cache();
    stop(worker, rx);
}

#[cfg(windows)]
#[test]
fn locked_names_do_not_leak_through_counts_or_folder_alternatives() {
    use std::os::windows::fs::OpenOptionsExt;
    let mut test = Fixture::new();
    let child = test.roots[0].join("nested");
    fs::create_dir(&child).unwrap();
    test.roots.push(child.clone());
    let private = child.join("project-private.pdf");
    fs::write(&private, b"").unwrap();
    fs::write(child.join("project-public.pdf"), b"").unwrap();
    let (worker, rx) = test.start();
    worker.query(1, "project".into(), false);
    assert_eq!(wait(&rx, 1, |u| !u.busy).count, 2);
    let lock = fs::File::options()
        .write(true)
        .share_mode(0)
        .open(&private)
        .unwrap();
    worker.query(2, "project".into(), false);
    let visible = wait(&rx, 2, |u| !u.busy);
    assert_eq!(visible.count, 1);
    assert_eq!(visible.hits[0].hit.path, child.join("project-public.pdf"));
    worker.query(3, "project".into(), true);
    let only_folders = wait(&rx, 3, |u| !u.busy);
    assert_eq!(only_folders.count, 0);
    assert_eq!(only_folders.alternatives, 1);
    worker.query(4, "project-private".into(), false);
    let none = wait(&rx, 4, |u| !u.busy);
    assert!(none.hits.is_empty() && none.count == 0 && none.alternatives == 0);
    drop(lock);
    worker.query(5, "project-private".into(), false);
    assert_eq!(wait(&rx, 5, |u| !u.busy).count, 1);
    stop(worker, rx);
}

#[test]
fn verified_rows_refill_after_sixty_stale_candidates_and_hide_private_counts() {
    let f = Fixture::new();
    let root = &f.roots[0];
    let mut p = Partition::default();
    for i in 0..60 {
        p.index.add(root, &format!("probe-{i:02}.txt"), false);
    }
    let file = root.join("probe-file.txt");
    fs::write(&file, b"").unwrap();
    p.index.add(root, "probe-file.txt", false);
    let signal = Signal::default();
    let query = |p: &Partition, folders| {
        let q = Query {
            serial: 1,
            text: "probe".into(),
            folders,
            revision: 0,
        };
        answer(
            &f.roots,
            std::slice::from_ref(p),
            &q,
            &signal,
            IndexWarnings::default(),
        )
        .unwrap()
    };
    let visible = query(&p, false);
    assert_eq!(visible.count, 1);
    assert_eq!(visible.hits[0].hit.path, file);
    for i in 0..60 {
        p.index.add(root, &format!("probe-dir-{i:02}"), true);
    }
    let fallback = query(&p, true);
    assert_eq!((fallback.count, fallback.alternatives), (0, 1));
    let folder = root.join("probe-visible");
    fs::create_dir(&folder).unwrap();
    p.index.add(root, "probe-visible", true);
    let dirs = query(&p, true);
    assert_eq!((dirs.count, dirs.alternatives), (1, 0));
    assert_eq!(
        dirs.hits.into_iter().map(|v| v.hit).collect::<Vec<_>>(),
        [Hit {
            path: folder,
            is_dir: true
        }]
    );
    for i in 0..80 {
        let name = format!("probe-public-{i:02}.txt");
        fs::write(root.join(&name), b"").unwrap();
        p.index.add(root, &name, false);
    }
    let refilled = query(&p, false);
    assert_eq!((refilled.count, refilled.hits.len()), (60, 60));
    assert_eq!(refilled.hits[0].hit.path, file);
    assert!(refilled.hits.iter().all(|h| h.hit.path.exists()));
}

#[test]
fn rejects_outside_parents_and_cancelled_publish() {
    let test = Fixture::new();
    let mut part = Partition {
        fingerprint: Some(1),
        ..Default::default()
    };
    part.index
        .add(Path::new(&test.roots[1]), "foreign.txt", false);
    let signal = Signal::default();
    let roots = &test.roots[..1];
    snapshot::save(&test.cache, roots, std::slice::from_ref(&part), &signal).unwrap();
    assert!(snapshot::load(&test.cache, roots, &signal).is_err());
    let original = fs::read(&test.cache).unwrap();
    signal.stop.store(true, Ordering::Release);
    assert!(snapshot::save(&test.cache, roots, &[part], &signal).is_err());
    assert_eq!(fs::read(&test.cache).unwrap(), original);
    assert_eq!(
        fs::read_dir(test.cache.parent().unwrap()).unwrap().count(),
        1
    );
}
