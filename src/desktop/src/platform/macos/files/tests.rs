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
