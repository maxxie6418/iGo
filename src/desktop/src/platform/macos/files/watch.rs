//! File-level FSEvents. Keep exact old and new item paths, even if the item
//! no longer exists. The worker verifies the root before using the batch.
use super::{
    scope::{self, Identity, NoDownload, UNAVAILABLE},
    shell,
};
use objc2_foundation::{NSArray, NSString};
use std::{
    collections::BTreeSet,
    ffi::{CStr, c_char, c_void},
    path::{Path, PathBuf},
    ptr::{NonNull, null},
    sync::{Arc, Mutex},
};

type Ptr = *mut c_void;
type Callback = unsafe extern "C" fn(Ptr, Ptr, usize, Ptr, *const u32, *const u64);

#[repr(C)]
struct Context {
    version: isize,
    info: Ptr,
    retain: unsafe extern "C" fn(*const c_void) -> *const c_void,
    release: unsafe extern "C" fn(*const c_void),
    description: Option<unsafe extern "C" fn(*const c_void) -> *const c_void>,
}

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn FSEventStreamCreate(
        allocator: *const c_void,
        callback: Callback,
        context: *mut Context,
        paths: *const c_void,
        since: u64,
        latency: f64,
        flags: u32,
    ) -> Ptr;
    fn FSEventsCopyUUIDForDevice(device: i32) -> Ptr;
    fn FSEventsGetLastEventIdForDeviceBeforeTime(device: i32, time: f64) -> u64;
    fn FSEventStreamCreateRelativeToDevice(
        allocator: *const c_void,
        callback: Callback,
        context: *mut Context,
        device: i32,
        paths: *const c_void,
        since: u64,
        latency: f64,
        flags: u32,
    ) -> Ptr;
    fn FSEventStreamSetDispatchQueue(stream: Ptr, queue: Ptr);
    fn FSEventStreamStart(stream: Ptr) -> u8;
    fn FSEventStreamStop(stream: Ptr);
    fn FSEventStreamInvalidate(stream: Ptr);
    fn FSEventStreamRelease(stream: Ptr);
    fn dispatch_get_global_queue(priority: isize, flags: usize) -> Ptr;
}

const MAX_ITEMS: usize = 8192;
// CoreServices/FSEvents.h. These include MustScanSubDirs, dropped events,
// wrapped IDs, root changes and mounts. HistoryDone is not an item event.
const RESCAN: u32 = 0xef;
const HISTORY_DONE: u32 = 0x10;
const ITEM_TYPE: u32 = 0x0007_0000;

#[derive(Default)]
struct Pending {
    full: bool,
    items: BTreeSet<PathBuf>,
    bytes: usize,
}

impl Pending {
    fn rescan(&mut self) {
        self.full = true;
        self.items.clear();
    }

    fn add(&mut self, path: &Path, flags: u32, private: &[PathBuf], roots: &[(PathBuf, Identity)]) {
        if self.full || flags == HISTORY_DONE {
            return;
        }
        if flags & RESCAN != 0 || !path.is_absolute() {
            self.rescan();
            return;
        }
        if scope::excluded(path, private) {
            return;
        }
        if flags & ITEM_TYPE == 0
            || path
                .components()
                .any(|p| p == std::path::Component::ParentDir)
        {
            self.rescan();
            return;
        }
        // FSEvents may report the two sides of a rename in different batches.
        // Never pair by position or discard the old path because it disappeared.
        match visible_item(path, roots) {
            Ok(Some(item)) if self.items.insert(item.to_owned()) => {
                self.bytes += item.as_os_str().len();
                if self.items.len() > MAX_ITEMS || self.bytes > 4 * 1024 * 1024 {
                    self.rescan();
                }
            }
            Ok(_) => (),
            Err(()) => self.rescan(),
        }
    }

    fn take(&mut self) -> Option<Vec<PathBuf>> {
        self.bytes = 0;
        if std::mem::take(&mut self.full) {
            Some(vec![])
        } else if self.items.is_empty() {
            None
        } else {
            Some(std::mem::take(&mut self.items).into_iter().collect())
        }
    }
}

struct History {
    mount: PathBuf,
    ready: std::sync::mpsc::SyncSender<()>,
}
struct Events {
    history: Option<History>,
    wake: crate::files::Wake,
    pending: Mutex<Pending>,
    private: Vec<PathBuf>,
    roots: Vec<(PathBuf, Identity)>,
}

// Package names are indexed but their contents are not. Filter before
// queueing, so activity inside a large package cannot fill the queue.
fn visible_item<'a>(path: &'a Path, roots: &[(PathBuf, Identity)]) -> Result<Option<&'a Path>, ()> {
    let matching_root = |dir: &Path| {
        roots
            .iter()
            .filter(|(root, _)| dir.starts_with(root))
            .max_by_key(|(root, _)| root.as_os_str().len())
    };
    let (item, root) = if let Some((root, _)) = matching_root(path) {
        (path, root)
    } else {
        let visible = scope::visible_path(path);
        let (root, _) = matching_root(visible).ok_or(())?;
        (visible, root)
    };
    if item == root {
        return Err(());
    }
    if item.starts_with("/System/Volumes") && !root.starts_with("/System/Volumes") {
        return Ok(None);
    }
    for part in item.ancestors().take_while(|p| *p != root.as_path()) {
        let name = part.file_name().and_then(|s| s.to_str()).ok_or(())?;
        if name.starts_with('.')
            || name.chars().any(char::is_control)
            || (part != item && shell::bundle(part))
        {
            return Ok(None);
        }
    }
    Ok(Some(item))
}

unsafe extern "C" fn retain(info: *const c_void) -> *const c_void {
    // SAFETY: the caller holds the original Arc during stream creation.
    unsafe { Arc::increment_strong_count(info.cast::<Events>()) };
    info
}

unsafe extern "C" fn release(info: *const c_void) {
    // SAFETY: releases the matching stream-owned retain, after its callbacks.
    unsafe { Arc::decrement_strong_count(info.cast::<Events>()) };
}

unsafe extern "C" fn signal(
    _: Ptr,
    info: Ptr,
    n: usize,
    paths: Ptr,
    flags: *const u32,
    _: *const u64,
) {
    // SAFETY: FSEvents retains the context while delivering this callback.
    let events = unsafe { &*info.cast::<Events>() };
    let mut pending = events.pending.lock().unwrap_or_else(|e| e.into_inner());
    events.wake.notify();
    if paths.is_null() || flags.is_null() {
        pending.rescan();
        return;
    }
    for i in 0..n {
        // SAFETY: without UseCFTypes the callback gets n NUL-terminated C
        // strings and n UInt32 flags. No borrowed pointer leaves the callback.
        let (item, flags) = unsafe { (*paths.cast::<*const c_char>().add(i), *flags.add(i)) };
        if let Some(history) = &events.history
            && flags & HISTORY_DONE != 0
        {
            if flags & RESCAN != 0 {
                pending.rescan();
            }
            let _ = history.ready.try_send(());
            continue;
        }
        if pending.full {
            continue;
        }
        if item.is_null() {
            pending.rescan();
            break;
        }
        // SAFETY: the string is valid for the duration of this callback.
        match unsafe { CStr::from_ptr(item) }.to_str() {
            Ok(path) => {
                if let Some(history) = &events.history {
                    let path = history.mount.join(path.trim_start_matches('/'));
                    pending.add(
                        scope::visible_path(&path),
                        flags,
                        &events.private,
                        &events.roots,
                    );
                } else {
                    pending.add(Path::new(path), flags, &events.private, &events.roots)
                }
            }
            Err(_) => pending.rescan(),
        }
    }
}

use crate::files::Cursor;

fn device_info(root: &Path) -> Option<(i32, PathBuf, Cursor, Identity)> {
    let _guard = NoDownload::enter()?;
    let (_, file) = scope::open(root, true)?;
    let id = Identity::read(&file)?;
    let device = i32::try_from(id.device).ok()?;
    let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
    use std::os::fd::AsRawFd;
    // SAFETY: the descriptor stays open, the retained UUID is released once.
    unsafe {
        if libc::fstatfs(file.as_raw_fd(), stat.as_mut_ptr()) != 0 {
            return None;
        }
        let stat = stat.assume_init();
        let mount = PathBuf::from(CStr::from_ptr(stat.f_mntonname.as_ptr()).to_str().ok()?);
        let uuid = NonNull::new(FSEventsCopyUUIDForDevice(device))?;
        let bytes = CFUUIDGetUUIDBytes(uuid.as_ptr());
        core_foundation::base::CFRelease(uuid.as_ptr());
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs_f64()
            - 2.0;
        let next = FSEventsGetLastEventIdForDeviceBeforeTime(device, time);
        if next == 0 || next == u64::MAX {
            return None;
        }
        Some((
            device,
            mount,
            Cursor {
                device: format!("{:02x?}", bytes.raw),
                journal: 1,
                next,
            },
            id,
        ))
    }
}
#[repr(C)]
struct UuidBytes {
    raw: [u8; 16],
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFUUIDGetUUIDBytes(uuid: Ptr) -> UuidBytes;
}

pub(crate) fn checkpoint(root: &Path) -> Option<Cursor> {
    Some(device_info(root)?.2)
}

pub(crate) fn replay(
    root: &Path,
    old: &Cursor,
    until: &Cursor,
    _excluded: &[PathBuf],
) -> Option<Vec<PathBuf>> {
    let (dev, mount, current, id) = device_info(root)?;
    if !old.continues(until) || !until.continues(&current) {
        return None;
    }
    let visible = scope::visible_path(&mount);
    let relative = root.strip_prefix(visible).ok()?;
    let name = Path::new("/").join(relative);
    let paths = NSArray::from_retained_slice(&[NSString::from_str(name.to_str()?)]);
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let events = Arc::new(Events {
        pending: Mutex::default(),
        private: crate::storage::private_dirs(),
        roots: vec![(root.to_owned(), id)],
        wake: Default::default(),
        history: Some(History { mount, ready: tx }),
    });
    let info = Arc::into_raw(events.clone());
    let mut context = Context {
        version: 0,
        info: info.cast_mut().cast(),
        retain,
        release,
        description: None,
    };
    // SAFETY: the same retained event context and stream lifetime as the live
    // observer. It was started before restore and overlaps this replay.
    let watcher = unsafe {
        let stream = NonNull::new(FSEventStreamCreateRelativeToDevice(
            null(),
            signal,
            &mut context,
            dev,
            std::ptr::from_ref(&*paths).cast(),
            old.next,
            0.05,
            0x12,
        ));
        drop(Arc::from_raw(info));
        let stream = stream?;
        FSEventStreamSetDispatchQueue(stream.as_ptr(), dispatch_get_global_queue(0, 0));
        if FSEventStreamStart(stream.as_ptr()) == 0 {
            FSEventStreamInvalidate(stream.as_ptr());
            FSEventStreamRelease(stream.as_ptr());
            return None;
        }
        Watcher {
            stream,
            events,
            active: true,
        }
    };
    rx.recv_timeout(std::time::Duration::from_secs(5)).ok()?;
    if !watcher.current() || !until.continues(&checkpoint(root)?) {
        return None;
    }
    let mut pending = watcher.events.pending.lock().ok()?;
    if pending.full {
        return None;
    }
    Some(pending.take().unwrap_or_default())
}

pub struct Watcher {
    stream: NonNull<c_void>,
    events: Arc<Events>,
    active: bool,
}

impl Watcher {
    #[cfg(test)]
    pub fn new(roots: &[PathBuf]) -> Result<Self, String> {
        Self::listening(roots, Default::default())
    }

    pub fn listening(roots: &[PathBuf], wake: crate::files::Wake) -> Result<Self, String> {
        let _policy = NoDownload::enter().ok_or(UNAVAILABLE)?;
        let mut verified = Vec::new();
        let mut names = Vec::new();
        for path in roots {
            let real = scope::normalize(path)?;
            let (_, file) = scope::open(&real, true).ok_or(UNAVAILABLE)?;
            names.push(NSString::from_str(real.to_str().ok_or(UNAVAILABLE)?));
            verified.push((real, Identity::read(&file).ok_or(UNAVAILABLE)?));
        }
        if names.is_empty() {
            return Err(UNAVAILABLE.into());
        }
        let paths = NSArray::from_retained_slice(&names);
        let events = Arc::new(Events {
            history: None,
            wake,
            pending: Mutex::default(),
            private: crate::storage::private_dirs(),
            roots: verified,
        });
        let info = Arc::into_raw(events.clone());
        let mut context = Context {
            version: 0,
            info: info.cast_mut().cast(),
            retain,
            release,
            description: None,
        };
        const WATCH_ROOT: u32 = 4;
        const NO_DEFER: u32 = 2;
        const FILE_EVENTS: u32 = 0x10;
        // SAFETY: NSArray<NSString> bridges to CFArrayRef. The stream copies
        // the context and retains its data. All lifecycle calls stay on the
        // creating file worker, never on the delivery queue.
        unsafe {
            let stream = NonNull::new(FSEventStreamCreate(
                null(),
                signal,
                &mut context,
                std::ptr::from_ref(&*paths).cast(),
                u64::MAX,
                0.1,
                WATCH_ROOT | NO_DEFER | FILE_EVENTS,
            ));
            // Balance into_raw even if creation failed. A live stream now
            // holds its own retain independently of the worker's Arc.
            drop(Arc::from_raw(info));
            let stream = stream.ok_or("无法监听目录变化")?;
            FSEventStreamSetDispatchQueue(stream.as_ptr(), dispatch_get_global_queue(0, 0));
            if FSEventStreamStart(stream.as_ptr()) == 0 {
                FSEventStreamInvalidate(stream.as_ptr());
                FSEventStreamRelease(stream.as_ptr());
                return Err("无法启动目录监听".into());
            }
            Ok(Self {
                stream,
                events,
                active: true,
            })
        }
    }

    pub fn active(&self) -> bool {
        self.active
    }

    pub fn current(&self) -> bool {
        let Some(_policy) = NoDownload::enter() else {
            return false;
        };
        self.active
            && self.events.roots.iter().all(|(path, id)| {
                scope::open(path, true)
                    .is_some_and(|(real, file)| real == *path && Identity::read(&file) == Some(*id))
            })
    }

    pub fn take_changes(&mut self) -> Option<Vec<PathBuf>> {
        let paths = self
            .events
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()?;
        if !self.current() {
            self.active = false;
            return Some(vec![]);
        }
        Some(paths)
    }

    #[cfg(test)]
    pub fn changed(&mut self) -> bool {
        self.take_changes().is_some()
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        // SAFETY: this guard owns exactly one successfully started stream.
        unsafe {
            FSEventStreamStop(self.stream.as_ptr());
            FSEventStreamInvalidate(self.stream.as_ptr());
            FSEventStreamRelease(self.stream.as_ptr());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RENAMED_FOLDER: u32 = 0x20000 | 0x800;
    const NEW_FILE: u32 = 0x10000 | 0x100;

    #[test]
    fn file_events_keep_packages_and_omit_their_contents_and_hidden_items() {
        let roots = [(PathBuf::from("/Users"), Identity::fixture(1))];
        let mut queue = Pending::default();
        for blocked in [
            "/Users/demo/.hidden",
            "/Users/demo/.git/objects",
            "/Users/demo/Package.app/Contents",
            "/Users/demo/Package.app/Contents/Resources/Info.plist",
        ] {
            queue.add(Path::new(blocked), NEW_FILE, &[], &roots);
        }
        assert_eq!(queue.take(), None);
        queue.add(
            Path::new("/Users/demo/Package.app"),
            RENAMED_FOLDER,
            &[],
            &roots,
        );
        queue.add(
            Path::new("/System/Volumes/Data/Users/demo/Docs/test.txt"),
            NEW_FILE,
            &[],
            &roots,
        );
        assert_eq!(
            queue.take(),
            Some(vec![
                PathBuf::from("/Users/demo/Docs/test.txt"),
                PathBuf::from("/Users/demo/Package.app")
            ]),
        );
        queue.add(Path::new("/Other"), NEW_FILE, &[], &roots);
        assert_eq!(queue.take(), Some(vec![]));
        queue.add(Path::new("/Users"), RENAMED_FOLDER, &[], &roots);
        assert_eq!(queue.take(), Some(vec![]));
        let system = [(PathBuf::from("/System"), Identity::fixture(1))];
        queue.add(
            Path::new("/System/Volumes/Data/Users/demo/Docs/test.txt"),
            NEW_FILE,
            &[],
            &system,
        );
        assert_eq!(queue.take(), None);
    }

    #[test]
    fn exact_changes_keep_both_rename_paths_and_omit_private_cache_writes() {
        let roots = [(PathBuf::from("/Users"), Identity::fixture(1))];
        let private = [PathBuf::from(
            "/Users/test/Library/Application Support/iGo/rewrite",
        )];
        let mut events = Pending::default();
        for prefix in ["", "/System/Volumes/Data"] {
            let file = format!(
                "{prefix}/Users/test/Library/Application Support/iGo/rewrite/cache/files.bin"
            );
            events.add(Path::new(&file), NEW_FILE, &private, &roots);
        }
        assert_eq!(events.take(), None);
        for path in [
            "/Users/test/src/临时",
            "/Users/test/dest/改名",
            "/Users/test/src/临时",
            "/Users/test/src/临时2",
        ] {
            events.add(Path::new(path), RENAMED_FOLDER, &private, &roots);
        }
        assert_eq!(
            events.take(),
            Some(vec![
                PathBuf::from("/Users/test/dest/改名"),
                PathBuf::from("/Users/test/src/临时"),
                PathBuf::from("/Users/test/src/临时2")
            ])
        );
        assert_eq!(events.take(), None);
    }

    #[test]
    fn coalescing_dropped_events_and_overflow_take_precedence_over_partial_updates() {
        let roots = [(PathBuf::from("/Users"), Identity::fixture(1))];
        let mut events = Pending::default();
        let file = Path::new("/Users/demo/some.txt");
        for flags in [1, 2, 4, 8, 32, 64, 128, 0] {
            events.add(file, NEW_FILE, &[], &roots);
            events.add(file, flags, &[], &roots);
            events.add(file, NEW_FILE, &[], &roots);
            assert_eq!(events.take(), Some(vec![]));
            assert_eq!(events.take(), None);
        }
        for i in 0..=MAX_ITEMS {
            events.add(
                Path::new(&format!("/Users/demo/name-{i}")),
                NEW_FILE,
                &[],
                &roots,
            );
        }
        assert_eq!(events.take(), Some(vec![]));
        assert_eq!(events.take(), None);
    }
}
