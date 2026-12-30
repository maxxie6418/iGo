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
        // Worker drop is asynchronous. A watcher can still be releasing its
        // verified Windows directory handles when the fixture goes away.
        for attempt in 0..100 {
            match fs::remove_dir_all(&self.base) {
                Ok(()) => return,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
                Err(e) if attempt < 99 && matches!(e.raw_os_error(), Some(32 | 145)) => {
                    thread::sleep(Duration::from_millis(10))
                }
                Err(e) => panic!("fixture cleanup failed: {e}"),
            }
        }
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
fn blank_queries_warm_and_refresh_the_index_without_disclosing_results() {
    let f = Fixture::new();
    fs::write(f.roots[0].join("report.txt"), []).unwrap();
    fs::write(f.roots[1].join("report.PDF"), []).unwrap();
    fs::create_dir(f.roots[0].join("report")).unwrap();
    let (worker, rx) = f.start();
    let blank = |u: &Update| {
        assert!(u.hits.is_empty());
        assert_eq!((u.count, u.alternatives), (0, 0));
        !u.busy
    };
    worker.query(1, String::new(), FileScope::All);
    wait(&rx, 1, blank);
    f.wait_cache();
    worker.query(2, "report".into(), FileScope::Pdf);
    let pdf = wait(&rx, 2, |u| !u.busy);
    assert_eq!(pdf.count, 1);
    assert!(pdf.hits[0].hit.path.ends_with("report.PDF"));
    assert!(!pdf.hits[0].modified.is_empty());

    worker.query(3, String::new(), FileScope::Pdf);
    wait(&rx, 3, blank);
    worker.query(4, " \t　".into(), FileScope::Folders);
    wait(&rx, 4, blank);
    worker.refresh();
    wait(&rx, 4, |u| !blank(u));
    wait(&rx, 4, blank);
    worker.query(5, "report".into(), FileScope::All);
    assert_eq!(wait(&rx, 5, |u| !u.busy).count, 3);
    stop(worker, rx);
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
        // A watcher can publish the previous roots between wait_cache and F5.
        // Wait for the resolver's empty scope, then verify its error and hints.
        let view = wait(&rx, 1, |u| !u.busy && u.roots.is_empty());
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
    // An unrelated change must not produce a progress/empty pair either.
    fs::write(test.roots[0].join("unrelated.txt"), []).unwrap();
    fs::create_dir(&b).unwrap();
    wait(&rx, 51, |u| {
        assert!(
            !u.busy,
            "live changes must not replace an empty result with scan progress"
        );
        u.count == 1
    });
    fs::remove_dir(&b).unwrap();
    wait(&rx, 51, |u| {
        assert!(!u.busy, "removing a match must not report a full scan");
        u.count == 0
    });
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
        scope: FileScope::All,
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
    let query = |p: &Partition, folders: bool| {
        let q = Query {
            serial: 1,
            text: "probe".into(),
            scope: folders.into(),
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

#[test]
fn all_local_respects_exclusions_across_watch_refresh_restart_and_disk_removal() {
    let f = Fixture::new();
    let a = f.roots[0].clone();
    let b = f.roots[1].clone();
    let secret = a.join("excluded");
    let sibling = a.join("excluded-other");
    fs::create_dir_all(&secret).unwrap();
    fs::create_dir_all(&sibling).unwrap();
    fs::write(secret.join("secret-probe.md"), []).unwrap();
    fs::write(sibling.join("first-probe.md"), []).unwrap();
    fs::write(b.join("second-probe.md"), []).unwrap();
    let disks = Arc::new(std::sync::Mutex::new(f.roots.clone()));
    let start = |blocked: Vec<PathBuf>| {
        let sources = disks.clone();
        let (tx, rx) = mpsc::channel();
        let config = FilePreferences {
            all_local: true,
            standard: [false; 3],
            extra: vec![sibling.clone()],
            excluded: blocked,
            ..Default::default()
        };
        let worker = Worker::with_sources(
            f.cache.clone(),
            config,
            |_| panic!("unexpected default folder"),
            move || (sources.lock().unwrap().clone(), false),
            move |u| {
                let _ = tx.send(u);
            },
        );
        (worker, rx)
    };
    let (worker, rx) = start(vec![secret.clone()]);
    worker.query(1, "probe".into(), FileScope::Text);
    let u = wait(&rx, 1, |u| !u.busy);
    assert_eq!(u.count, 2);
    assert_eq!(u.roots, f.roots);
    let signal = Signal {
        all_local: true,
        excluded: vec![secret.clone()],
        ..Default::default()
    };
    let start_time = Instant::now();
    while snapshot::load(&f.cache, &f.roots, &signal).is_err() {
        assert!(start_time.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(15));
    }
    let cache: Vec<u8> = fs::read_dir(f.cache.parent().unwrap())
        .unwrap()
        .flat_map(|entry| fs::read(entry.unwrap().path()).unwrap())
        .collect();
    assert!(
        !cache
            .windows(b"secret-probe".len())
            .any(|v| v == b"secret-probe")
    );
    assert!(snapshot::load(&f.cache, &f.roots, &Signal::default()).is_err());
    // Create a populated directory outside the search roots, then move it
    // into, across and finally out of the visible scope.
    let next = f.base.join("incoming");
    fs::create_dir_all(next.join("inner")).unwrap();
    fs::write(next.join("inner/probe-new.md"), []).unwrap();
    fs::rename(&next, a.join("入库")).unwrap();
    wait(&rx, 1, |u| !u.busy && u.count == 3);
    fs::rename(a.join("入库"), b.join("归档")).unwrap();
    let moved = wait(&rx, 1, |u| {
        !u.busy
            && u.count == 3
            && u.hits
                .iter()
                .any(|h| h.hit.path.starts_with(b.join("归档")))
    });
    assert!(
        !moved
            .hits
            .iter()
            .any(|h| h.hit.path.starts_with(a.join("入库")))
    );
    fs::rename(b.join("归档"), secret.join("hidden")).unwrap();
    wait(&rx, 1, |u| !u.busy && u.count == 2);
    *disks.lock().unwrap() = vec![a.clone()];
    worker.refresh();
    wait(&rx, 1, |u| {
        !u.busy && u.count == 1 && u.roots == [a.clone()]
    });
    stop(worker, rx);
    fs::write(a.join("offline-probe.md"), []).unwrap();
    let (worker, rx) = start(vec![secret.clone()]);
    worker.query(2, "probe".into(), FileScope::All);
    let cached = wait(&rx, 2, |u| !u.busy);
    let after = if cached.count == 2 {
        cached
    } else {
        worker.refresh();
        wait(&rx, 2, |u| !u.busy && u.count == 2)
    };
    assert_eq!(after.count, 2);
    assert!(!after.hits.iter().any(|h| h.hit.path.starts_with(&secret)));
    stop(worker, rx);
    let (worker, rx) = start(vec![]);
    worker.query(3, "probe".into(), FileScope::All);
    assert_eq!(wait(&rx, 3, |u| !u.busy).count, 4);
    stop(worker, rx);
}

#[test]
fn aborted_delta_keeps_prior_generation_until_reconciliation() {
    let f = Fixture::new();
    let root = &f.roots[0];
    let good = root.join("kept");
    fs::create_dir(&good).unwrap();
    fs::write(good.join("new.md"), []).unwrap();
    let mut index = Index::default();
    index.add(&good, "new.md", false);
    let old = Arc::new(index);
    let mut p = Partition {
        dirty: true,
        index: Segments(vec![old.clone()]),
        changes: vec![root.join("gone/file.txt"), good.join("new.md")],
        ..Default::default()
    };
    let signal = Signal::default();
    let run = |p: &mut Partition| {
        scan::round(
            std::slice::from_ref(root),
            std::slice::from_mut(p),
            &signal,
            |_, _| {},
        )
    };
    assert!(!run(&mut p));
    assert!(p.retry_full && Arc::ptr_eq(&old, &p.index.0[0]));
    p.dirty = true;
    p.retry_full = false;
    assert!(run(&mut p));
    assert_eq!(p.index.iter().map(Index::len).sum::<usize>(), 2);
    assert!(p.retry_after.unwrap() > Instant::now());
}

#[test]
fn a_change_at_the_root_does_not_rebuild_unrelated_subtrees() {
    let f = Fixture::new();
    let root = &f.roots[0];
    let folder = root.join("preserved");
    fs::create_dir(&folder).unwrap();
    let mut old = Index::default();
    old.add(&folder, "keep.txt", false);
    let old = Arc::new(old);
    let new_file = root.join("新增.md");
    fs::write(&new_file, []).unwrap();
    let mut p = Partition {
        dirty: true,
        index: Segments(vec![old.clone()]),
        changes: vec![new_file],
        ..Default::default()
    };
    let signal = Signal::default();
    assert!(scan::round(
        std::slice::from_ref(root),
        std::slice::from_mut(&mut p),
        &signal,
        |_, _| {}
    ));
    assert!(Arc::ptr_eq(&old, &p.index.0[0]));
    assert_eq!(p.index.iter().map(Index::len).sum::<usize>(), 3);
    assert!(
        scan::affected(
            root,
            vec![folder.join("ignore")],
            std::slice::from_ref(&folder)
        )
        .is_none()
    );
    assert_eq!(
        scan::affected(root, vec![f.roots[1].clone()], &[]),
        Some(vec![])
    );
    assert_eq!(scan::affected(root, vec![], &[]), Some(vec![]));
}

#[test]
fn maintenance_without_a_search_can_pause_and_still_serve_queries() {
    let f = Fixture::new();
    fs::write(f.roots[0].join("sample.txt"), []).unwrap();
    let (worker, rx) = f.start();
    worker.warm_up();
    wait(&rx, 0, |v| !v.busy);
    let p = worker.progress();
    assert_eq!(p.roots.len(), 2);
    assert_eq!(p.roots[0].count, 1);
    worker.pause(true);
    fs::write(f.roots[0].join("sample2.txt"), []).unwrap();
    worker.refresh();
    wait(&rx, 0, |v| v.busy);
    assert!(worker.progress().paused);
    worker.search(3, "sample".into(), FileScope::All);
    assert_eq!(wait(&rx, 3, |_| true).count, 1);
    worker.pause(false);
    wait(&rx, 3, |v| !v.busy && v.count == 2);
    assert_eq!(worker.progress().roots[0].count, 2);
    stop(worker, rx);
}

#[test]
fn journal_positions_require_same_volume_epoch_and_continuity() {
    let stamp = Cursor {
        device: "volume-a".into(),
        journal: 8,
        next: 101,
    };
    let mut end = stamp.clone();
    assert!(stamp.continues(&end));
    end.next += 1;
    assert!(stamp.continues(&end));
    assert!(!end.continues(&stamp));
    end.journal += 1;
    assert!(!stamp.continues(&end));
    end = stamp.clone();
    end.device = "volume-b".into();
    assert!(!stamp.continues(&end));
    end.next = 0;
    assert!(!end.continues(&end));
}

#[test]
fn parallel_walk_preserves_order_and_cancels_queued_work() {
    let f = Fixture::new();
    let root = &f.roots[0];
    for i in 0..20 {
        let dir = root.join(format!("branch{i}"));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("probe.txt"), []).unwrap();
    }
    let probe = || {
        let mut rows = Vec::new();
        parallel::walk(root, &Signal::default(), |p, n, d| {
            rows.push((p.join(n), d))
        })
        .unwrap();
        rows
    };
    let rows = probe();
    assert_eq!(rows.len(), 40);
    assert_eq!(rows, probe());
    let signal = Signal::default();
    let result = parallel::walk(root, &signal, |_, _, d| {
        if !d {
            signal.stop.store(true, Ordering::Release);
        }
    });
    assert!(result.is_err());
}

#[test]
fn verified_volume_cache_skips_startup_walk_but_f5_reconciles_offline_changes() {
    let f = Fixture::new();
    let root = &f.roots[0];
    fs::write(root.join("old-sample.txt"), []).unwrap();
    fs::write(root.join("offline-sample.txt"), []).unwrap();
    let mut index = Segments::default();
    index.add(root, "old-sample.txt", false);
    index.add(root, "deleted-sample.txt", false);
    let signal = Arc::new(Signal {
        all_local: true,
        ..Default::default()
    });
    let stamp = maintenance::now();
    let mut saver = snapshot::Saver::default();
    let parts = [Partition {
        index,
        fingerprint: Some(123),
        checked_at: stamp,
        ..Default::default()
    }];
    assert!(saver.start(&f.cache, std::slice::from_ref(root), &parts, &signal));
    drop(saver);
    for manual in [false, true] {
        let (tx, rx) = mpsc::channel();
        let disks = vec![root.clone()];
        let worker = Worker::with_sources(
            f.cache.clone(),
            FilePreferences {
                all_local: true,
                auto_index: true,
                engine: crate::storage::IndexEngine::Standard,
                ..Default::default()
            },
            |_| panic!(),
            move || (disks.clone(), false),
            move |u| {
                let _ = tx.send(u);
            },
        );
        worker.query(1, "sample".into(), FileScope::All);
        let v = wait(&rx, 1, |u| !u.busy);
        assert_eq!(worker.signal.walks.load(Ordering::Acquire), 0);
        assert_eq!(v.count, 1);
        assert_eq!(v.hits[0].hit.path, root.join("old-sample.txt"));
        assert!(worker.progress().roots[0].pending_check);
        if manual {
            worker.refresh();
            wait(&rx, 1, |u| !u.busy && u.count == 2);
            assert_eq!(worker.signal.walks.load(Ordering::Acquire), 1);
            assert!(!worker.progress().roots[0].pending_check);
        }
        stop(worker, rx);
    }
}
