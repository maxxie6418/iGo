//! Keep draining Windows notifications even while the indexer is scanning.
//! A directory handle owns one outstanding read and a bounded set of changes.
use super::{Identity, scope, selected};
use std::{
    collections::BTreeSet,
    fs::File,
    mem::size_of_val,
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::{Arc, Mutex, mpsc},
    thread::{self, JoinHandle},
};
use windows_sys::Win32::{
    Foundation::{ERROR_IO_PENDING, ERROR_NOTIFY_ENUM_DIR, GetLastError, WAIT_OBJECT_0},
    Storage::FileSystem::*,
    System::{
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        Threading::{CreateEventW, INFINITE, ResetEvent, SetEvent, WaitForMultipleObjects},
    },
};

const WATCH_FAILED: &str = "无法监听目录变化";
const FILTER: u32 = FILE_NOTIFY_CHANGE_FILE_NAME
    | FILE_NOTIFY_CHANGE_DIR_NAME
    | FILE_NOTIFY_CHANGE_ATTRIBUTES
    | FILE_NOTIFY_CHANGE_SECURITY;

#[derive(Default)]
struct Changes {
    paths: BTreeSet<PathBuf>,
    bytes: usize,
    rescan: bool,
}

impl Changes {
    fn record(&mut self, bytes: &[u8], root: &Path, private: &[PathBuf]) {
        // Zero bytes means Windows discarded the queue. Also fall back if a
        // record is malformed or the indexer is falling too far behind.
        if !self.rescan && self.parse(bytes, root, private).is_none() {
            self.paths.clear();
            self.rescan = true;
        }
    }

    fn parse(&mut self, mut bytes: &[u8], root: &Path, private: &[PathBuf]) -> Option<()> {
        // FILE_NOTIFY_INFORMATION consists of three DWORDs followed by a
        // non-terminated UTF-16 path. Both sides of a rename are independent.
        loop {
            let header = bytes.get(..12)?;
            let next = u32::from_le_bytes(header[..4].try_into().ok()?) as usize;
            let action = u32::from_le_bytes(header[4..8].try_into().ok()?);
            let len = u32::from_le_bytes(header[8..].try_into().ok()?) as usize;
            if !(FILE_ACTION_ADDED..=FILE_ACTION_RENAMED_NEW_NAME).contains(&action)
                || !len.is_multiple_of(2)
            {
                return None;
            }
            let end = 12usize.checked_add(len)?;
            let units = bytes
                .get(12..end)?
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_le_bytes);
            let name = char::decode_utf16(units)
                .collect::<Result<String, _>>()
                .ok()?;
            if !name.split('\\').all(scope::valid_name) {
                return None;
            }
            // Preserve both spellings, including paths which no longer exist.
            // The indexer can now distinguish a moved subtree from a sibling.
            let path = root.join(name);
            if !scope::excluded(&path, private) && !self.paths.contains(&path) {
                self.bytes += path.as_os_str().len();
                if self.paths.len() >= 8192 || self.bytes > 4 * 1024 * 1024 {
                    return None;
                }
                self.paths.insert(path);
            }
            if next == 0 {
                return Some(());
            }
            if next < end || !next.is_multiple_of(4) {
                return None;
            }
            bytes = bytes.get(next..)?;
        }
    }
}

fn event() -> Result<OwnedHandle, String> {
    // SAFETY: create an unnamed manual-reset event, initially nonsignaled.
    let raw = unsafe { CreateEventW(null(), 1, 0, null()) };
    if raw.is_null() {
        return Err(WATCH_FAILED.into());
    }
    // SAFETY: this is the only owner of the newly created event.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

struct Listener {
    wake: crate::files::Wake,
    stop: OwnedHandle,
    changes: Mutex<Changes>,
}

impl Listener {
    fn listen(&self, file: File, root: &Path, ready: mpsc::SyncSender<()>) {
        let Ok(complete) = event() else { return };
        let handles = [self.stop.as_raw_handle(), complete.as_raw_handle()];
        let private = scope::private_dirs();
        let mut buffer = vec![0u32; 16 * 1024];
        let mut ready = Some(ready);
        loop {
            // SAFETY: only this thread uses the completion event.
            if unsafe { ResetEvent(handles[1]) } == 0 {
                return;
            }
            let mut request = OVERLAPPED {
                hEvent: handles[1],
                ..Default::default()
            };
            let io = &raw mut request;
            let file_handle = file.as_raw_handle();
            let capacity = size_of_val(buffer.as_slice());
            // SAFETY: DWORD-aligned storage, event and OVERLAPPED stay alive
            // and untouched until completion, including the cancellation path.
            let queued = unsafe {
                ReadDirectoryChangesW(
                    file_handle,
                    buffer.as_mut_ptr().cast(),
                    capacity as u32,
                    1,
                    FILTER,
                    null_mut(),
                    io,
                    None,
                ) != 0
                    || GetLastError() == ERROR_IO_PENDING
            };
            if !queued {
                return;
            }
            // No changes can be lost between Watcher::new and the initial scan.
            let disconnected = ready.take().is_some_and(|tx| tx.send(()).is_err());
            let mut size = 0;
            // SAFETY: both events are owned for the whole wait. Stop wins
            // when both are signaled. Cancellation alone is not completion.
            let ok = unsafe {
                if disconnected
                    || WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) != WAIT_OBJECT_0 + 1
                {
                    CancelIoEx(file_handle, io);
                    GetOverlappedResult(file_handle, io, &mut size, 1);
                    return;
                }
                GetOverlappedResult(file_handle, io, &mut size, 1) != 0
            };
            if !ok {
                // SAFETY: no other Win32 calls since GetOverlappedResult.
                if unsafe { GetLastError() } != ERROR_NOTIFY_ENUM_DIR {
                    return;
                }
                size = 0;
            }
            // SAFETY: the completed request wrote at most capacity bytes to
            // this initialized buffer. No read is pending while parsing it.
            let data =
                unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), capacity) };
            let mut batch = self.changes.lock().unwrap();
            batch.record(
                data.get(..size as usize).unwrap_or_default(),
                root,
                &private,
            );
            if batch.rescan || !batch.paths.is_empty() {
                self.wake.notify();
            }
        }
    }
}

struct Signal {
    path: PathBuf,
    identity: Identity,
    listener: Arc<Listener>,
    worker: Option<JoinHandle<()>>,
}

impl Signal {
    fn start(path: PathBuf, wake: crate::files::Wake) -> Result<Self, String> {
        // Pin the chain only for setup. The durable handle allows the user
        // to rename, delete or replace the watched directory.
        let guard = scope::lock(&path, true).ok_or(scope::UNAVAILABLE)?;
        let identity = guard
            .last()
            .and_then(Identity::read)
            .ok_or(scope::UNAVAILABLE)?;
        let file = File::options()
            .access_mode(FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(
                FILE_FLAG_BACKUP_SEMANTICS
                    | FILE_FLAG_OPEN_REPARSE_POINT
                    | FILE_FLAG_OPEN_NO_RECALL
                    | FILE_FLAG_OVERLAPPED,
            )
            .open(&path)
            .map_err(|_| WATCH_FAILED)?;
        if Identity::read(&file) != Some(identity) {
            return Err(scope::UNAVAILABLE.into());
        }
        let listener = Arc::new(Listener {
            wake,
            stop: event()?,
            changes: Mutex::default(),
        });
        let owner = listener.clone();
        let root = path.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("igo-file-watch".into())
            .spawn(move || owner.listen(file, &root, tx))
            .map_err(|_| WATCH_FAILED)?;
        let signal = Self {
            path,
            identity,
            listener,
            worker: Some(worker),
        };
        rx.recv().map_err(|_| WATCH_FAILED)?;
        Ok(signal)
    }
}

impl Drop for Signal {
    fn drop(&mut self) {
        // SAFETY: the listener retains the stop event until its thread exits.
        unsafe { SetEvent(self.listener.stop.as_raw_handle()) };
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub struct Watcher(Vec<Signal>);
impl Watcher {
    #[cfg(test)]
    pub fn new(roots: &[PathBuf]) -> Result<Self, String> {
        Self::listening(roots, Default::default())
    }

    pub fn listening(roots: &[PathBuf], wake: crate::files::Wake) -> Result<Self, String> {
        let (paths, skipped) = selected(roots, true);
        if skipped != 0 || paths.is_empty() {
            return Err(scope::UNAVAILABLE.into());
        }
        paths
            .into_iter()
            .map(|p| Signal::start(p, wake.clone()))
            .collect::<Result<_, _>>()
            .map(Self)
    }

    pub fn active(&self) -> bool {
        !self.0.is_empty()
    }

    pub fn current(&self) -> bool {
        self.0.iter().all(|signal| {
            let Some(guard) = scope::lock(&signal.path, true) else {
                return false;
            };
            guard.last().is_some_and(|file| {
                Identity::read(file) == Some(signal.identity)
                    && scope::final_path(file).as_ref() == Some(&signal.path)
            })
        })
    }

    // Return absolute item names, including deleted entries and both rename
    // paths. None means quiet. An empty vector requests full reconciliation.
    pub fn take_changes(&mut self) -> Option<Vec<PathBuf>> {
        let mut paths = Vec::new();
        for signal in &self.0 {
            if signal.worker.as_ref().is_none_or(JoinHandle::is_finished) {
                self.0.clear();
                return Some(Vec::new());
            }
            let changes = std::mem::take(&mut *signal.listener.changes.lock().unwrap());
            if changes.rescan {
                return Some(Vec::new());
            }
            paths.extend(changes.paths);
        }
        (!paths.is_empty()).then_some(paths)
    }

    #[cfg(test)]
    pub fn changed(&mut self) -> bool {
        self.take_changes().is_some()
    }
    #[cfg(test)]
    pub fn root_count(&self) -> usize {
        self.0.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(action: u32, name: &str, last: bool) -> Vec<u8> {
        let path: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let size = (12 + path.len()).next_multiple_of(4);
        let next = if last { 0 } else { size as u32 };
        let mut bytes = next.to_le_bytes().to_vec();
        bytes.extend(action.to_le_bytes());
        bytes.extend((path.len() as u32).to_le_bytes());
        bytes.extend(path);
        bytes.resize(size, 0);
        bytes
    }

    #[test]
    fn retains_exact_rename_paths_and_siblings_and_skips_private_activity() {
        let mut batch = record(FILE_ACTION_RENAMED_OLD_NAME, r"first\old.txt", false);
        batch.extend(record(
            FILE_ACTION_RENAMED_NEW_NAME,
            r"second\new.txt",
            false,
        ));
        batch.extend(record(FILE_ACTION_ADDED, r"second\📂.txt", false));
        batch.extend(record(FILE_ACTION_RENAMED_OLD_NAME, "Folder", false));
        batch.extend(record(FILE_ACTION_RENAMED_NEW_NAME, "folder", false));
        batch.extend(record(FILE_ACTION_ADDED, r"private\cache", true));
        let root = Path::new(r"C:\index");
        let mut changes = Changes::default();
        changes.record(&batch, root, &[root.join("private")]);
        assert!(!changes.rescan);
        assert_eq!(
            changes.paths,
            BTreeSet::from([
                root.join(r"first\old.txt"),
                root.join(r"second\new.txt"),
                root.join(r"second\📂.txt"),
                root.join("Folder"),
                root.join("folder"),
            ])
        );
    }

    #[test]
    fn long_scans_coalesce_bursts_and_bound_pending_path_memory() {
        let mut pending = Changes::default();
        let root = Path::new(r"D:\index");
        let event = record(FILE_ACTION_ADDED, r"burst\file", true);
        for _ in 0..10_000 {
            pending.record(&event, root, &[]);
        }
        assert_eq!(pending.paths, BTreeSet::from([root.join(r"burst\file")]));
        assert!(!pending.rescan);
        pending.bytes = 4 * 1024 * 1024;
        pending.record(&record(FILE_ACTION_ADDED, r"after\file", true), root, &[]);
        assert!(pending.rescan);
        assert!(pending.paths.is_empty());

        let mut many = Changes::default();
        for i in 0..=8192 {
            let data = record(FILE_ACTION_ADDED, &format!(r"same\{i}.txt"), true);
            many.record(&data, root, &[]);
        }
        assert!(many.rescan);
        assert!(many.paths.is_empty());
    }

    #[test]
    fn lost_or_corrupt_notifications_request_reconciliation() {
        let root = Path::new(r"C:\index");
        let first = record(FILE_ACTION_REMOVED, "old", false);
        let mut overlap = first.clone();
        overlap[0] = 4;
        for batch in [
            vec![],
            first,
            overlap,
            record(FILE_ACTION_ADDED, r"..\escape", true),
            record(FILE_ACTION_ADDED, r"D:\outside", true),
        ] {
            let mut changes = Changes::default();
            changes.record(&batch, root, &[]);
            changes.record(&record(FILE_ACTION_ADDED, "later", true), root, &[]);
            assert!(changes.rescan);
            assert!(changes.paths.is_empty());
        }
    }
}
