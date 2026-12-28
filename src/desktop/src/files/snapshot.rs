//! Rebuildable cache. Root order matters for equal-score matches. Never use
//! a cached name as authority for returning, opening, or traversing a path.
use super::{Index, Partition, Signal};
#[cfg(target_os = "macos")]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
#[cfg(windows)]
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::{
    fs::{self, File},
    io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
};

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

fn header(roots: &[PathBuf]) -> io::Result<Vec<u8>> {
    let mut data = MAGIC.to_vec();
    serde_json::to_writer(&mut data, roots)?;
    data.push(b'\n');
    Ok(data)
}

fn read64(reader: &mut impl Read) -> io::Result<u64> {
    let mut buf = [0; 8];
    reader.read_exact(&mut buf)?;
    Ok(u64::from_le_bytes(buf))
}

pub(super) fn load(
    path: &Path,
    roots: &[PathBuf],
    signal: &Signal,
) -> io::Result<Vec<(Index, u64)>> {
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
    let mut reader = BufReader::with_capacity(64 * 1024, SessionFile(file, signal));
    let expected = header(roots)?;
    let mut actual = vec![0; expected.len()];
    reader.read_exact(&mut actual)?;
    if actual != expected {
        return Err(bad());
    }
    let mut indexes = Vec::with_capacity(roots.len());
    let mut allocated = 0u64;
    for root in roots {
        let hash = read64(&mut reader)?;
        let length = read64(&mut reader)?;
        if length > size.saturating_sub(reader.stream_position()?) {
            return Err(bad());
        }
        let mut frame = reader.by_ref().take(length);
        let index = Index::read_from(&mut frame)?;
        allocated = allocated.saturating_add(index.allocated_bytes() as u64);
        if allocated > LIMIT
            || frame.limit() != 0
            || index.parents().any(|parent| !parent.starts_with(root))
        {
            return Err(bad());
        }
        indexes.push((index, hash));
    }
    if reader.stream_position()? != size {
        return Err(bad());
    }
    Ok(indexes)
}

pub(super) fn save(
    path: &Path,
    roots: &[PathBuf],
    parts: &[Partition],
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
        writer.write_all(&header(roots)?)?;
        for p in parts {
            writer.write_all(&p.fingerprint.ok_or_else(bad)?.to_le_bytes())?;
            let position = writer.stream_position()?;
            writer.write_all(&0u64.to_le_bytes())?;
            p.index.write_to(&mut writer)?;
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
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}
