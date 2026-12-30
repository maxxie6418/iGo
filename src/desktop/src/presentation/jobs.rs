//! UI ownership stays on the event loop. The directory is published atomically.
//! Shell execution never waits behind initial enumeration or a settings backup.
use crate::{
    App,
    platform::apps,
    storage::{Panel, Preferences, Store},
};
use igo_core::{AppEntry, Catalog};
use slint::ComponentHandle;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AppAction {
    Open,
    Launch,
    Locate,
}

pub(super) enum Event {
    Initial(Catalog),
    Release(super::update::Message),
    Language(super::language::Update),
    Files(crate::files::Update),
    FileAction(Result<(), String>),
    OpenFolder(String, Result<(), String>),
    Directory(Result<Catalog, String>),
    Completed {
        entry: AppEntry,
        locate: bool,
        result: Result<(), String>,
    },
    Warning(String),
    Saved {
        revision: u64,
        success: bool,
        document: Document,
    },
}
#[derive(Clone)]
struct Post {
    ui: slint::Weak<App>,
    tx: Sender<Event>,
    scheduled: Arc<AtomicBool>,
}
impl Post {
    fn send(&self, event: Event) {
        if self.tx.send(event).is_ok() {
            self.wake();
        }
    }
    fn wake(&self) {
        if self.scheduled.swap(true, Ordering::AcqRel) {
            return;
        }
        let scheduled = self.scheduled.clone();
        // Clear before draining so a concurrent producer can wake the next turn.
        if self
            .ui
            .upgrade_in_event_loop(move |ui| {
                scheduled.store(false, Ordering::Release);
                ui.invoke_command("receive".into());
            })
            .is_err()
        {
            self.scheduled.store(false, Ordering::Release);
        }
    }
}
fn app_catalog(entries: Vec<AppEntry>, _usage: &igo_core::Usage) -> Catalog {
    #[cfg(windows)]
    {
        apps::catalog(entries, _usage)
    }
    #[cfg(not(windows))]
    Catalog::new(entries)
}

// An incomplete directory can populate an empty first run. It must never
// replace the last complete cache or the active directory during a refresh.
fn finish_discovery(
    scan: apps::Discovery,
    usage: &igo_core::Usage,
    first_run: bool,
    store: &Store,
    post: impl Fn(Event),
) -> Result<Catalog, String> {
    if !scan.complete {
        if first_run {
            post(Event::Initial(app_catalog(scan.entries, usage)));
        }
        return Err("部分应用来源无法读取，请稍后刷新".into());
    }
    if store.snapshot(&scan.entries).is_err() {
        post(Event::Warning("应用目录未能缓存，下次将重新扫描".into()));
    }
    Ok(app_catalog(scan.entries, usage))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Document {
    Settings,
    Preview,
    QuickRestore,
    Panel,
    Reminders,
    Folders,
    Marks,
    Interaction,
    Note,
}
impl Document {
    pub(super) const COUNT: usize = Self::Note as usize + 1;
}

pub(super) enum Change {
    Settings(Box<Preferences>),
    Preview(bool),
    QuickRestore(bool),
    Panel(Panel),
    Reminders(Vec<crate::storage::Reminder>),
    Folders(Box<crate::storage::FolderBook>),
    Marks(Box<crate::storage::Marks>),
    Interaction(Box<crate::storage::Interaction>),
    Note(Vec<u8>),
}
impl Change {
    pub(super) fn document(&self) -> Document {
        match self {
            Self::Settings(_) => Document::Settings,
            Self::Preview(_) => Document::Preview,
            Self::QuickRestore(_) => Document::QuickRestore,
            Self::Panel(_) => Document::Panel,
            Self::Reminders(_) => Document::Reminders,
            Self::Folders(_) => Document::Folders,
            Self::Marks(_) => Document::Marks,
            Self::Interaction(_) => Document::Interaction,
            Self::Note(_) => Document::Note,
        }
    }
    fn save(self, store: &Store) -> std::io::Result<()> {
        match self {
            Self::Settings(prefs) => store.save(&prefs),
            Self::Preview(enabled) => store.save_preview(enabled),
            Self::QuickRestore(enabled) => store.save_quick_restore(enabled),
            Self::Panel(panel) => store.save_panel(&panel),
            Self::Reminders(values) => store.save_reminders(&values),
            Self::Folders(value) => store.save_folders(&value),
            Self::Marks(value) => store.save_marks(&value),
            Self::Interaction(value) => store.save_interaction(&value),
            Self::Note(bytes) => store.save_note(&bytes),
        }
    }
}
struct Write {
    revision: u64,
    change: Change,
}
pub(super) struct Jobs {
    #[cfg(test)]
    pub simulate_updates: bool,
    store: Store,
    notify: Post,
    pub events: Receiver<Event>,
    save: Option<Sender<Write>>,
    writer: Option<JoinHandle<()>>,
    action: Option<JoinHandle<()>>,
}
impl Jobs {
    pub fn new(ui: &App, store: Store) -> Self {
        let (tx, events) = mpsc::channel();
        let notify = Post {
            ui: ui.as_weak(),
            tx,
            scheduled: Arc::default(),
        };
        // Save only after a real change. Drain the writer on shutdown.
        Self {
            #[cfg(test)]
            simulate_updates: false,
            store,
            notify,
            events,
            save: None,
            writer: None,
            action: None,
        }
    }
    pub fn continue_receiving(&self) {
        self.notify.wake();
    }
    pub fn language(&self) -> impl FnMut(super::language::Update) + Send + 'static {
        let notify = self.notify.clone();
        super::language::batch_updates(move |update| notify.send(Event::Language(update)))
    }
    pub fn update(&self, task: impl FnOnce(&dyn Fn(super::update::Message)) + Send + 'static) {
        #[cfg(test)]
        if self.simulate_updates {
            return;
        }
        let notify = self.notify.clone();
        thread::spawn(move || task(&|message| notify.send(Event::Release(message))));
    }
    pub fn save(&mut self, revision: u64, change: Change) {
        if self.save.is_none() {
            let (tx, rx) = mpsc::channel::<Write>();
            let store = self.store.clone();
            let notify = self.notify.clone();
            self.writer = Some(thread::spawn(move || {
                while let Ok(job) = rx.recv() {
                    notify.send(Event::Saved {
                        revision: job.revision,
                        document: job.change.document(),
                        success: job.change.save(&store).is_ok(),
                    });
                }
            }));
            self.save = Some(tx);
        }
        if let Err(failed) = self.save.as_ref().unwrap().send(Write { revision, change }) {
            self.save.take();
            self.writer.take();
            self.notify.send(Event::Saved {
                revision,
                success: false,
                document: failed.0.change.document(),
            });
        }
    }
    pub fn refresh(&self, initial: bool, usage: igo_core::Usage) {
        let store = self.store.clone();
        let notify = self.notify.clone();
        thread::spawn(move || {
            let cached = initial
                .then(|| store.cached())
                .flatten()
                .filter(|a| !a.is_empty());
            let need_menu = initial && cached.is_none();
            if let Some(saved) = cached {
                notify.send(Event::Initial(app_catalog(saved, &usage)));
            }
            // First run can already answer shortcuts while AppsFolder enumerates.
            // A complete cache (or a manual refresh) must never shrink to this subset.
            let result = apps::discover_progress(|shortcuts| {
                if need_menu {
                    notify.send(Event::Initial(app_catalog(shortcuts.to_vec(), &usage)));
                }
            })
            .and_then(|scan| {
                finish_discovery(scan, &usage, need_menu, &store, |event| notify.send(event))
            });
            notify.send(Event::Directory(result));
        });
    }
    pub fn index_service(
        &self,
        roots: crate::storage::FilePreferences,
    ) -> Box<dyn crate::files::IndexService> {
        let notify = self.notify.clone();
        Box::new(crate::files::Worker::new(
            self.store.file_cache(),
            roots,
            move |view| notify.send(Event::Files(view)),
        ))
    }
    pub fn open_folder(&mut self, id: String, path: std::path::PathBuf, locate: bool) {
        let notify = self.notify.clone();
        self.action = Some(thread::spawn(move || {
            let result = crate::platform::folders::open(&path, locate);
            notify.send(Event::OpenFolder(id, result));
        }));
    }
    pub fn file_action(
        &mut self,
        roots: Vec<std::path::PathBuf>,
        hit: igo_core::files::Hit,
        locate: bool,
        identity: crate::platform::files::Identity,
    ) {
        let notify = self.notify.clone();
        self.action = Some(thread::spawn(move || {
            let result = crate::platform::files::open_checked(
                &roots, &hit.path, hit.is_dir, locate, identity,
            );
            notify.send(Event::FileAction(result));
        }));
    }
    pub fn execute(&mut self, entry: AppEntry, action: AppAction) {
        let locate = action == AppAction::Locate;
        let notify = self.notify.clone();
        self.action = Some(thread::spawn(move || {
            let result = if locate {
                apps::locate(&entry)
            } else {
                apps::launch(&entry, action == AppAction::Launch)
            };
            notify.send(Event::Completed {
                entry,
                locate,
                result,
            });
        }));
    }
    pub fn wait_action(&mut self) {
        if let Some(worker) = self.action.take() {
            let _ = worker.join();
        }
    }
    pub fn finish(&mut self) {
        self.save.take();
        if let Some(worker) = self.writer.take() {
            let _ = worker.join();
        }
    }
}

#[test]
fn partial_discovery_populates_only_an_empty_first_run_and_preserves_the_snapshot() {
    use std::{
        cell::Cell,
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root =
        crate::storage::test_base().join(format!("igo-partial-{}-{nonce}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let store = Store::isolated(root.clone());
    let item = |s: &str| AppEntry {
        id: format!("shortcut:test:{s}.lnk"),
        name: s.into(),
        source: format!(r"C:\Sample\{s}.lnk"),
        kind: igo_core::AppKind::Shortcut,
    };
    let partial = || apps::Discovery {
        entries: vec![item("A")],
        complete: false,
    };
    let initial = Cell::new(false);
    assert!(
        finish_discovery(partial(), &Default::default(), true, &store, |event| {
            let Event::Initial(apps) = event else {
                panic!("unexpected event")
            };
            assert_eq!(apps.entries(), &[item("A")]);
            initial.set(true);
        })
        .is_err()
    );
    assert!(initial.get());
    assert!(store.cached().is_none());
    let all = vec![item("A"), item("B")];
    store.snapshot(&all).unwrap();
    assert!(
        finish_discovery(partial(), &Default::default(), false, &store, |_| panic!(
            "replaced existing entries"
        ))
        .is_err()
    );
    assert_eq!(store.cached().unwrap(), all);
    assert_eq!(root.parent(), Some(crate::storage::test_base().as_path()));
    assert!(
        root.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("igo-partial-")
    );
    fs::remove_dir_all(root).unwrap();
}
