//! Rebuildable cache. Root order matters for equal-score matches. Never use
//! a cached name as authority for returning, opening, or traversing a path.
use super::{Index, Partition, Segments, Signal, scan};
#[cfg(target_os = "macos")]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
#[cfg(windows)]
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::{
    fs::{self, File},
    io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
};

#[path = "snapshot/shards.rs"]
mod shards;
pub(super) use shards::BlockKeys;
const MAGIC: &[u8; 8] = b"ISFSB001";
const LIMIT: u64 = 512 * 1024 * 1024;
static NEXT: AtomicU64 = AtomicU64::new(0);
static PUBLISH: Mutex<()> = Mutex::new(());

fn bad() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn check(path: &Path) -> io::Result<()> {
    if !path.is_absolute() {
        return Err(bad());
    }
    for item in path.ancestors() {
        match item.symlink_metadata() {
            #[cfg(target_os = "macos")]
            Ok(meta) if meta.is_symlink() => return Err(bad()),
            #[cfg(windows)]
            Ok(meta) if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 => {
                return Err(bad());
            }
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => (),
        }
    }
    Ok(())
}

// A disconnect during a long read or write must not wait for a whole volume.
struct SessionFile<'a>(File, &'a Signal);
impl SessionFile<'_> {
    fn active(&self) -> io::Result<()> {
        if self.1.stopped() {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        Ok(())
    }
}
impl Read for SessionFile<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.active()?;
        self.0.read(buf)
    }
}
impl Write for SessionFile<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.active()?;
        if self.0.stream_position()?.saturating_add(data.len() as u64) > LIMIT {
            return Err(bad());
        }
        self.0.write(data)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}
impl Seek for SessionFile<'_> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.0.seek(pos)
    }
}

fn header(roots: &[PathBuf], signal: &Signal) -> io::Result<Vec<u8>> {
    let mut data = MAGIC.to_vec();
    if signal.excluded.is_empty() && !signal.all_local {
        serde_json::to_writer(&mut data, roots)?;
    } else {
        serde_json::to_writer(&mut data, &(roots, signal.all_local, &signal.excluded))?;
    }
    data.push(b'\n');
    Ok(data)
}

fn read64(reader: &mut impl Read) -> io::Result<u64> {
    let mut buf = [0; 8];
    reader.read_exact(&mut buf)?;
    Ok(u64::from_le_bytes(buf))
}

#[cfg(test)]
pub(super) fn load(
    path: &Path,
    roots: &[PathBuf],
    signal: &Signal,
) -> io::Result<Vec<(Segments, u64)>> {
    let mut data = Vec::new();
    if shards::is_map(path) {
        shards::read(path, roots, signal, |_, index, hash, _, _| {
            data.push((index, hash))
        })?;
    } else {
        read(path, roots, signal, |index, hash| data.push((index, hash)))?;
    }
    Ok(data)
}

/// Reconstruct derived columns off the query thread. A root is only
/// searchable after its complete frame has passed bounds and digest checks.
pub(super) fn restore(
    path: &Path,
    roots: &[PathBuf],
    signal: &Signal,
    parts: &mut [Partition],
    mut pump: impl FnMut(&[Partition], bool),
) {
    use std::{
        sync::mpsc,
        time::{Duration, Instant},
    };
    std::thread::scope(|scope| {
        let (tx, rx) = mpsc::channel();
        let reader = scope.spawn(move || {
            if shards::is_map(path) {
                return shards::read(path, roots, signal, |i, index, hash, cursor, checked| {
                    let _ = tx.send((i, index, Some(hash), cursor, checked));
                });
            }
            let mut i = 0;
            read(path, roots, signal, |index, hash| {
                let _ = tx.send((i, index, (!signal.all_local).then_some(hash), None, 0));
                i += 1;
            })
        });
        let mut slot = 0;
        let mut last = None::<Instant>;
        while !signal.stopped() {
            let mut publish = false;
            match rx.recv_timeout(Duration::from_millis(12)) {
                Ok((i, index, hash, cursor, checked)) => {
                    parts[i].checked_at = checked;
                    parts[i].index = index;
                    parts[i].fingerprint = hash;
                    parts[i].resume = cursor.is_some();
                    parts[i].cursor = cursor;
                    slot += 1;
                    publish = slot < roots.len()
                        && last.is_none_or(|t| t.elapsed() >= Duration::from_millis(150));
                    if publish {
                        last = Some(Instant::now());
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            pump(parts, publish);
        }
        if !matches!(reader.join(), Ok(Ok(()))) {
            // Force a cache rewrite even when all complete frames matched
            // but trailing data or a damaged final frame invalidated the file.
            if !shards::is_map(path) {
                for p in parts {
                    p.fingerprint = None;
                }
            }
        }
    });
}

fn open(path: &Path) -> io::Result<(File, u64)> {
    check(path)?;
    #[cfg(target_os = "macos")]
    let flags = libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK;
    #[cfg(windows)]
    let flags = FILE_FLAG_OPEN_REPARSE_POINT;
    let file = File::options().read(true).custom_flags(flags).open(path)?;
    let meta = file.metadata()?;
    let size = meta.len();
    #[cfg(windows)]
    let invalid = meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0;
    #[cfg(target_os = "macos")]
    let invalid = meta.nlink() != 1;
    if !meta.is_file() || size > LIMIT || invalid {
        return Err(bad());
    }
    Ok((file, size))
}
fn read(
    path: &Path,
    roots: &[PathBuf],
    signal: &Signal,
    mut publish: impl FnMut(Segments, u64),
) -> io::Result<()> {
    let (file, size) = open(path)?;
    let mut reader = BufReader::with_capacity(64 * 1024, SessionFile(file, signal));
    let expected = header(roots, signal)?;
    let mut actual = vec![0; expected.len()];
    reader.read_exact(&mut actual)?;
    if actual != expected {
        return Err(bad());
    }
    let mut allocated = 0u64;
    for root in roots {
        let hash = read64(&mut reader)?;
        let length = read64(&mut reader)?;
        if length > size.saturating_sub(reader.stream_position()?) {
            return Err(bad());
        }
        let mut frame = reader.by_ref().take(length);
        let index = Segments(
            Index::read_parts(&mut frame, scan::ROWS)?
                .into_iter()
                .map(Arc::new)
                .collect(),
        );
        allocated = allocated
            .saturating_add(index.iter().map(Index::allocated_bytes).sum::<usize>() as u64);
        if allocated > LIMIT
            || frame.limit() != 0
            || index
                .iter()
                .flat_map(Index::parents)
                .any(|parent| !parent.starts_with(root))
        {
            return Err(bad());
        }
        publish(index, hash);
    }
    if reader.stream_position()? != size {
        return Err(bad());
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn save(
    path: &Path,
    roots: &[PathBuf],
    parts: &[Partition],
    signal: &Signal,
) -> io::Result<()> {
    let data = parts
        .iter()
        .map(|p| (p.index.clone(), p.fingerprint))
        .collect::<Vec<_>>();
    write(path, roots, &data, signal)
}

fn write(
    path: &Path,
    roots: &[PathBuf],
    parts: &[(Segments, Option<u64>)],
    signal: &Signal,
) -> io::Result<()> {
    check(path)?;
    let dir = path.parent().ok_or_else(bad)?;
    fs::create_dir_all(dir)?;
    let temp = dir.join(format!(
        "files-{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    #[cfg(windows)]
    let file = File::create_new(&temp)?;
    #[cfg(target_os = "macos")]
    let file = File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW_ANY)
        .open(&temp)?;
    let result = (|| {
        let mut writer = BufWriter::with_capacity(64 * 1024, SessionFile(file, signal));
        writer.write_all(&header(roots, signal)?)?;
        for (index, fingerprint) in parts {
            writer.write_all(&fingerprint.ok_or_else(bad)?.to_le_bytes())?;
            let position = writer.stream_position()?;
            writer.write_all(&0u64.to_le_bytes())?;
            let chunks: Vec<_> = index.iter().collect();
            Index::write_parts(&chunks, &mut writer)?;
            let end = writer.stream_position()?;
            writer.seek(SeekFrom::Start(position))?;
            writer.write_all(&(end - position - 8).to_le_bytes())?;
            writer.seek(SeekFrom::Start(end))?;
        }
        writer.flush()?;
        drop(writer);
        let _commit = PUBLISH.lock().map_err(|_| bad())?;
        if signal.stopped() {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        check(path)?;
        let old = shards::retire(path, signal);
        fs::rename(&temp, path)?;
        shards::discard(path, old, signal);
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

// Do not serialize hundreds of MiB for every build-system notification.
// A save owns only references to immutable segments, never live watchers.
#[derive(Default)]
pub(super) struct Saver {
    pending: Option<std::thread::JoinHandle<io::Result<()>>>,
    next: Option<std::time::Instant>,
}

impl Saver {
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }
    pub(super) fn poll(&mut self) -> Option<bool> {
        if !self.pending.as_ref()?.is_finished() {
            return None;
        }
        Some(!matches!(self.pending.take()?.join(), Ok(Ok(()))))
    }

    pub(super) fn start(
        &mut self,
        path: &Path,
        roots: &[PathBuf],
        parts: &[Partition],
        signal: &Arc<Signal>,
    ) -> bool {
        if self.pending.is_some() || self.next.is_some_and(|t| std::time::Instant::now() < t) {
            return false;
        }
        let path = path.to_owned();
        let roots = roots.to_vec();
        let data = parts
            .iter()
            .map(|p| (p.index.clone(), p.fingerprint))
            .collect::<Vec<_>>();
        if signal.all_local {
            self.next = Some(std::time::Instant::now() + std::time::Duration::from_secs(60));
        }
        let checked: Vec<_> = parts.iter().map(|p| p.checked_at).collect();
        let cursors: Vec<_> = parts.iter().map(|p| p.cursor.clone()).collect();
        let signal = signal.clone();
        self.pending = Some(std::thread::spawn(move || {
            if signal.all_local {
                shards::write(&path, &roots, &data, &cursors, &checked, &signal)
            } else {
                write(&path, &roots, &data, &signal)
            }
        }));
        true
    }
}

impl Drop for Saver {
    fn drop(&mut self) {
        // Worker-side only. Do not leave an orphaned temporary cache on exit.
        if let Some(handle) = self.pending.take() {
            let _ = handle.join();
        }
    }
}
