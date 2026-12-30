use super::*;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    sync::atomic::{AtomicU64, Ordering},
};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "igo-mac-files-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert_eq!(
            self.0.parent().unwrap(),
            std::env::temp_dir().canonicalize().unwrap()
        );
        assert!(
            self.0
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("igo-mac-files-")
        );
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn scan_and_checks_reject_symlinks_bundles_scope_escapes_and_cancelled_work() {
    let f = Fixture::new();
    let root = f.0.join("中文目录");
    let nested = root.join("sub");
    let outside = f.0.join("outside.txt");
    let public = nested.join("可见.txt");
    let other = root.join("Fake.app/Contents");
    fs::create_dir_all(&nested).unwrap();
    fs::create_dir_all(&other).unwrap();
    fs::write(&outside, "outside").unwrap();
    fs::write(&public, "sample").unwrap();
    fs::write(other.join("Info.plist"), "fake").unwrap();
    symlink(&f.0, root.join("escape")).unwrap();
    symlink(&outside, root.join("outside-link.txt")).unwrap();
    let roots = [root.clone(), nested];
    let mut names = vec![];
    scan(&roots, |dir, name, _| names.push(dir.join(name)), || false).unwrap();
    assert_eq!(names.iter().filter(|path| *path == &public).count(), 1);
    assert!(
        !names
            .iter()
            .any(|p| p.starts_with(&other) || p.ends_with("outside-link.txt"))
    );
    let mut checks = Checks::new(&roots);
    for path in [
        outside,
        root.join("../outside.txt"),
        root.join("outside-link.txt"),
        root.join("escape/outside.txt"),
        other.join("Info.plist"),
    ] {
        assert!(checks.resolve(&path, false).is_none());
    }
    assert!(checks.resolve(&public, true).is_none());
    assert!(normalize(&root.join("escape")).is_err());
    assert!(normalize(&root.join("Fake.app")).is_err());
    assert!(scan(&roots, |_, _, _| panic!("cancelled scan"), || true).is_err());
    assert!(!scope::resident(0x40000000));
}

#[test]
fn preview_is_bounded_and_rejects_links_replacements_and_stale_actions() {
    use preview::Content;
    let f = Fixture::new();
    let roots = std::slice::from_ref(&f.0);
    let file = f.0.join("记录.txt");
    fs::write(&file, format!("{}界", "a".repeat(4095))).unwrap();
    let mut checks = Checks::new(roots);
    let (_, id) = checks.resolve(&file, false).unwrap();
    let read = |previous| preview::read(roots, &file, false, id, previous, || false);
    let first = read(None).unwrap().unwrap();
    assert!(
        matches!(first.content, Content::Text(ref s) if s == &format!("{}…", "a".repeat(4095)))
    );
    assert!(read(Some(first.revision)).unwrap().is_none());
    fs::write(&file, [0xff]).unwrap();
    assert!(matches!(
        read(None).unwrap().unwrap().content,
        Content::Message(_)
    ));
    fs::write(&file, "正文").unwrap();
    fs::hard_link(&file, f.0.join("link.txt")).unwrap();
    assert!(matches!(
        read(None).unwrap().unwrap().content,
        Content::Message(_)
    ));
    assert!(preview::read(roots, &file, false, id, None, || true).is_err());
    fs::remove_file(&file).unwrap();
    fs::write(&file, "替代").unwrap();
    assert!(read(None).is_err());
    assert!(
        checks
            .with_verified_path(&file, false, id, |_| ())
            .is_none()
    );
    assert!(checks.verified(&file, false, id).is_none());
    assert_ne!(checks.resolve(&file, false).unwrap().1, id);
}

#[test]
fn opening_requires_normal_documents_or_directories() {
    let f = Fixture::new();
    let executable = f.0.join("fake.txt");
    fs::write(&executable, "fake").unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(!shell::plain_file(&File::open(executable).unwrap()));
    assert!(can_open(Path::new("Documents"), true));
    assert!(can_open(Path::new("设计.PDF"), false));
    assert!(!can_open(Path::new("Target.app"), true));
    for name in ["a.command", "x.sh", "x.webloc", "x.scpt", "x.pkg", "binary"] {
        assert!(!can_open(Path::new(name), false));
    }
}

#[test]
fn shallow_scan_and_recursive_scan_obey_exclusions_even_for_explicit_subroots() {
    let f = Fixture::new();
    let first = f.0.join("Keep");
    let nested = first.join("nested");
    let skipped = f.0.join("Skip");
    let sibling = f.0.join("Skipped-ish");
    let inner = skipped.join("Private");
    for dir in [&nested, &inner, &sibling] {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("查找.txt"), "test").unwrap();
    }
    fs::write(first.join("one.txt"), "test").unwrap();
    symlink(&inner, f.0.join("shortcut")).unwrap();
    let blocked = [f.0.join("sKip")];
    assert!(covers(&f.0, &first));
    assert!(covers(&first, &nested));
    assert!(!covers(&first, &sibling));
    assert!(!covers(
        Path::new("/System"),
        Path::new("/System/Volumes/Data/Projects")
    ));
    let collect = |roots: &[PathBuf], recursive| {
        let mut seen = vec![];
        scan_filtered(
            roots,
            &blocked,
            recursive,
            |dir, name, _| seen.push(dir.join(name)),
            || false,
        )
        .unwrap();
        seen.sort();
        seen
    };
    assert_eq!(
        collect(std::slice::from_ref(&f.0), false),
        [first.clone(), sibling.clone()],
    );
    let shallow = collect(&[f.0.clone(), first.clone(), inner.clone()], false);
    assert!(shallow.contains(&first.join("one.txt")));
    assert!(!shallow.contains(&nested.join("查找.txt")));
    assert!(collect(std::slice::from_ref(&inner), true).is_empty());
    let deep = collect(&[f.0.clone(), first, inner], true);
    assert!(!deep.iter().any(|p| p.starts_with(&skipped)));
    assert!(deep.contains(&sibling.join("查找.txt")));
    assert_eq!(
        deep.iter()
            .filter(|p| **p == nested.join("查找.txt"))
            .count(),
        1
    );
    assert!(is_excluded(
        Path::new("/System/Volumes/Data/Users/demo/工作/草稿.txt"),
        &[PathBuf::from("/Users/demo/工作")],
    ));
    assert!(!is_excluded(
        Path::new("/Users/demo/工作记录/草稿.txt"),
        &[PathBuf::from("/System/Volumes/Data/Users/demo/工作")],
    ));
}

#[test]
fn explicit_dot_subtree_survives_parent_discovery_without_opening_package_contents() {
    let f = Fixture::new();
    let hidden = f.0.join(".rustup");
    let docs = hidden.join("toolchains/stable/share/doc/rust/html");
    let file = docs.join("std/vec/struct.Vec.html");
    let sibling = hidden.join("other.txt");
    let packaged = f.0.join("Example.app/Contents/.private");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::create_dir_all(&packaged).unwrap();
    fs::write(&file, "doc").unwrap();
    fs::write(&sibling, "other").unwrap();
    fs::write(packaged.join("internal.txt"), "internal").unwrap();

    assert!(!covers(&f.0, &hidden));
    assert!(!covers(&f.0, &docs));
    assert!(covers(&hidden, &docs));
    assert!(covers(&f.0, &packaged));
    let roots = [f.0.clone(), docs.clone(), packaged];
    let collect = |roots: &[PathBuf], blocked: &[PathBuf]| {
        let mut files = vec![];
        scan_filtered(
            roots,
            blocked,
            true,
            |dir, name, folder| {
                if !folder {
                    files.push(dir.join(name));
                }
            },
            || false,
        )
        .unwrap();
        files
    };
    assert!(collect(&roots[..1], &[]).is_empty());
    assert_eq!(collect(&roots, &[]), [file.clone()]);
    assert!(collect(&roots, &[hidden]).is_empty());
    assert!(Checks::new(&roots[..1]).resolve(&file, false).is_none());
    let mut checks = Checks::new(&roots[..2]);
    assert!(checks.resolve(&file, false).is_some());
    assert!(checks.resolve(&sibling, false).is_none());
}

#[test]
fn filesystem_events_track_moves_on_both_sides_and_root_replacement() {
    use std::time::{Duration, Instant};
    let f = Fixture::new();
    let root = f.0.join("watch");
    let left = root.join("incoming");
    let right = root.join("archive");
    for dir in [&left, &right] {
        fs::create_dir_all(dir).unwrap();
    }
    let mut watcher = Watcher::new(std::slice::from_ref(&root)).unwrap();
    assert!(watcher.active() && watcher.current());
    let await_paths = |watcher: &mut Watcher, expected: &[&Path]| {
        let mut missing = expected.to_vec();
        let start = Instant::now();
        loop {
            if let Some(changes) = watcher.take_changes() {
                assert!(changes.iter().all(|path| path.starts_with(&root)));
                // Dropped or coalesced events require a full rescan.
                if changes.is_empty() {
                    return;
                }
                missing.retain(|p| !changes.iter().any(|item| *p == item.as_path()));
                if missing.is_empty() {
                    return;
                }
            }
            assert!(
                start.elapsed() < Duration::from_secs(8),
                "missing changes: {missing:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let folder = left.join("资料");
    let moved = right.join("改名");
    fs::create_dir(&folder).unwrap();
    await_paths(&mut watcher, &[&folder]);
    let original = folder.join("source.txt");
    let renamed = folder.join("renamed.txt");
    fs::write(&original, "hello").unwrap();
    await_paths(&mut watcher, &[&original]);
    fs::rename(&original, &renamed).unwrap();
    await_paths(&mut watcher, &[&original, &renamed]);
    fs::rename(&folder, &moved).unwrap();
    await_paths(&mut watcher, &[&folder, &moved]);
    let removed = moved.join("renamed.txt");
    fs::remove_file(&removed).unwrap();
    await_paths(&mut watcher, &[&removed]);
    fs::rename(&root, f.0.join("old-watch")).unwrap();
    fs::create_dir(&root).unwrap();
    assert!(!watcher.current());
    let start = Instant::now();
    while !watcher.changed() {
        assert!(
            start.elapsed() < Duration::from_secs(8),
            "root change was not observed"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!watcher.active());
}
