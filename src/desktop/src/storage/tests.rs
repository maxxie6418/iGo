use super::*;

struct Sandbox(Store);

#[test]
fn rename_reuses_legacy_profile_without_copying_or_merging_files() {
    let sandbox = Sandbox::new();
    let base = &sandbox.0.root;
    let current = base.join("iGo/rewrite");
    let old = base.join("iSpace/rewrite");
    assert_eq!(select_profile(base).unwrap(), ("iGo", current.clone()));
    assert!(!current.exists());
    let previous = Store::isolated(old.clone());
    fs::create_dir_all(&old).unwrap();
    previous.save(&personalized()).unwrap();
    let note = br"{\rtf1\ansi keep my note}";
    previous.save_note(note).unwrap();
    let (id, root) = select_profile(base).unwrap();
    assert_eq!(id, "iSpace");
    assert_eq!(root, old);
    let reopened = Store::isolated(root);
    assert_eq!(reopened.load_note().unwrap().0, note);
    assert!(reopened.load().unwrap().0.dark);
    assert!(!current.exists());
    fs::create_dir_all(&current).unwrap();
    assert_eq!(select_profile(base).unwrap(), ("iGo", current.clone()));
    assert_eq!(previous.load_note().unwrap().0, note);
    assert!(fs::read_dir(current).unwrap().next().is_none());
}

#[test]
fn invalid_profile_never_silently_picks_another_location() {
    let sandbox = Sandbox::new();
    let base = &sandbox.0.root;
    fs::create_dir_all(base.join("iSpace/rewrite")).unwrap();
    fs::write(base.join("iGo"), b"not a folder").unwrap();
    assert!(select_profile(base).is_err());
}

#[test]
fn folder_favorites_restore_order_and_recover_without_touching_apps() {
    let sandbox = Sandbox::new();
    let store = &sandbox.0;
    store.save(&personalized()).unwrap();
    let before = fs::read(store.primary()).unwrap();
    let mut book = store.load_folders().unwrap().0;
    assert!(book.ids().is_empty());
    book.reconcile(&["sample-a".into(), "sample-b".into()]);
    let path = store.root.join("project");
    book.put(&path, None).unwrap();
    let id = book.find(path.to_str().unwrap()).unwrap().to_owned();
    assert!(book.move_item(&id, -1));
    assert!(book.rename(&id, "项目").is_ok());
    store.save_folders(&book).unwrap();
    let reopened = Store::isolated(store.root.clone());
    assert_eq!(reopened.load_folders().unwrap().0, book);
    let mut next = book.clone();
    assert!(next.remove(&id));
    store.save_folders(&next).unwrap();
    assert_eq!(reopened.load_folders().unwrap().0, next);
    fs::write(store.root.join("folder-favorites.json"), b"{").unwrap();
    let (restored, warning) = reopened.load_folders().unwrap();
    assert_eq!(restored, book);
    assert!(!warning.is_empty());
    assert_eq!(fs::read(store.primary()).unwrap(), before);
    assert!(!path.exists());
}

#[test]
fn reminders_survive_restart_reject_ambiguous_keys_and_recover_backup() {
    let sandbox = Sandbox::new();
    let store = &sandbox.0;
    let entry = Reminder {
        id: "test-paragraph".into(),
        at: 1_800_000_000,
        text: "准备评审".into(),
    };
    assert!(store.load_reminders().unwrap().0.is_empty());
    store.save_reminders(std::slice::from_ref(&entry)).unwrap();
    assert!(
        store
            .save_reminders(&[entry.clone(), entry.clone()])
            .is_err()
    );
    let reopened = Store::isolated(store.root.clone());
    assert_eq!(
        reopened.load_reminders().unwrap().0,
        std::slice::from_ref(&entry)
    );
    store.save_reminders(&[]).unwrap();
    assert!(reopened.load_reminders().unwrap().0.is_empty());
    let path = store.root.join("reminders.json");
    fs::write(&path, b"{").unwrap();
    let (recovered, warning) = reopened.load_reminders().unwrap();
    assert_eq!(recovered, [entry]);
    assert!(!warning.is_empty());
    let newer = br#"{"version":99,"data":[]}"#;
    fs::write(&path, newer).unwrap();
    assert!(reopened.load_reminders().is_err());
    assert!(reopened.save_reminders(&[]).is_err());
    assert_eq!(fs::read(path).unwrap(), newer);
}

impl Sandbox {
    fn new() -> Self {
        let root = unique(&crate::storage::test_base(), "igo-storage-test");
        fs::create_dir(&root).unwrap();
        Self(Store::isolated(root))
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let root = &self.0.root;
        assert_eq!(root.parent(), Some(crate::storage::test_base().as_path()));
        assert!(
            root.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("igo-storage-test-")
        );
        fs::remove_dir_all(root).unwrap();
    }
}

fn personalized() -> Preferences {
    let mut prefs = Preferences {
        dark: true,
        shortcut: shortcut_names()[1].into(),
        icons: false,
        numbers: true,
        show_recent: false,
        hide_on_blur: false,
        position: (0.23, 0.55),
        search: SearchPolicy {
            pinyin: false,
            prefer_recent: false,
            prefer_favorites: false,
        },
        ..Default::default()
    };
    for id in ["one", "第二个", "unavailable"] {
        prefs.usage.toggle_favorite(id);
        prefs.usage.launched(id, 6);
    }
    prefs
}

#[test]
fn old_preferences_keep_values_and_default_to_hide_on_blur() {
    let sandbox = Sandbox::new();
    let store = &sandbox.0;
    fs::write(
        store.primary(),
        br#"{"version":1,"data":{"dark":true,"icons":false}}"#,
    )
    .unwrap();
    let (mut prefs, warning) = store.load().unwrap();
    assert!(warning.is_empty());
    assert!(prefs.dark && !prefs.icons && prefs.hide_on_blur);
    store.save(&prefs).unwrap();
    assert!(
        !fs::read_to_string(store.primary())
            .unwrap()
            .contains("hide_on_blur")
    );
    prefs.hide_on_blur = false;
    store.save(&prefs).unwrap();
    assert_eq!(store.load().unwrap().0, prefs);
}

#[test]
fn new_profiles_index_all_disks_but_legacy_profiles_keep_their_choices() {
    let sandbox = Sandbox::new();
    let store = &sandbox.0;
    let custom = store.root.join("项目");
    let excluded = custom.join("临时");
    let defaults = store.load().unwrap().0;
    assert_eq!(defaults.files.standard, [true; 3]);
    assert!(defaults.files.all_local && defaults.files.auto_index);
    assert_eq!(defaults.files.engine, IndexEngine::Standard);
    assert!(defaults.files.excluded.is_empty());
    store.save(&defaults).unwrap();
    assert_eq!(store.load().unwrap().0, defaults);
    let old: Preferences = serde_json::from_str("{}").unwrap();
    assert!(!old.files.all_local && !old.files.auto_index);
    assert_eq!(old.files, FilePreferences::default());
    assert!(serde_json::to_value(&old).unwrap().get("files").is_none());

    let legacy = serde_json::json!({
        "enabled": true, "standard": [true, false, true], "extra": [&custom]
    });
    let raw = bytes(serde_json::json!({ "files": legacy })).unwrap();
    fs::write(store.primary(), raw).unwrap();
    let (mut prefs, warning) = store.load().unwrap();
    assert!(warning.is_empty());
    assert_eq!(serde_json::to_value(&prefs.files).unwrap(), legacy);
    prefs.files.all_local = true;
    prefs.files.excluded.push(excluded.clone());
    store.save(&prefs).unwrap();
    let reopened = Store::isolated(store.root.clone());
    let mut files = reopened.load().unwrap().0.files;
    assert!(files.all_local);
    assert_eq!(files.standard, [true, false, true]);
    assert_eq!(files.extra, [custom]);
    assert_eq!(files.excluded, [excluded]);
    files.all_local = false;
    prefs.files = files;
    reopened.save(&prefs).unwrap();
    assert_eq!(store.load().unwrap().0, prefs);
    prefs.files.excluded.clear();
    assert_eq!(serde_json::to_value(&prefs.files).unwrap(), legacy);
}

thread_local! {
    static INTERRUPT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(super) fn before_publish(path: &Path) {
    if INTERRUPT.get() && path.ends_with("settings.json") {
        // Skip destructors after the backup and temporary file have both
        // been flushed, just before publishing the new primary.
        std::process::exit(86);
    }
}

#[test]
fn interrupted_commit_preserves_the_last_successful_save() {
    const CHILD: &str = "IGO_STORAGE_INTERRUPTION_TEST";
    if let Some(parent) = std::env::var_os(CHILD) {
        assert_eq!(crate::storage::test_base(), Path::new(&parent));
        let root = Path::new(&parent).join("isolated-write");
        fs::create_dir(&root).unwrap();
        let store = Store::isolated(root);
        store.save(&personalized()).unwrap();
        INTERRUPT.set(true);
        store.save(&Preferences::default()).unwrap();
        panic!("storage interruption not reached");
    }
    let sandbox = Sandbox::new();
    let dir = &sandbox.0.root;
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "storage::tests::interrupted_commit_preserves_the_last_successful_save",
        ])
        .env(CHILD, dir)
        .env("TMP", dir)
        .env("TEMP", dir)
        .env("TMPDIR", dir)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(86), "child output: {output:?}");
    let store = Store::isolated(dir.join("isolated-write"));
    assert_eq!(store.load().unwrap(), (personalized(), String::new()));
    assert_eq!(
        fs::read(store.previous()).unwrap(),
        bytes(personalized()).unwrap()
    );
    let staged = fs::read_dir(&store.root)
        .unwrap()
        .flatten()
        .find(|f| f.file_name().to_string_lossy().starts_with("writing-"))
        .unwrap();
    assert_eq!(
        fs::read(staged.path()).unwrap(),
        bytes(Preferences::default()).unwrap()
    );
    store.save(&Preferences::default()).unwrap();
    assert_eq!(store.load().unwrap().0, Preferences::default());
    assert_eq!(
        fs::read(store.previous()).unwrap(),
        bytes(personalized()).unwrap()
    );
}

#[test]
fn isolated_restart_recovery_and_future_schema() {
    let sandbox = Sandbox::new();
    let store = &sandbox.0;
    assert_eq!(
        store.load().unwrap(),
        (Preferences::default(), String::new())
    );
    let prefs = personalized();
    store.save(&prefs).unwrap();
    let reopened = Store::isolated(store.root.clone());
    assert_eq!(reopened.load().unwrap().0, prefs);
    let mut second = prefs.clone();
    second.numbers = false;
    store.save(&second).unwrap();
    assert_eq!(store.load().unwrap().0, second);
    fs::write(store.primary(), b"incomplete").unwrap();
    let (restored, warning) = store.load().unwrap();
    assert_eq!(restored, prefs);
    assert!(!warning.is_empty());
    store.save(&restored).unwrap();
    assert!(fs::read_dir(&store.root).unwrap().flatten().any(|f| {
        f.file_name()
            .to_string_lossy()
            .starts_with("settings.damaged")
            && fs::read(f.path()).unwrap() == b"incomplete"
    }));
    let next = br#"{"version":99,"data":{"unknown":123}}"#;
    fs::write(store.primary(), next).unwrap();
    assert!(store.load().is_err());
    assert!(store.save(&prefs).is_err());
    assert_eq!(fs::read(store.primary()).unwrap(), next);
}

#[test]
fn no_silent_reset_with_broken_or_future_backup() {
    let sandbox = Sandbox::new();
    let store = &sandbox.0;
    let prefs = personalized();
    for backup in [
        &b"broken backup"[..],
        br#"{"version":2,"data":{"future":1}}"#,
    ] {
        fs::write(store.previous(), backup).unwrap();
        assert!(store.load().is_err());
        assert!(store.save(&prefs).is_err());
        assert!(!store.primary().exists());
        fs::write(store.primary(), b"broken primary").unwrap();
        assert!(store.load().is_err());
        assert!(store.save(&prefs).is_err());
        assert_eq!(fs::read(store.primary()).unwrap(), b"broken primary");
        assert_eq!(fs::read(store.previous()).unwrap(), backup);
        fs::remove_file(store.primary()).unwrap();
    }
    // A stale instance still holding readable v1 settings must not roll
    // a newer release's backup back to v1.
    let current = bytes(Preferences::default()).unwrap();
    fs::write(store.primary(), &current).unwrap();
    let before = fs::read(store.previous()).unwrap();
    assert_eq!(
        store.save(&prefs).unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
    assert_eq!(fs::read(store.primary()).unwrap(), current);
    assert_eq!(fs::read(store.previous()).unwrap(), before);
    fs::write(store.previous(), b"damaged backup").unwrap();
    store.save(&prefs).unwrap();
    assert_eq!(fs::read(store.previous()).unwrap(), current);
    assert!(fs::read_dir(&store.root).unwrap().flatten().any(|f| {
        f.file_name()
            .to_string_lossy()
            .starts_with("settings.damaged")
            && fs::read(f.path()).unwrap() == b"damaged backup"
    }));
}

#[test]
fn cached_entries_can_be_rebuilt_independently() {
    let sandbox = Sandbox::new();
    let store = &sandbox.0;
    let prefs = personalized();
    store.save(&prefs).unwrap();
    let entries = vec![AppEntry {
        id: "demo".into(),
        name: "sample".into(),
        source: "sample.exe".into(),
        kind: igo_core::AppKind::Shortcut,
    }];
    store.snapshot(&entries).unwrap();
    assert_eq!(store.cached().unwrap(), entries);
    fs::write(store.cache(), b"broken").unwrap();
    assert!(store.cached().is_none());
    let mut duplicate = entries.clone();
    duplicate.push(AppEntry {
        source: "other.exe".into(),
        ..entries[0].clone()
    });
    fs::write(store.cache(), bytes(&duplicate).unwrap()).unwrap();
    assert!(store.cached().is_none());
    store.snapshot(&entries).unwrap();
    assert!(store.snapshot(&duplicate).is_err());
    assert!(store.snapshot(&[]).is_err());
    assert_eq!(store.cached().unwrap(), entries);
    assert_eq!(store.load().unwrap().0, prefs);
    fs::remove_file(store.cache()).unwrap();
    assert!(store.cached().is_none());
    store.snapshot(&entries).unwrap();
    assert_eq!(store.cached().unwrap(), entries);
}

#[cfg(windows)]
#[test]
fn sharing_violation_cannot_publish_partial_changes() {
    use std::os::windows::fs::OpenOptionsExt;
    let sandbox = Sandbox::new();
    let store = &sandbox.0;
    let prefs = personalized();
    store.save(&prefs).unwrap();
    for path in [store.previous(), store.primary()] {
        // A real sharing violation, with no persistent ACL changes.
        let lock = File::options().read(true).share_mode(1).open(path).unwrap();
        assert!(store.save(&Preferences::default()).is_err());
        drop(lock);
        assert_eq!(store.load().unwrap().0, prefs);
        assert_eq!(fs::read(store.previous()).unwrap(), bytes(&prefs).unwrap());
        assert_eq!(fs::read_dir(&store.root).unwrap().count(), 2);
    }
    store.save(&Preferences::default()).unwrap();
    assert_eq!(store.load().unwrap().0, Preferences::default());
}

#[test]
fn preview_is_explicit_and_does_not_change_the_settings_format() {
    let sandbox = Sandbox::new();
    let s = &sandbox.0;
    s.save(&personalized()).unwrap();
    let original = fs::read(s.primary()).unwrap();
    assert!(!s.preview().unwrap());
    s.save_preview(true).unwrap();
    assert!(s.preview().unwrap());
    let path = s.root.join("preview.json");
    fs::write(&path, b"broken").unwrap();
    assert!(!s.preview().unwrap_or_default());
    s.save_preview(false).unwrap();
    assert!(!s.preview().unwrap());
    assert!(s.root.read_dir().unwrap().flatten().any(|e| {
        e.file_name()
            .to_string_lossy()
            .starts_with("preview.damaged-")
    }));
    let newer = br#"{"version":2,"data":false}"#;
    fs::write(&path, newer).unwrap();
    assert!(s.save_preview(true).is_err());
    assert_eq!(fs::read(path).unwrap(), newer);
    assert_eq!(fs::read(s.primary()).unwrap(), original);
    assert_eq!(s.load().unwrap().0, personalized());
}

#[test]
fn quick_restore_is_opt_in_and_independent_of_preview_and_legacy_settings() {
    let sandbox = Sandbox::new();
    let s = &sandbox.0;
    assert!(!s.quick_restore().unwrap());
    assert!(s.root.read_dir().unwrap().next().is_none());
    assert_eq!(Preferences::default().position, DEFAULT_POSITION);
    s.save(&personalized()).unwrap();
    s.save_preview(true).unwrap();
    let settings = fs::read(s.primary()).unwrap();
    let backup = fs::read(s.previous()).unwrap();
    let preview = fs::read(s.root.join("preview.json")).unwrap();
    assert!(!s.quick_restore().unwrap());
    s.save_quick_restore(true).unwrap();
    let reopened = Store::isolated(s.root.clone());
    assert!(reopened.quick_restore().unwrap());
    reopened.save_quick_restore(false).unwrap();
    assert!(!s.quick_restore().unwrap());
    assert!(s.preview().unwrap());
    assert_eq!(fs::read(s.root.join("preview.json")).unwrap(), preview);
    assert_eq!(fs::read(s.primary()).unwrap(), settings);
    assert_eq!(fs::read(s.previous()).unwrap(), backup);
    assert_eq!(s.load().unwrap().0, personalized());
    // A build that only knows the main settings can still read and
    // resave its old position without resetting the separate opt-in.
    s.save_quick_restore(true).unwrap();
    let mut prefs = s.load().unwrap().0;
    prefs.dark = !prefs.dark;
    s.save(&prefs).unwrap();
    s.save_preview(false).unwrap();
    assert!(reopened.quick_restore().unwrap());
    assert_eq!(reopened.load().unwrap().0.position, personalized().position);
}

#[test]
fn missing_or_damaged_quick_restore_never_inherits_an_enabled_backup() {
    let sandbox = Sandbox::new();
    let s = &sandbox.0;
    let path = s.root.join("quick-restore.json");
    let backup = s.root.join("quick-restore.backup.json");
    s.save_quick_restore(true).unwrap();
    s.save_quick_restore(false).unwrap();
    assert_eq!(fs::read(&backup).unwrap(), bytes(true).unwrap());
    fs::remove_file(&path).unwrap();
    assert!(!s.quick_restore().unwrap());
    fs::write(&path, b"interrupted").unwrap();
    assert!(s.quick_restore().is_err());
    assert_eq!(fs::read(&path).unwrap(), b"interrupted");
    s.save_quick_restore(false).unwrap();
    assert!(!s.quick_restore().unwrap());
    assert_eq!(fs::read(&backup).unwrap(), bytes(true).unwrap());
    fs::write(&backup, b"damaged backup").unwrap();
    s.save_quick_restore(true).unwrap();
    assert_eq!(fs::read(&backup).unwrap(), bytes(false).unwrap());
    for damaged in [&b"interrupted"[..], b"damaged backup"] {
        assert!(s.root.read_dir().unwrap().flatten().any(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("quick-restore.damaged-")
                && fs::read(entry.path()).unwrap() == damaged
        }));
    }
    // Explicitly rolling back to the last good file restores its value.
    fs::copy(&backup, &path).unwrap();
    assert!(!s.quick_restore().unwrap());
}

#[test]
fn future_quick_restore_primary_or_backup_blocks_all_writes_to_the_pair() {
    let sandbox = Sandbox::new();
    let s = &sandbox.0;
    let path = s.root.join("quick-restore.json");
    let backup = s.root.join("quick-restore.backup.json");
    let future = br#"{"version":2,"data":{"new":true}}"#;
    let current = bytes(false).unwrap();
    for (primary, previous) in [(&future[..], current.as_slice()), (b"broken", &future[..])] {
        fs::write(&path, primary).unwrap();
        fs::write(&backup, previous).unwrap();
        assert!(s.quick_restore().is_err());
        assert_eq!(
            s.save_quick_restore(true).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        assert_eq!(fs::read(&path).unwrap(), primary);
        assert_eq!(fs::read(&backup).unwrap(), previous);
        assert_eq!(s.root.read_dir().unwrap().count(), 2);
    }
}

#[test]
fn damaged_anchors_restore_without_rewriting_rich_text() {
    let sandbox = Sandbox::new();
    let store = &sandbox.0;
    let body = br"{\rtf1\ansi keep}";
    store.save_note(body).unwrap();
    let marks = Marks {
        next: 2,
        anchors: vec![(0, 1, "p1".into())],
        pin: Some("p1".into()),
        label: "keep".into(),
        ..Default::default()
    };
    store.save_marks(&marks).unwrap();
    store.save_marks(&Marks::default()).unwrap();
    let path = store.root.join("note-marks.json");
    fs::write(&path, b"{").unwrap();
    assert_eq!(store.load_marks().unwrap().0, marks);
    let newer = br#"{"version":2,"data":{}}"#;
    fs::write(&path, newer).unwrap();
    assert!(store.load_marks().is_err());
    assert!(store.save_marks(&marks).is_err());
    assert_eq!(fs::read(path).unwrap(), newer);
    assert_eq!(store.load_note().unwrap().0, body);
}

#[test]
fn interaction_settings_round_trip_and_recover_without_changing_panel() {
    let sandbox = Sandbox::new();
    let store = &sandbox.0;
    let mut first = Interaction::default();
    assert_eq!(
        store.load_interaction().unwrap(),
        (first.clone(), String::new())
    );
    store.save_panel(&Panel::default()).unwrap();
    let panel = fs::read(store.root.join("panel.json")).unwrap();
    first.keys[0] = "F8".into();
    first.hotkey = Some("Ctrl+Alt+J".into());
    first.search_hints = false;
    first.compact_files = true;
    assert!(first.show_paths);
    first.show_paths = false;
    let old: Interaction = serde_json::from_str(r#"{"show_paths":false}"#).unwrap();
    assert!(!old.compact_files && !old.show_paths);
    assert!(old.show_dock && old.show_menu_bar);
    first.show_dock = false;
    first.show_menu_bar = false;
    first.frost = false;
    store.save_interaction(&first).unwrap();
    assert_eq!(
        Store::isolated(store.root.clone())
            .load_interaction()
            .unwrap()
            .0,
        first
    );
    store.save_interaction(&Interaction::default()).unwrap();
    fs::write(store.root.join("interaction.json"), b"{").unwrap();
    let (restored, warning) = store.load_interaction().unwrap();
    assert_eq!(restored, first);
    assert!(!warning.is_empty());
    assert_eq!(fs::read(store.root.join("panel.json")).unwrap(), panel);
}

#[test]
fn panel_and_note_are_independent_of_each_other_and_old_preferences() {
    let sandbox = Sandbox::new();
    let store = &sandbox.0;
    assert_eq!(
        store.load_panel().unwrap(),
        (Panel::default(), String::new())
    );
    assert_eq!(store.load_note().unwrap(), (vec![], String::new()));
    assert_eq!(fs::read_dir(&store.root).unwrap().count(), 0);
    store.save(&personalized()).unwrap();
    let old = fs::read(store.primary()).unwrap();

    let first = Panel {
        engine: Engine::Baidu,
        status: true,
        ..Default::default()
    };
    store.save_panel(&first).unwrap();
    let second = Panel {
        apps: false,
        files: false,
        translation: false,
        chat: false,
        note: true,
        status: false,
        bottom: true,
        engine: Engine::DuckDuckGo,
    };
    store.save_panel(&second).unwrap();
    let mac = b"{\\rtf1\\ansi{\\b bold}\\u26143? \\{star\\} \\\\}\n";
    let win = b"{\\rtf1\\ansi\\uc1\\u31508?\\par\r\n}\0";
    store.save_note(mac).unwrap();
    store.save_note(win).unwrap();
    store.save_panel(&second).unwrap();
    store.save_note(win).unwrap();

    let opened = Store::isolated(store.root.clone());
    assert_eq!(opened.load_panel().unwrap(), (second, String::new()));
    assert_eq!(opened.load_note().unwrap(), (win.to_vec(), String::new()));
    assert_eq!(
        fs::read(store.root.join("panel.backup.json")).unwrap(),
        bytes(first).unwrap()
    );
    assert_eq!(fs::read(store.root.join("note.backup.rtf")).unwrap(), mac);
    assert_eq!(fs::read(store.primary()).unwrap(), old);
    assert_eq!(fs::read(store.previous()).unwrap(), old);
}

#[test]
fn panel_rejects_inconsistent_controls_and_keeps_unknown_versions() {
    let sandbox = Sandbox::new();
    let store = &sandbox.0;
    let mut panel = Panel::default();
    assert!(panel.apps && panel.files && panel.translation && panel.chat && panel.note);
    assert!(!panel.bottom && panel.status);
    // Layout files from before split mode had no status field.
    let legacy: Panel = serde_json::from_str(r#"{"bottom":true}"#).unwrap();
    assert!(legacy.bottom && !legacy.status);
    assert_eq!(panel.engine, Engine::Google);
    panel.bottom = true;
    panel.status = true;
    assert!(store.save_panel(&panel).is_err());
    panel.status = false;
    panel.apps = false;
    panel.files = false;
    panel.translation = false;
    panel.chat = false;
    panel.note = false;
    assert!(store.save_panel(&panel).is_err());
    assert_eq!(fs::read_dir(&store.root).unwrap().count(), 0);

    let path = store.root.join("panel.json");
    let backup = store.root.join("panel.backup.json");
    let good = bytes(Panel::default()).unwrap();
    let future = br#"{"version":2,"data":"future"}"#;
    for (a, b) in [
        (future.as_slice(), good.as_slice()),
        (good.as_slice(), future.as_slice()),
    ] {
        fs::write(&path, a).unwrap();
        fs::write(&backup, b).unwrap();
        assert_eq!(store.load_panel().is_err(), a == future);
        let changed = Panel {
            engine: Engine::Bing,
            ..Default::default()
        };
        assert_eq!(
            store.save_panel(&changed).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        assert_eq!(fs::read(&path).unwrap(), a);
        assert_eq!(fs::read(&backup).unwrap(), b);
    }
}

#[test]
fn corrupt_primary_is_kept_until_a_verified_replacement_is_saved() {
    let sandbox = Sandbox::new();
    let store = &sandbox.0;
    let note = br"{\rtf1 old}";
    let panel = Panel {
        bottom: true,
        status: false,
        ..Default::default()
    };
    let path = store.root.join("note.rtf");
    let backup = store.root.join("note.backup.rtf");
    let panel_path = store.root.join("panel.json");
    let broken = br"{\rtf1 {truncated}";
    let corrupted_panel = br#"{"version":1,"data":{"status":true,"bottom":true}}"#;
    store.save_note(note).unwrap();
    store.save_panel(&panel).unwrap();
    fs::write(&path, broken).unwrap();
    fs::write(&panel_path, corrupted_panel).unwrap();
    let (restored, warning) = store.load_note().unwrap();
    assert!(!warning.is_empty());
    assert_eq!(restored, note);
    let (restored, warning) = store.load_panel().unwrap();
    assert!(!warning.is_empty());
    assert_eq!(restored, panel);
    assert_eq!(fs::read(&path).unwrap(), broken);
    assert_eq!(fs::read(&panel_path).unwrap(), corrupted_panel);
    store.save_note(br"{\rtf1 new}").unwrap();
    store.save_panel(&Panel::default()).unwrap();
    assert_eq!(fs::read(&backup).unwrap(), note);
    for (prefix, bytes) in [
        ("panel.damaged-", corrupted_panel.as_slice()),
        ("note.damaged-", broken.as_slice()),
    ] {
        let file = fs::read_dir(&store.root)
            .unwrap()
            .flatten()
            .find(|f| f.file_name().to_string_lossy().starts_with(prefix))
            .unwrap();
        assert_eq!(fs::read(file.path()).unwrap(), bytes);
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        }
    }
    fs::remove_file(&path).unwrap();
    assert_eq!(store.load_note().unwrap().0, note);
    fs::write(&backup, broken).unwrap();
    assert!(store.load_note().is_err());
    assert!(store.save_note(note).is_err());
    assert!(!path.exists());
    assert_eq!(fs::read(&backup).unwrap(), broken);
}

#[test]
fn malformed_or_oversize_notes_cannot_replace_good_data() {
    let sandbox = Sandbox::new();
    let store = &sandbox.0;
    let path = store.root.join("note.rtf");
    let backup = store.root.join("note.backup.rtf");
    let good = br"{\rtf1 hello}";
    store.save_note(good).unwrap();
    for bad in [
        b"".as_slice(),
        b"plain",
        b"{\\rtf1 missing",
        br"{\rtf1 \}",
        br"{\rtf1 }}",
        br"{\rtf1 {\object data}}",
        br"{\rtf1 {\field data}}",
        br"{\rtf2 future}",
    ] {
        assert!(store.save_note(bad).is_err());
    }
    let mut huge = br"{\rtf1 ".to_vec();
    huge.resize(16 << 20, b'x');
    huge.push(b'}');
    assert!(store.save_note(&huge).is_err());
    assert_eq!(fs::read(&path).unwrap(), good);
    assert_eq!(fs::read(&backup).unwrap(), good);
    fs::write(&backup, br"{\rtf2 future}").unwrap();
    assert_eq!(
        store.save_note(br"{\rtf1 new}").unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
    assert_eq!(fs::read(&path).unwrap(), good);
    fs::write(&path, &huge).unwrap();
    assert!(store.load_note().is_err());
    assert!(store.save_note(good).is_err());
    assert_eq!(fs::metadata(path).unwrap().len(), huge.len() as u64);
}

#[test]
fn linked_note_and_panel_paths_are_not_read_or_replaced() {
    let sandbox = Sandbox::new();
    let store = &sandbox.0;
    let target = store.root.join("unrelated");
    fs::write(&target, br"{\rtf1 private}").unwrap();
    #[cfg(target_os = "macos")]
    std::os::unix::fs::symlink(&target, store.root.join("note.rtf")).unwrap();
    #[cfg(windows)]
    fs::hard_link(&target, store.root.join("note.rtf")).unwrap();
    assert!(store.load_note().is_err());
    assert!(store.save_note(br"{\rtf1 replacement}").is_err());
    #[cfg(target_os = "macos")]
    assert!(store.root.join("note.rtf").is_symlink());
    assert_eq!(fs::read(&target).unwrap(), br"{\rtf1 private}");
    let prefs = store.root.join("unrelated.json");
    fs::write(&prefs, bytes(Panel::default()).unwrap()).unwrap();
    fs::hard_link(&prefs, store.root.join("panel.backup.json")).unwrap();
    assert!(store.load_panel().is_err());
    assert!(store.save_panel(&Panel::default()).is_err());
    assert!(!store.root.join("panel.json").exists());
}
