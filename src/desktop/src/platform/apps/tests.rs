use super::*;
use std::{collections::HashSet, time::Instant};

#[test]
fn preserve_distinct_shortcuts_and_scopes() {
    let root = Path::new(r"C:\Test");
    let app = |scope, path: &str| shortcuts::entry(scope, root, &root.join(path)).unwrap();
    let left = app("user", r"One\Editor.lnk");
    let right = app("user", r"Two\Editor.lnk");
    assert_eq!(left.name, right.name);
    assert_ne!(left.id, right.id);
    assert_ne!(left.id, app("common", r"One\Editor.lnk").id);
    assert_eq!(app("user", "Editor.appref-ms").name, "Editor");
}

#[test]
fn refuse_unsafe_or_unrecognized_cache_paths() {
    let root = Path::new(r"C:\Test");
    for path in [
        r"C:\Other\Editor.exe",
        r"C:\Test\..\Editor.exe",
        r"C:\Test\Editor.exe:stream.exe",
        r"C:\Test\.\Editor.exe",
        r"C:\Test\Editor.cmd",
        r"C:\Test\Editor.bat",
        r"C:\Test\Editor.url",
        r"\\server\Test\Editor.lnk",
        "C:\\Test\\X\0Y.exe",
    ] {
        assert!(shortcuts::entry("user", root, Path::new(path)).is_none());
    }
}

#[test]
fn unreadable_menu_does_not_block_packages_or_qualify_for_caching() {
    let package = AppEntry {
        id: "package:Example_123456789abcd!Test".into(),
        name: "Sample".into(),
        source: "Example_123456789abcd!Test".into(),
        kind: AppKind::Packaged,
    };
    let scan = discover_sources(
        [None, Some(("user", PathBuf::new()))],
        |_| panic!("unreadable menus should not be published"),
        |entries| {
            entries.push(package.clone());
            Ok(())
        },
    )
    .unwrap();
    assert!(!scan.complete);
    assert_eq!(scan.entries, [package]);
    assert!(discover_sources([None], |_| {}, |_| Ok(())).is_err());
}

#[test]
fn reject_arbitrary_shell_names() {
    assert!(package_id("Example.App_123456789abcd!Main"));
    for bad in [
        "shell:AppsFolder",
        "Example!Main",
        "Example_123456789abcd!X/command",
        "Example_123456789abcd!Main!Extra",
        "Example_123456789abcd!Main -Extra",
        "Example_123456789abcd!Main\0",
    ] {
        assert!(!package_id(bad));
    }
}

// 真实枚举仅手动执行。禁止输出应用名、路径和 AUMID，禁止调用 launch / locate。
#[test]
#[ignore = "只读检查菜单先行、最终合并和目录采集耗时"]
fn windows_menu_progress() {
    let start = Instant::now();
    let mut provisional = Vec::new();
    let scan = discover_progress(|entries| {
        eprintln!(
            "menu_us={} count={}",
            start.elapsed().as_micros(),
            entries.len()
        );
        assert!(!entries.is_empty());
        assert!(entries.iter().all(|app| app.kind == AppKind::Shortcut));
        provisional.extend_from_slice(entries);
    })
    .expect("应用目录收集失败");
    assert!(scan.complete, "开始菜单或已注册来源未完整读取");
    let apps = scan.entries;
    eprintln!(
        "complete_us={} count={}",
        start.elapsed().as_micros(),
        apps.len()
    );
    assert_eq!(
        provisional.len(),
        apps.iter()
            .filter(|app| app.kind == AppKind::Shortcut)
            .count()
    );
    assert!(provisional.iter().all(|app| apps.contains(app)));
    let before = provisional.len();
    unique_launchers(&mut provisional, &Default::default());
    eprintln!("equivalent shortcuts hidden={}", before - provisional.len());
    let after = provisional.len();
    unique_launchers(&mut provisional, &Default::default());
    assert_eq!(after, provisional.len());
}

#[test]
#[ignore = "读取当前机器的开始菜单和 AppsFolder，仅输出汇总"]
fn windows_apps_smoke() {
    let start = Instant::now();
    let apps = discover().expect("读取应用目录");
    let elapsed = start.elapsed();
    let unique: HashSet<_> = apps.iter().map(|app| &app.id).collect();
    assert_eq!(unique.len(), apps.len());
    let _com = Apartment::enter().unwrap();
    for kind in [AppKind::Shortcut, AppKind::Packaged] {
        let selected = apps
            .iter()
            .filter(|app| app.kind == kind)
            .collect::<Vec<_>>();
        let check = |app| match kind {
            AppKind::Packaged => checked_package(app).is_some(),
            AppKind::Shortcut => checked_shortcut(app).is_some(),
        };
        let valid = selected.iter().filter(|entry| check(entry)).count();
        if kind == AppKind::Shortcut {
            let mut errors = std::collections::BTreeMap::new();
            let mut located = 0;
            for entry in &selected {
                let path = checked_shortcut(entry).expect("入口校验");
                if let Err(reason) = shortcuts::verify_launch(path) {
                    *errors.entry(reason).or_insert(0usize) += 1;
                }
                if with_location(path, |_| Ok(())).is_ok() {
                    located += 1;
                }
            }
            let pass = selected.len() - errors.values().sum::<usize>();
            eprintln!(
                "local_preflight={pass}/{} reasons={errors:?} location_roundtrip={located}",
                selected.len()
            );
        }
        let count = selected.len();
        let mut sources = std::collections::BTreeMap::new();
        let icons = selected
            .iter()
            .filter_map(|app| {
                let scope = if app.id.starts_with("shortcut:user:") {
                    "user"
                } else if app.id.starts_with("shortcut:common:") {
                    "common"
                } else {
                    "package"
                };
                let (rgba, source) = icon_with_source(app, 53).unzip();
                *sources.entry((scope, source)).or_insert(0) += 1usize;
                rgba
            })
            .inspect(|rgba| {
                assert_eq!(rgba.len(), 53 * 53 * 4);
                assert!(rgba.as_chunks::<4>().0.iter().any(|p| p[3] > 0));
            })
            .count();
        eprintln!("icon_sources={sources:?}");
        eprintln!(
            "discovery_ms={} kind={kind:?} count={} valid={valid} icons={icons}/{count}",
            elapsed.as_millis(),
            selected.len()
        );
        assert!(!selected.is_empty());
        assert_eq!(valid, selected.len());
        let mut fake = selected[0].clone();
        fake.id.push_str("-tampered");
        assert!(!check(&fake));
        let mut fake = selected[0].clone();
        fake.name.push_str("-tampered");
        assert!(!check(&fake));
    }
}

#[test]
#[ignore = "在隔离目录内用 rustc 生成无窗口标记程序，实际通过 Shell 打开一次测试快捷方式"]
fn isolated_shell_launch() {
    use std::{
        fs,
        os::windows::process::CommandExt,
        process::Command,
        thread,
        time::{Duration, SystemTime, UNIX_EPOCH},
    };
    use windows::{
        Win32::{System::Com::IPersistFile, UI::WindowsAndMessaging::SW_HIDE},
        core::Interface,
    };

    let _com = Apartment::enter().unwrap();
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("igo-shell-{}-{nonce}", std::process::id()));
    fs::create_dir(&root).unwrap();
    assert!(shortcuts::local(&root).is_some());
    let source = root.join("marker.rs");
    let target = root.join("proof app.exe");
    let path = root.join("测试程序.lnk");
    let proof = root.join("proof");
    // 独立的 Windows 子系统程序，不加载任何产品代码，也不能接受外部写入路径。
    fs::write(
        &source,
        r#"
        #![windows_subsystem = "windows"]
        use std::{env, fs::File, io::Write};
        fn main() {
            let dir = env::current_exe().unwrap();
            let args = env::args().skip(1).collect::<Vec<_>>().join("|");
            let mut file = File::create_new(dir.with_file_name("proof")).unwrap();
            file.write_all(args.as_bytes()).unwrap();
        }
    "#,
    )
    .unwrap();
    let build = Command::new("rustc")
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .current_dir(&root)
        .args(["marker.rs", "-o", "proof app.exe"])
        .output()
        .unwrap();
    assert!(build.status.success(), "无法编译标记程序");

    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
        link.SetPath(&HSTRING::from(target.as_os_str())).unwrap();
        link.SetArguments(w!("--sample \"两个 单词\" --mode=A"))
            .unwrap();
        link.SetWorkingDirectory(&HSTRING::from(root.as_os_str()))
            .unwrap();
        link.SetShowCmd(SW_HIDE).unwrap();
        let persisted: IPersistFile = link.cast().unwrap();
        persisted
            .Save(&HSTRING::from(path.as_os_str()), true)
            .unwrap();
    }

    let mut apps = Vec::new();
    shortcuts::collect("test", &root, &mut apps).unwrap();
    let app = apps.iter().find(|item| item.name == "测试程序").unwrap();
    let run = |entry: &AppEntry| {
        open_entry(
            entry_under(entry, "test", &root).ok_or(UNAVAILABLE)?,
            SW_HIDE,
            false,
        )
    };
    let mut fake = app.clone();
    fake.source = target.to_str().unwrap().to_owned();
    assert!(entry_under(&fake, "test", &root).is_none());
    assert!(!proof.exists());
    run(app).expect("Shell 拒绝测试入口");
    let start = Instant::now();
    loop {
        if fs::read_to_string(&proof).is_ok_and(|s| s == "--sample|两个 单词|--mode=A")
            && fs::remove_file(&target).is_ok()
        {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "未收到完整启动参数"
        );
        thread::sleep(Duration::from_millis(25));
    }
    fs::remove_file(&proof).unwrap();
    assert_eq!(
        shortcuts::verify_launch(&path).err(),
        Some(shortcuts::Unavailable::Missing)
    );
    assert!(with_location(&path, |_| Ok(())).is_ok());
    assert!(run(app).is_err());
    fs::remove_file(&path).unwrap();
    assert!(run(app).is_err());
    assert!(!proof.exists());
    fs::remove_file(&source).unwrap();
    let symbols = target.with_extension("pdb");
    if symbols.exists() {
        fs::remove_file(symbols).unwrap();
    }
    fs::remove_dir(&root).unwrap();
}
