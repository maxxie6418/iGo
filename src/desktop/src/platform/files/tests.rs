use super::*;
use std::{
    fs, thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir();
        let uniq = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = base.join(format!(
            "igo-tp02-{}-{uniq}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert_eq!(self.0.parent(), Some(std::env::temp_dir().as_path()));
        assert!(
            self.0
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("igo-tp02-")
        );
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn await_notification(w: &mut Watcher) {
    let start = Instant::now();
    while !w.changed() {
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "文件变化未及时送达"
        );
        thread::sleep(Duration::from_millis(5));
    }
    assert!(w.active());
}
#[test]
fn isolated_directory_watch_scan_and_permissions() {
    let test = Fixture::new();
    // TEMP can use an 8.3 alias. Derive candidates from the same long path
    // used by the index, while retaining the original fixture for cleanup.
    let root = normalize(&test.0).unwrap().join("文件 root");
    let inside = root.join("第一层");
    let folder = inside.join("folder");
    fs::create_dir_all(&folder).unwrap();
    let roots = [normalize(&root).unwrap(), inside.clone(), root.clone()];
    let mut watch = Watcher::new(&roots).unwrap();
    assert_eq!(watch.root_count(), 1);
    assert!(!watch.changed());
    let path = inside.join("目录外.txt");
    fs::write(&path, b"").unwrap();
    await_notification(&mut watch);
    let renamed = folder.join("含 空格.txt");
    fs::rename(&path, &renamed).unwrap();
    await_notification(&mut watch);
    assert!(!allowed(&roots, &path, false));
    assert!(allowed(&roots, &renamed, false));
    assert!(allowed(&roots, &inside, true));
    assert!(!allowed(&roots, &inside, false));
    assert!(!allowed(&roots, &renamed, true));
    let outside = test.0.join("文件 root2");
    fs::create_dir(&outside).unwrap();
    assert!(!allowed(&roots, &outside, true));
    assert!(!allowed(&roots, &inside.join(r"..\第一层"), true));
    assert!(!allowed(&roots, &inside.join("a.txt:stream"), false));
    assert!(!allowed(&[PathBuf::new()], &inside, true));
    let script = root.join("danger.CmD");
    fs::write(&script, b"").unwrap();
    assert!(
        open_checked(
            &roots,
            &script,
            false,
            false,
            Checks::new(&roots).identity(&script, false).unwrap()
        )
        .unwrap_err()
        .contains("定位")
    );
    let mut items = Vec::new();
    let skipped = scan(
        &roots,
        |p, n, d| items.push((p.to_path_buf(), n.to_owned(), d)),
        || false,
    )
    .unwrap();
    assert_eq!(skipped, 0);
    assert_eq!(items.len(), 4);
    assert_eq!(items[0].0, items[1].0);
    assert_eq!(items[3].1, "含 空格.txt");
    let mut count = 0;
    assert!(scan(&roots, |_, _, _| count += 1, || true).is_err());
    assert_eq!(count, 0);
    let mut visited = 0;
    let skipped = scan(
        &[test.0.join("gone"), root.clone()],
        |_, _, _| visited += 1,
        || false,
    )
    .unwrap();
    assert_eq!((skipped, visited), (1, 4));
    let mut batch = Vec::new();
    let mut scattered = Vec::new();
    for i in 0..60 {
        let f = inside.join(format!("{i}.txt"));
        fs::write(&f, b"").unwrap();
        batch.push(f);
        let branch = inside.join(format!("d{i}"));
        fs::create_dir(&branch).unwrap();
        let file = branch.join("report.txt");
        fs::write(&file, []).unwrap();
        scattered.push(file);
    }
    for (name, list) in [("shared", batch), ("distributed", scattered)] {
        let start = Instant::now();
        assert!(list.iter().all(|p| allowed(&roots, p, false)));
        let isolated = start.elapsed().as_micros();
        let start = Instant::now();
        let mut checks = Checks::new(&roots);
        assert!(list.iter().all(|p| checks.allowed(p, false)));
        drop(checks);
        eprintln!(
            "layout={name} count=60 individual_us={isolated} batched_us={}",
            start.elapsed().as_micros()
        );
    }
    drop(watch);
    fs::rename(&root, test.0.join("新位置")).unwrap();
    assert!(!allowed(&roots, &renamed, false));
    assert!(scan(&roots, |_, _, _| {}, || false).is_err());
}

#[test]
fn fixed_drive_enumeration_skips_nonlocal_drives_and_retains_partial_results() {
    use windows_sys::Win32::System::WindowsProgramming::{DRIVE_REMOTE, DRIVE_REMOVABLE};
    let kind = |letter| match letter {
        b'C' | b'F' | b'Z' => DRIVE_FIXED,
        b'D' => DRIVE_REMOTE,
        b'E' => DRIVE_REMOVABLE,
        _ => panic!("unexpected letter {letter}"),
    };
    let resolve = |p: &Path| match p.to_str().unwrap() {
        r"C:\" | r"Z:\" => Ok(p.to_owned()),
        r"F:\" => Err("unavailable".into()),
        _ => panic!("unexpected root {p:?}"),
    };
    let roots = vec![PathBuf::from(r"C:\"), PathBuf::from(r"Z:\")];
    let mask = (1 << 2) | (1 << 3) | (1 << 4) | (1 << 25);
    assert_eq!(fixed_roots(mask, kind, resolve), (roots.clone(), false));
    assert_eq!(fixed_roots(mask | (1 << 5), kind, resolve), (roots, true));
    assert_eq!(fixed_roots(0, kind, resolve), (vec![], true));
}

#[test]
fn recursive_and_shallow_scans_respect_exclusions_and_directory_boundaries() {
    let test = Fixture::new();
    let root = normalize(&test.0).unwrap();
    let hidden = root.join("Équipe");
    let sibling = root.join("Équipe2");
    let inner = sibling.join("inner");
    fs::create_dir_all(hidden.join("nested")).unwrap();
    fs::write(hidden.join("nested").join("secret.txt"), []).unwrap();
    fs::create_dir_all(&inner).unwrap();
    fs::write(inner.join("nested.txt"), []).unwrap();
    fs::write(root.join("visible.txt"), []).unwrap();
    let excluded = [root.join("éQUIPE")];
    assert!(is_excluded(&hidden.join("nested"), &excluded));
    assert!(!is_excluded(&sibling, &excluded));

    let collect = |roots: &[PathBuf], recursive| {
        let mut names = Vec::new();
        assert_eq!(
            scan_filtered(
                roots,
                &excluded,
                recursive,
                |_, n, _| names.push(n.to_owned()),
                || false
            ),
            Ok(0)
        );
        names.sort();
        names
    };
    let roots = std::slice::from_ref(&root);
    assert_eq!(
        collect(roots, true),
        ["inner", "nested.txt", "visible.txt", "Équipe2"]
    );
    assert_eq!(collect(roots, false), ["visible.txt", "Équipe2"]);
    assert_eq!(
        collect(&[root, sibling], false),
        ["inner", "visible.txt", "Équipe2"]
    );
    assert!(collect(&[hidden.join("nested")], true).is_empty());
}

#[test]
fn watcher_reports_complete_move_paths_and_allows_root_replacement() {
    let test = Fixture::new();
    let root = normalize(&test.0).unwrap().join("watched");
    let source = root.join("源");
    let target = root.join("新 位置");
    fs::create_dir_all(&source).unwrap();
    fs::create_dir(&target).unwrap();
    let old = source.join("old.txt");
    fs::write(&old, []).unwrap();
    let mut watch = Watcher::new(std::slice::from_ref(&root)).unwrap();
    let new = target.join("新名字.txt");
    fs::rename(&old, &new).unwrap();
    let moved = root.join("移动后");
    fs::rename(&source, &moved).unwrap();
    let mut paths = std::collections::BTreeSet::new();
    let expected = std::collections::BTreeSet::from([old, new, source, moved]);
    let deadline = Instant::now() + Duration::from_secs(3);
    while !expected.is_subset(&paths) {
        if let Some(batch) = watch.take_changes() {
            assert!(!batch.is_empty());
            paths.extend(batch);
        }
        assert!(Instant::now() < deadline, "缺少移动通知 {paths:?}");
        thread::sleep(Duration::from_millis(5));
    }
    assert!(watch.current());
    fs::rename(&root, test.0.join("moved")).unwrap();
    fs::create_dir(&root).unwrap();
    assert!(!watch.current());
    drop(watch);
    // A read pending with no notifications must be cancellable as well.
    for _ in 0..8 {
        drop(Watcher::new(std::slice::from_ref(&root)).unwrap());
    }
    fs::remove_dir(root).unwrap();
}

#[test]
fn path_copy_uses_live_spelling_and_rejects_replacements_and_removed_roots() {
    let f = Fixture::new();
    let roots = [normalize(&f.0).unwrap()];
    let root = &roots[0];
    let before = root.join("report.txt");
    let after = root.join("Report.TXT");
    fs::write(&before, []).unwrap();
    let id = Checks::new(&roots).identity(&before, false).unwrap();
    fs::rename(&before, &after).unwrap();
    // Exercise the exact path consumer without opening the real clipboard.
    let copied = Checks::new(&roots).with_verified_path(&before, false, id, |path| {
        assert!(fs::rename(path, root.join("moved")).is_err());
        PathBuf::from(path)
    });
    assert_eq!(copied.as_ref(), Some(&after));
    let refused = |scope: &[PathBuf]| {
        assert!(
            Checks::new(scope)
                .with_verified_path(&after, false, id, |_| panic!("stale copy"))
                .is_none()
        );
    };
    refused(&[]);
    fs::rename(&after, root.join("moved")).unwrap();
    fs::write(&after, []).unwrap();
    refused(&roots);
    assert!(open_checked(&roots, &after, false, true, id).is_err());
    assert!(open_checked(&roots, &after, false, false, id).is_err());
}

#[test]
fn offline_result_denies_locked_file() {
    use std::os::windows::fs::OpenOptionsExt;
    let test = Fixture::new();
    let roots = [normalize(&test.0).unwrap()];
    let p = roots[0].join("locked.pdf");
    fs::write(&p, []).unwrap();
    let locked = File::options().write(true).share_mode(0).open(&p).unwrap();
    assert!(!allowed(&roots, &p, false));
    drop(locked);
    assert!(allowed(&roots, &p, false));
}

#[test]
fn local_link_is_never_traversed() {
    use std::os::windows::fs::symlink_dir;
    let tree = Fixture::new();
    let outside = Fixture::new();
    let roots = [normalize(&tree.0).unwrap()];
    let target = outside.0.join("out.txt");
    fs::write(&target, b"").unwrap();
    let link = tree.0.join("shortcut");
    if let Err(e) = symlink_dir(&outside.0, &link) {
        assert_eq!(e.raw_os_error(), Some(1314), "无法准备测试重解析点");
        // 普通账户未授予符号链接权限时，在两棵隔离测试树之间创建目录联接。
        junction::create(&outside.0, &link).expect("目录联接创建失败");
        eprintln!("reparse_test=junction");
    }
    assert!(normalize(&link).is_err());
    assert!(!allowed(&roots, &link.join("out.txt"), false));
    assert_eq!(
        scan(&roots, |_, _, _| panic!("不应进入目录链接"), || false),
        Ok(1)
    );
    fs::remove_dir(link).unwrap();
}

#[test]
fn preview_only_reads_current_verified_text_and_honors_cancellation() {
    use preview::Content;
    let tree = Fixture::new();
    let roots = [normalize(&tree.0).unwrap()];
    let path = roots[0].join("按需.TXT");
    fs::write(
        &path,
        format!("\u{feff}{}\r\n{}", "测试", "字".repeat(3000)),
    )
    .unwrap();
    let id = Checks::new(&roots).identity(&path, false).unwrap();
    assert!(preview::read(&[], &path, false, id, None, || false).is_err());
    assert!(preview::read(&roots, &path, false, id, None, || true).is_err());
    let read = |prior| preview::read(&roots, &path, false, id, prior, || false);
    let data = read(None).unwrap().unwrap();
    let Content::Text(t) = data.content else {
        panic!("no text")
    };
    assert!(t.starts_with("测试\n") && t.ends_with("字…") && t.len() <= 4100);
    assert!(read(Some(data.revision)).unwrap().is_none());
    fs::write(&path, b"text\0binary").unwrap();
    assert!(matches!(
        read(Some(data.revision)).unwrap().unwrap().content,
        Content::Message(_)
    ));
    fs::write(&path, [0xfe, 0xff, 0x02]).unwrap();
    assert!(matches!(
        read(None).unwrap().unwrap().content,
        Content::Message(_)
    ));

    // Hold onto the old file under a different name, preventing ID reuse.
    fs::rename(&path, roots[0].join("original")).unwrap();
    fs::write(&path, "replacement").unwrap();
    assert_ne!(Checks::new(&roots).identity(&path, false), Some(id));
    assert!(read(None).is_err());
    // Invalid identity must fail *before* any call into Shell.
    assert!(open_checked(&roots, &path, false, false, id).is_err());
    fs::remove_file(&path).unwrap();
    assert!(read(None).is_err());
}

#[test]
fn preview_rejects_links_and_defers_unsupported_and_oversized_formats() {
    use preview::Content;
    let tree = Fixture::new();
    let roots = [normalize(&tree.0).unwrap()];
    let outside = Fixture::new();
    let foreign = outside.0.join("external.txt");
    fs::write(&foreign, b"must not be read").unwrap();
    let linked = roots[0].join("same.txt");
    fs::hard_link(&foreign, &linked).unwrap();
    let get = |p: &Path, dir| {
        let id = Checks::new(&roots).identity(p, dir).unwrap();
        preview::read(&roots, p, dir, id, None, || false)
            .unwrap()
            .unwrap()
    };
    assert!(matches!(get(&linked, false).content, Content::Message(_)));
    let dir = roots[0].join("file.png");
    fs::create_dir(&dir).unwrap();
    let data = get(&dir, true);
    assert!(matches!(data.content, Content::Icon));
    assert!(data.size.is_empty());
    let large = roots[0].join("large.jpg");
    File::create(&large)
        .unwrap()
        .set_len(17 * 1024 * 1024)
        .unwrap();
    assert!(matches!(get(&large, false).content, Content::Message(msg) if msg.contains("过大")));
    fs::write(&large, b"invalid").unwrap();
    assert!(matches!(get(&large, false).content, Content::Message(msg) if msg.contains("解码")));
    for name in ["script.ps1", "app.Exe", "危险.lnk", "预算.xlsx", "doc.pdf"] {
        let path = roots[0].join(name);
        fs::write(&path, b"plain text").unwrap();
        assert!(matches!(get(&path, false).content, Content::Icon));
        assert_eq!(
            can_open(&path, false),
            name.ends_with(".xlsx") || name.ends_with(".pdf")
        );
        assert!(can_open(&path, true));
    }
}
