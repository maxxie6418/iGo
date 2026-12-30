//! Opt-in worker measurements with the installed Rust docs and two writable
//! fixtures. The separate snapshot probe only reads an explicitly supplied cache.
use super::{FilePreferences, FileScope, Signal, Update, VISIBLE, Worker, files, snapshot};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const LIMIT: Duration = Duration::from_secs(180);
const DOC: &str = "std/vec/struct.Vec.html";
const MARKER: &str = "igo-watch-sample";

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        assert!(self.0.parent() == Some(crate::storage::test_base().as_path()));
        assert!(
            self.0
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("igo-index-probe-")
        );
        fs::remove_dir_all(&self.0).unwrap();
    }
}

struct Session {
    worker: Option<Worker>,
    updates: Receiver<Update>,
    serial: u64,
    received: u64,
}

impl Session {
    fn start(cache: &Path, roots: &[PathBuf]) -> Self {
        let roots = roots.to_vec();
        let (tx, updates) = mpsc::channel();
        let worker = Worker::with_sources(
            cache.to_owned(),
            FilePreferences {
                all_local: true,
                standard: [false; 3],
                ..Default::default()
            },
            |_| panic!("default directories are outside the fixture"),
            move || (roots.clone(), false),
            move |view| {
                let _ = tx.send(view);
            },
        );
        Self {
            worker: Some(worker),
            updates,
            serial: 0,
            received: 0,
        }
    }

    fn send(&mut self, text: &str) {
        self.serial += 1;
        self.worker
            .as_ref()
            .unwrap()
            .query(self.serial, text.into(), FileScope::All);
    }

    fn wait(&mut self, ready: impl Fn(&Update) -> bool) -> Update {
        let start = Instant::now();
        loop {
            let view = self
                .updates
                .recv_timeout(LIMIT.saturating_sub(start.elapsed()))
                .expect("file search worker did not answer");
            assert!((self.received..=self.serial).contains(&view.serial));
            self.received = view.serial;
            if view.serial == self.serial && ready(&view) {
                assert!(!view.unavailable);
                assert_eq!(view.count, view.hits.len());
                return view;
            }
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        drop(self.worker.take());
        // Wait for scanner and watcher handles to be released before cleanup.
        let start = Instant::now();
        loop {
            match self
                .updates
                .recv_timeout(LIMIT.saturating_sub(start.elapsed()))
            {
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => panic!("file worker did not shut down"),
                Ok(_) => {}
            }
        }
    }
}

fn contains(view: &Update, file: &Path) -> bool {
    view.hits
        .iter()
        .any(|row| row.hit.path == file && !row.hit.is_dir)
}

fn check_rows(view: &Update) {
    let mut checks = files::Checks::new(&view.roots);
    assert!(!view.hits.is_empty());
    for row in &view.hits {
        let (path, identity) = checks.resolve(&row.hit.path, row.hit.is_dir).unwrap();
        assert!(path == row.hit.path && row.identity == identity);
    }
}

fn hot(session: &mut Session, doc: &Path, broad: bool) {
    let mut times = [0; 100];
    for elapsed in &mut times {
        let start = Instant::now();
        session.send(if broad { ".html" } else { DOC });
        let view = session.wait(|u| !u.busy);
        *elapsed = start.elapsed().as_micros();
        // Independent verification is outside the measured round trip.
        check_rows(&view);
        if broad {
            assert_eq!(view.count, VISIBLE);
            assert!(
                view.hits
                    .iter()
                    .all(|r| r.hit.path.starts_with(&view.roots[0]))
            );
        } else {
            assert!(contains(&view, doc));
        }
    }
    times.sort_unstable();
    println!(
        "warm broad={broad} n=100 p50_us={} p95_us={}",
        times[49], times[94]
    );
}

#[test]
#[ignore = "Explicit read-only all-local snapshot probe, no filesystem walk"]
fn snapshot_decode_latency() {
    let path = PathBuf::from(std::env::var_os("IGO_PROBE_CACHE").expect("set IGO_PROBE_CACHE"));
    // Pass the expected scope independently. Never use a cached path for I/O.
    let (roots, all_local, excluded): (Vec<PathBuf>, bool, Vec<PathBuf>) =
        serde_json::from_str(&std::env::var("IGO_PROBE_SCOPE").expect("set IGO_PROBE_SCOPE"))
            .expect("expected [roots, all_local, exclusions]");
    assert!(all_local && !roots.is_empty());
    let signal = Signal {
        all_local,
        excluded,
        ..Default::default()
    };
    let start = Instant::now();
    let parts = snapshot::load(&path, &roots, &signal).expect("invalid snapshot or scope");
    let elapsed = start.elapsed();
    let (rows, bytes) = parts
        .iter()
        .flat_map(|(p, _)| p.iter())
        .fold((0, 0), |(n, size), index| {
            (n + index.len(), size + index.allocated_bytes())
        });
    println!(
        "decode_ms={} rows={rows} index_column_bytes={bytes}",
        elapsed.as_millis()
    );
    assert!(rows > 0);
    if std::env::var("IGO_PROBE_SHARDS").as_deref() == Ok("1") {
        let scratch = tempfile::tempdir().unwrap();
        let temp = scratch.path().canonicalize().unwrap().join("files.bin");
        let data = parts
            .into_iter()
            .map(|(index, hash)| super::Partition {
                index,
                fingerprint: Some(hash),
                ..Default::default()
            })
            .collect::<Vec<_>>();
        let mut saver = snapshot::Saver::default();
        let signal = std::sync::Arc::new(signal);
        let t = Instant::now();
        assert!(saver.start(&temp, &roots, &data, &signal));
        while saver.busy() {
            if let Some(failed) = saver.poll() {
                assert!(!failed);
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        println!("shard_save_ms={}", t.elapsed().as_millis());
        drop(data);
        for _ in 0..3 {
            let mut loaded = roots
                .iter()
                .map(|_| super::Partition::default())
                .collect::<Vec<_>>();
            let t = Instant::now();
            let mut first = None;
            snapshot::restore(&temp, &roots, &signal, &mut loaded, |_, publish| {
                if publish && first.is_none() {
                    first = Some(t.elapsed().as_millis())
                }
            });
            let t = t.elapsed();
            assert_eq!(
                loaded
                    .iter()
                    .flat_map(|p| p.index.iter())
                    .map(|s| s.len())
                    .sum::<usize>(),
                rows
            );
            println!(
                "shard_first_root_ms={first:?} shard_complete_ms={}",
                t.as_millis()
            );
            if std::env::var("IGO_PROBE_QUERIES").as_deref() == Ok("1") {
                for p in &mut loaded {
                    p.dirty = false;
                }
                mixed_queries(&roots, &loaded, &signal);
            }
            drop(loaded);
            if std::env::var("IGO_PROBE_RESTART").as_deref() == Ok("1") {
                let mut session = Session::start(&temp, &roots);
                let t = Instant::now();
                session.send(".txt");
                let first = session.wait(|u| !u.hits.is_empty() || !u.busy);
                let hit = t.elapsed().as_millis();
                assert!(!first.hits.is_empty());
                if first.busy {
                    session.wait(|u| !u.busy);
                }
                let walks = session
                    .worker
                    .as_ref()
                    .unwrap()
                    .signal
                    .walks
                    .load(std::sync::atomic::Ordering::Relaxed);
                println!(
                    "restart_hit_ms={hit} restart_ready_ms={} full_walks={walks}",
                    t.elapsed().as_millis()
                );
                assert_eq!(walks, 0);
            }
        }
    }
}

#[test]
#[ignore = "Read-only discovery of mounted local roots, no recursive walk"]
fn discover_local_roots() {
    let (disks, partial) = files::local_roots();
    let roots = super::unique_roots(disks);
    let home = files::normalize(&std::env::home_dir().unwrap()).unwrap();
    println!("accessible_roots={} partial={partial}", roots.len());
    assert!(
        roots.iter().any(|p| home.starts_with(p)),
        "local home not covered"
    );
    for root in roots {
        assert!(root.is_absolute() && files::normalize(&root).is_ok());
    }
}

#[test]
#[ignore = "Manual latency measurement with installed rust-docs and two temporary directories"]
fn local_index_latency() {
    let output = Command::new("rustc")
        .args(["--print", "sysroot"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let sysroot = PathBuf::from(String::from_utf8(output.stdout).unwrap().trim());
    assert!(sysroot.is_absolute());
    let docs = files::normalize(&sysroot.join("share/doc/rust/html"))
        .expect("local rust-docs component required");
    let doc = docs.join(DOC);
    assert!(doc.is_file(), "rust-docs must contain the standard library");

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base =
        crate::storage::test_base().join(format!("igo-index-probe-{}-{stamp}", std::process::id()));
    fs::create_dir(&base).unwrap();
    let scratch = Scratch(base);
    let cache = scratch.0.join("cache/files.bin");
    let [a, b] = ["first", "second"].map(|name| {
        let dir = scratch.0.join(name);
        fs::create_dir(&dir).unwrap();
        files::normalize(&dir).unwrap()
    });
    let old = a.join(format!("{MARKER}-old.txt"));
    let new = a.join(format!("{MARKER}-new.txt"));
    let other = b.join(format!("{MARKER}-other.txt"));
    fs::write(&old, []).unwrap();
    fs::write(&other, []).unwrap();
    let roots = [docs, a, b];

    let start = Instant::now();
    let mut session = Session::start(&cache, &roots);
    session.send(DOC);
    let first = session.wait(|u| contains(u, &doc) || !u.busy);
    let first_ms = start.elapsed().as_millis();
    assert!(contains(&first, &doc));
    let complete = if first.busy {
        session.wait(|u| !u.busy)
    } else {
        first
    };
    let scan_ms = start.elapsed().as_millis();
    assert!(complete.roots == roots && contains(&complete, &doc));
    while !cache.is_file() {
        assert!(start.elapsed() < LIMIT, "cold cache was not published");
        thread::sleep(Duration::from_millis(10));
    }
    println!(
        "cold doc_first_ms={first_ms} scan_ms={scan_ms} with_cache_ms={}",
        start.elapsed().as_millis()
    );
    session.send(MARKER);
    let before = session.wait(|u| !u.busy);
    assert!(before.count == 2 && contains(&before, &old) && contains(&before, &other));
    check_rows(&before);

    let start = Instant::now();
    fs::rename(&old, &new).unwrap();
    let changed = session.wait(|u| !u.busy && contains(u, &new));
    let rename_ms = start.elapsed().as_millis();
    assert!(changed.count == 2 && !contains(&changed, &old) && contains(&changed, &other));
    check_rows(&changed);
    // Let the worker finish publishing the changed partition before timing hot queries.
    session.send(DOC);
    assert!(contains(&session.wait(|u| !u.busy), &doc));
    hot(&mut session, &doc, false);
    hot(&mut session, &doc, true);

    let start = Instant::now();
    for _ in 0..10 {
        for text in ["s", "st", "str", "struct", ".html"] {
            session.send(text);
        }
    }
    session.send("igo-watch-sample-new.txt");
    let latest = session.wait(|u| !u.busy);
    let burst_us = start.elapsed().as_micros();
    assert!(latest.count == 1 && contains(&latest, &new));
    check_rows(&latest);
    session.send(DOC);
    assert!(contains(&session.wait(|u| !u.busy), &doc));
    drop(session);
    println!("watch_rename_ms={rename_ms} burst_51_to_latest_us={burst_us}");

    let signal = Signal {
        all_local: true,
        engine: crate::storage::IndexEngine::Standard,
        ..Default::default()
    };
    let cached = snapshot::load(&cache, &roots, &signal).unwrap();
    let indexes = cached.iter().flat_map(|(parts, _)| parts.iter());
    let (rows, allocated) = indexes.fold((0, 0), |(n, bytes), index| {
        (n + index.len(), bytes + index.allocated_bytes())
    });
    assert!(rows > VISIBLE + 2);
    println!(
        "snapshot rows={rows} index_column_bytes={allocated} cache_bytes={}",
        fs::read_dir(cache.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|f| f.metadata().unwrap().len())
            .sum::<u64>()
    );
    drop(cached);

    let start = Instant::now();
    let mut restarted = Session::start(&cache, &roots);
    restarted.send(MARKER);
    // Writes are throttled. The first snapshot must include the unchanged
    // item and must never disclose the old name even before reconciliation.
    let restored = restarted.wait(|u| contains(u, &other) || !u.busy);
    let restore_ms = start.elapsed().as_millis();
    assert!(!contains(&restored, &old) && contains(&restored, &other));
    check_rows(&restored);
    let first_ready = if restored.busy {
        restarted.wait(|u| !u.busy)
    } else {
        restored
    };
    let reconciled = if first_ready.count < 2 {
        restarted.worker.as_ref().unwrap().refresh();
        restarted.wait(|u| !u.busy && contains(u, &new))
    } else {
        first_ready
    };
    assert!(reconciled.count == 2 && contains(&reconciled, &new) && contains(&reconciled, &other));
    println!(
        "restart cached_markers_ms={restore_ms} reconciled_ms={}",
        start.elapsed().as_millis()
    );
    drop(restarted);
}

#[test]
#[ignore = "Opt-in full local scan: no profile reads, no cache writes, aggregate output only"]
fn full_local_latency() {
    assert_eq!(std::env::var("IGO_RUN_FULL_PROBE").as_deref(), Ok("1"));
    let (raw, partial) = files::local_roots();
    let roots = super::unique_roots(raw);
    assert!(!roots.is_empty());
    let signal = Signal {
        all_local: true,
        engine: crate::storage::IndexEngine::Standard,
        ..Default::default()
    };
    let mut parts: Vec<_> = roots
        .iter()
        .map(|_| super::Partition {
            dirty: true,
            ..Default::default()
        })
        .collect();
    let start = Instant::now();
    let mut last = start;
    let mut done = vec![false; roots.len()];
    println!(
        "readers={:?}",
        roots
            .iter()
            .map(|p| files::reader_count(p))
            .collect::<Vec<_>>()
    );
    super::scan::round(&roots, &mut parts, &signal, |parts, _| {
        if last.elapsed() > Duration::from_secs(30) {
            println!(
                "seconds={} scanned={}",
                start.elapsed().as_secs(),
                signal.scanned.load(std::sync::atomic::Ordering::Relaxed)
            );
            last = Instant::now();
        }
        for (i, p) in parts.iter().enumerate() {
            if !p.dirty && !done[i] {
                done[i] = true;
                println!(
                    "slot={i} elapsed_ms={} rows={} skipped={} failed={}",
                    start.elapsed().as_millis(),
                    p.index.iter().map(|d| d.len()).sum::<usize>(),
                    p.skipped,
                    p.failed
                );
            }
        }
    });
    let elapsed = start.elapsed();
    let (rows, bytes) = parts
        .iter()
        .flat_map(|p| p.index.iter())
        .fold((0, 0), |(n, b), db| {
            (n + db.len(), b + db.allocated_bytes())
        });
    println!(
        "scan_ms={} partial={partial} rows={rows} bytes={bytes}",
        elapsed.as_millis()
    );
    assert!(rows > 0 && !parts.iter().any(|p| p.failed));
    mixed_queries(&roots, &parts, &signal);
}

fn mixed_queries(roots: &[PathBuf], parts: &[super::Partition], signal: &Signal) {
    let mut times = Vec::new();
    let mut categories = [const { Vec::new() }; 5];
    for i in 0..100 {
        let varying = std::env::var("IGO_PROBE_DISTINCT").as_deref() == Ok("1");
        let q = super::Query {
            serial: i,
            revision: 0,
            scope: FileScope::All,
            text: [".txt", "文档", "wj", "report", "igo-no-result-2f8e39f004"][i as usize % 5]
                .into(),
        };
        let mut q = q;
        if varying {
            let terms = [
                [
                    ".txt", ".pdf", ".png", ".exe", ".docx", ".dll", ".md", ".rs", ".zip", ".jpg",
                    ".json", ".html", ".ini", ".obj", ".cpp", ".svg", ".py", ".js", ".css", ".h",
                ],
                [
                    "文档", "报告", "下载", "照片", "视频", "设置", "素材", "工具", "资源", "首页",
                    "备份", "保存", "图标", "数据", "测试", "日志", "配置", "编辑", "脚本", "中文",
                ],
                [
                    "wj", "bg", "xz", "zp", "sp", "sz", "sc", "gj", "zy", "sy", "bf", "bc", "tb",
                    "sj", "cs", "rz", "pz", "bj", "jb", "zw",
                ],
                [
                    "report", "system", "readme", "desktop", "config", "image", "setup", "index",
                    "audio", "user", "window", "project", "test", "main", "model", "file", "build",
                    "document", "icon", "search",
                ],
            ];
            q.text = if i % 5 == 4 {
                format!("igo-no-result-2f8e39f004-{i}")
            } else {
                terms[i as usize % 5][i as usize / 5].into()
            };
        }
        let t = Instant::now();
        let view =
            super::answer(roots, parts, &q, signal, super::IndexWarnings::default()).unwrap();
        let elapsed = t.elapsed().as_micros();
        categories[i as usize % 5].push(elapsed);
        times.push(elapsed);
        assert!(!view.busy && view.count <= VISIBLE);
    }
    for (i, mut category) in categories.into_iter().enumerate() {
        category.sort_unstable();
        println!(
            "category={i} p50_us={} p95_us={}",
            category[9], category[18]
        );
    }
    times.sort_unstable();
    println!(
        "mixed p50_us={} p95_us={} max_us={}",
        times[49], times[94], times[99]
    );
}

#[test]
#[ignore = "Real standard worker, isolated cache and five minute idle measurement"]
fn full_worker_idle() {
    use super::IndexService;
    use std::sync::atomic::Ordering;
    assert_eq!(std::env::var("IGO_RUN_FULL_PROBE").as_deref(), Ok("1"));
    let scratch = tempfile::tempdir().unwrap();
    let dir = files::normalize(scratch.path()).unwrap();
    let (tx, rx) = mpsc::channel();
    let worker = Worker::new(
        dir.join("files.bin"),
        FilePreferences {
            engine: crate::storage::IndexEngine::Standard,
            all_local: true,
            excluded: vec![dir.clone()],
            ..Default::default()
        },
        move |u| {
            let _ = tx.send(u);
        },
    );
    let start = Instant::now();
    worker.warm_up();
    let deadline = Duration::from_secs(3600);
    loop {
        let v = rx
            .recv_timeout(deadline.saturating_sub(start.elapsed()))
            .unwrap();
        if !v.busy {
            assert!(!v.unavailable);
            let p = worker.progress();
            println!(
                "ready_ms={} rows={} skipped={}",
                start.elapsed().as_millis(),
                p.roots.iter().map(|r| r.count).sum::<usize>(),
                p.roots.iter().map(|r| r.skipped).sum::<usize>()
            );
            break;
        }
    }
    let ready = Instant::now();
    while !worker.signal.parked.load(Ordering::Acquire)
        && ready.elapsed() < Duration::from_secs(210)
    {
        thread::sleep(Duration::from_secs(1));
    }
    println!(
        "idle_start parked={} delay_s={}",
        worker.signal.parked.load(Ordering::Acquire),
        ready.elapsed().as_secs()
    );
    thread::sleep(Duration::from_secs(300));
    println!(
        "idle_end parked={}",
        worker.signal.parked.load(Ordering::Acquire)
    );
    let now = Instant::now();
    worker.query(1, ".txt".into(), FileScope::All);
    loop {
        let v = rx
            .recv_timeout(LIMIT.saturating_sub(now.elapsed()))
            .unwrap();
        if v.serial == 1 && !v.hits.is_empty() {
            println!("wake_first_ms={}", now.elapsed().as_millis());
            break;
        }
    }
    drop(worker);
    while rx.recv_timeout(LIMIT).is_ok() {}
}
