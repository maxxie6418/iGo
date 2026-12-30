use super::*;
use std::{
    os::unix::fs::symlink,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn reject_untrusted_cached_targets_before_system_actions() {
    for source in [
        "/tmp/Forged.app",
        "/Applications/../tmp/Forged.app",
        "/Applications/.hidden/Forged.app",
        "/Applications/Outer.app/Contents/Forged.app",
        "https://example.invalid/Forged.app",
    ] {
        let forged = AppEntry {
            id: format!("bundle:fake:{source}"),
            name: "Forged".into(),
            source: source.into(),
            kind: AppKind::Bundle,
        };
        assert!(checked(&forged).is_none());
        assert!(launch(&forged, false).is_err());
        assert!(launch(&forged, true).is_err());
        assert!(locate(&forged).is_err());
        assert!(icon(&forged, 32).is_none());
    }
}

#[test]
fn discovery_ignores_links_and_helpers_and_rechecks_the_plist() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("igo-apps-{}-{nonce}", std::process::id()));
    let demo = root.join("Group/Test.app");
    let contents = demo.join("Contents");
    fs::create_dir_all(contents.join("MacOS")).unwrap();
    let binary = contents.join("MacOS/Test");
    fs::write(&binary, []).unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
    let write = |id: &str, exec: &str| {
        let plist = format!(
            r#"<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>{id}</string>
            <key>CFBundlePackageType</key><string>APPL</string>
            <key>CFBundleExecutable</key><string>{exec}</string></dict></plist>"#
        );
        fs::write(contents.join("Info.plist"), plist).unwrap();
    };
    write("org.example.app", "Test");
    symlink(&demo, root.join("Alias.app")).unwrap();
    symlink(&root, root.join("Group/Cycle")).unwrap();
    let nested = contents.join("Helpers/Helper.app/Contents");
    fs::create_dir_all(nested.join("MacOS")).unwrap();
    fs::copy(&binary, nested.join("MacOS/Test")).unwrap();
    fs::copy(contents.join("Info.plist"), nested.join("Info.plist")).unwrap();
    let mut scan = Discovery {
        entries: vec![],
        complete: true,
    };
    scan.visit(&root, 0).unwrap();
    assert!(scan.complete);
    assert_eq!(scan.entries.len(), 1);
    let original = &scan.entries[0];
    assert_eq!(*original, entry(&demo).unwrap().unwrap());
    write("org.example.changed", "Test");
    assert_ne!(original.id, entry(&demo).unwrap().unwrap().id);
    write("org.example.changed", "../MacOS/Test");
    assert!(entry(&demo).unwrap().is_none());
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "只读核查本机应用、系统本地化名称与图标，输出汇总"]
fn macos_apps_smoke() {
    let mut early = vec![];
    let scan = discover_progress(|subset| early.extend_from_slice(subset)).unwrap();
    assert!(scan.entries.windows(2).all(|pair| pair[0].id < pair[1].id));
    assert!(early.iter().all(|entry| scan.entries.contains(entry)));
    let calculator = scan
        .entries
        .iter()
        .find(|app| app.source.ends_with("/Calculator.app"))
        .unwrap();
    assert!(checked(calculator).is_some());
    assert!(icon(calculator, 0).is_none());
    assert!(icon(calculator, 257).is_none());
    let mut altered = calculator.clone();
    altered.id.push('!');
    assert!(checked(&altered).is_none());
    let valid = scan
        .entries
        .iter()
        .filter(|app| checked(app).is_some())
        .count();
    let icons = scan
        .entries
        .iter()
        .filter_map(|app| icon(app, 70))
        .filter(|pixels| {
            pixels.len() == 70 * 70 * 4 && pixels.as_chunks::<4>().0.iter().any(|rgba| rgba[3] > 0)
        })
        .count();
    eprintln!(
        "apps={} complete={} early={} valid={valid} icons={icons} calculator={}",
        scan.entries.len(),
        scan.complete,
        early.len(),
        calculator.name
    );
    assert!(icons > 0);
    assert!(icon(calculator, 35).is_some());
}
