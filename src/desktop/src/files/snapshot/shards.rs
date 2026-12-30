//! Immutable segment files. The small manifest is the only commit point.
use super::*;
use crate::files::Cursor;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

#[derive(Default)]
pub(crate) struct BlockKeys(Mutex<std::collections::HashMap<usize, Key>>);
struct Key {
    owner: std::sync::Weak<Index>,
    digest: String,
    modified: std::time::SystemTime,
    size: u64,
}
impl BlockKeys {
    fn remember(&self, path: &Path, index: &Arc<Index>, digest: &str) {
        if let Ok(target) = blob(path, digest)
            && let Ok(meta) = target.symlink_metadata()
            && let Ok(modified) = meta.modified()
        {
            self.0.lock().unwrap().insert(
                Arc::as_ptr(index) as usize,
                Key {
                    owner: Arc::downgrade(index),
                    digest: digest.into(),
                    modified,
                    size: meta.len(),
                },
            );
        }
    }
    fn lookup(&self, path: &Path, index: &Arc<Index>) -> Option<String> {
        let keys = self.0.lock().ok()?;
        let key = keys.get(&(Arc::as_ptr(index) as usize))?;
        if !Arc::ptr_eq(index, &key.owner.upgrade()?) {
            return None;
        }
        let target = blob(path, &key.digest).ok()?;
        check(&target).ok()?;
        let meta = target.symlink_metadata().ok()?;
        (meta.is_file() && meta.len() == key.size && meta.modified().ok()? == key.modified)
            .then(|| key.digest.clone())
    }
}

const V2: &[u8] = b"IGOMAP02";
const MAX_MAP: u64 = 4 << 20;
const MAX_SEGMENT: u64 = 64 << 20;

#[derive(Serialize, Deserialize)]
pub(super) struct Volume {
    root: PathBuf,
    identity: String,
    #[serde(default)]
    checked_at: u64,
    fingerprint: u64,
    cursor: Option<Cursor>,
    blocks: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Map {
    excluded: Vec<PathBuf>,
    volumes: Vec<Volume>,
}

fn digest(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn blob(path: &Path, key: &str) -> io::Result<PathBuf> {
    if key.len() != 64
        || !key
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err(bad());
    }
    Ok(path.with_file_name(format!("files-{key}.idx")))
}

fn bytes(path: &Path, max: u64, signal: &Signal) -> io::Result<Vec<u8>> {
    let (file, len) = open(path)?;
    if len > max {
        return Err(bad());
    }
    let mut data = Vec::with_capacity(len as usize);
    SessionFile(file, signal)
        .take(len + 1)
        .read_to_end(&mut data)?;
    if data.len() != len as usize {
        return Err(bad());
    }
    Ok(data)
}

fn manifest(path: &Path, signal: &Signal) -> io::Result<Map> {
    let data = bytes(path, MAX_MAP, signal)?;
    let body = data.strip_prefix(V2).ok_or_else(bad)?;
    let (hash, body) = body.split_at_checked(32).ok_or_else(bad)?;
    if Sha256::digest(body)[..] != *hash {
        return Err(bad());
    }
    Ok(serde_json::from_slice(body)?)
}
pub(super) fn is_map(path: &Path) -> bool {
    let mut magic = [0; 8];
    open(path).is_ok_and(|(mut f, _)| f.read_exact(&mut magic).is_ok() && magic == V2)
}

fn decode(path: &Path, key: &str, root: &Path, signal: &Signal) -> io::Result<Arc<Index>> {
    let raw = bytes(&blob(path, key)?, MAX_SEGMENT, signal)?;
    if digest(&raw) != key {
        return Err(bad());
    }
    let mut data = raw.as_slice();
    let db = Index::read_from(&mut data)?;
    if !data.is_empty() || db.len() > scan::ROWS || db.parents().any(|p| !p.starts_with(root)) {
        return Err(bad());
    }
    let index = Arc::new(db);
    signal.blocks.remember(path, &index, key);
    Ok(index)
}

pub(super) fn read(
    path: &Path,
    roots: &[PathBuf],
    signal: &Signal,
    mut publish: impl FnMut(usize, Segments, u64, Option<Cursor>, u64),
) -> io::Result<()> {
    let map = manifest(path, signal)?;
    if !signal.all_local || map.excluded != signal.excluded {
        return Err(bad());
    }
    let mut total = 0;
    let mut complete = map.volumes.len() == roots.len();
    for (i, root) in roots.iter().enumerate() {
        let Some(volume) = map.volumes.iter().find(|v| &v.root == root) else {
            complete = false;
            continue;
        };
        if crate::platform::files::root_stamp(root).as_ref() != Some(&volume.identity)
            || volume.blocks.len() > 8192
        {
            complete = false;
            continue;
        }
        // Reuse up to four readers across the whole volume. The ordered
        // slots preserve ranking even when a later block finishes first.
        let mut slots = vec![None; volume.blocks.len()];
        let next = std::sync::atomic::AtomicUsize::new(0);
        let loaded = std::thread::scope(|scope| {
            let (tx, rx) = std::sync::mpsc::sync_channel(4);
            for _ in 0..slots.len().min(4) {
                let tx = tx.clone();
                let next = &next;
                scope.spawn(move || {
                    while !signal.stopped() {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(key) = volume.blocks.get(i) else {
                            break;
                        };
                        if tx.send((i, decode(path, key, root, signal))).is_err() {
                            break;
                        }
                    }
                });
            }
            drop(tx);
            for (i, result) in rx {
                let Ok(db) = result else { return Ok(false) };
                total += db.allocated_bytes() as u64;
                if total > LIMIT {
                    return Err(bad());
                }
                slots[i] = Some(db);
            }
            Ok(true)
        })?;
        if signal.stopped() {
            return Err(bad());
        }
        if !loaded || slots.iter().any(Option::is_none) {
            complete = false;
            continue;
        }
        let parts = Segments(slots.into_iter().flatten().collect());
        publish(
            i,
            parts,
            volume.fingerprint,
            volume.cursor.clone(),
            volume.checked_at,
        );
    }
    if complete { Ok(()) } else { Err(bad()) }
}

fn atomic(path: &Path, data: &[u8], signal: &Signal) -> io::Result<()> {
    check(path)?;
    let temp = path.with_file_name(format!(
        "files-{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(target_os = "macos")]
    options.mode(0o600).custom_flags(libc::O_NOFOLLOW_ANY);
    let mut f = options.open(&temp)?;
    let result = (|| {
        f.write_all(data)?;
        f.sync_data()?;
        drop(f);
        if signal.stopped() {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        check(path)?;
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

pub(super) fn retire(path: &Path, signal: &Signal) -> Vec<String> {
    manifest(path, signal)
        .map(|m| m.volumes.into_iter().flat_map(|v| v.blocks).collect())
        .unwrap_or_default()
}
pub(super) fn discard(path: &Path, keys: Vec<String>, signal: &Signal) {
    for key in keys {
        if let Ok(target) = blob(path, &key)
            && let Ok(raw) = bytes(&target, MAX_SEGMENT, signal)
            && digest(&raw) == key
        {
            let _ = fs::remove_file(target);
        }
    }
}
pub(super) fn write(
    path: &Path,
    roots: &[PathBuf],
    parts: &[(Segments, Option<u64>)],
    cursors: &[Option<Cursor>],
    checked: &[u64],
    signal: &Signal,
) -> io::Result<()> {
    check(path)?;
    let dir = path.parent().ok_or_else(bad)?;
    fs::create_dir_all(dir)?;
    let _commit = PUBLISH.lock().map_err(|_| bad())?;
    signal
        .blocks
        .0
        .lock()
        .unwrap()
        .retain(|_, k| k.owner.strong_count() > 0);
    let old = manifest(path, signal).ok();
    let mut map = Map {
        excluded: signal.excluded.clone(),
        volumes: vec![],
    };
    let mut live = HashSet::new();
    let mut total = 0;
    for ((root, (segments, hash)), cursor) in roots.iter().zip(parts).zip(cursors) {
        let mut v = Volume {
            root: root.clone(),
            identity: crate::platform::files::root_stamp(root).ok_or_else(bad)?,
            fingerprint: hash.ok_or_else(bad)?,
            cursor: cursor.clone(),
            checked_at: checked[map.volumes.len()],
            blocks: vec![],
        };
        if segments.0.len() > 8192 {
            return Err(bad());
        }
        for index in &segments.0 {
            if signal.stopped() {
                return Err(bad());
            }
            total += index.allocated_bytes() as u64;
            if total > LIMIT {
                return Err(bad());
            }
            if let Some(key) = signal.blocks.lookup(path, index) {
                live.insert(key.clone());
                v.blocks.push(key);
                continue;
            }
            let mut raw = Vec::new();
            index.write_to(&mut raw)?;
            if raw.len() as u64 > MAX_SEGMENT {
                return Err(bad());
            }
            let key = digest(&raw);
            let target = blob(path, &key)?;
            if !bytes(&target, MAX_SEGMENT, signal).is_ok_and(|b| b == raw) {
                atomic(&target, &raw, signal)?;
            }
            signal.blocks.remember(path, index, &key);
            live.insert(key.clone());
            v.blocks.push(key);
        }
        map.volumes.push(v);
    }
    let payload = serde_json::to_vec(&map)?;
    let mut data = V2.to_vec();
    data.extend_from_slice(&Sha256::digest(&payload));
    data.extend_from_slice(&payload);
    if data.len() as u64 > MAX_MAP {
        return Err(bad());
    }
    atomic(path, &data, signal)?;
    if let Some(old) = old {
        for key in old.volumes.into_iter().flat_map(|v| v.blocks) {
            if !live.contains(&key)
                && let Ok(target) = blob(path, &key)
                && let Ok(raw) = bytes(&target, MAX_SEGMENT, signal)
                && digest(&raw) == key
            {
                let _ = fs::remove_file(target);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bad_block_is_local_and_cancel_preserves_manifest() {
        let tmp = tempfile::tempdir_in(crate::storage::test_base()).unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let path = base.join("files.bin");
        let roots = ["a", "b"].map(|name| {
            let p = tmp.path().join(name);
            fs::create_dir(&p).unwrap();
            crate::platform::files::normalize(&p).unwrap()
        });
        let data: Vec<_> = roots
            .iter()
            .map(|p| {
                let mut index = Segments::default();
                index.add(p, "probe.txt", false);
                (index, Some(17))
            })
            .collect();
        let signal = Signal {
            all_local: true,
            ..Default::default()
        };
        let pos = Cursor {
            device: "fixture".into(),
            journal: 42,
            next: 11,
        };
        let cursors = [None, Some(pos.clone())];
        write(&path, &roots, &data, &cursors, &[5, 7], &signal).unwrap();
        let first = fs::read(&path).unwrap();
        let map = manifest(&path, &signal).unwrap();
        let segment = blob(&path, &map.volumes[0].blocks[0]).unwrap();
        let modified = segment.metadata().unwrap().modified().unwrap();
        write(&path, &roots, &data, &cursors, &[5, 7], &signal).unwrap();
        assert_eq!(modified, segment.metadata().unwrap().modified().unwrap());
        signal.stop.store(true, Ordering::Release);
        assert!(write(&path, &roots, &data, &[None, None], &[0, 0], &signal).is_err());
        assert_eq!(fs::read(&path).unwrap(), first);
        signal.stop.store(false, Ordering::Release);
        fs::write(&segment, b"truncated").unwrap();
        let mut seen = Vec::new();
        assert!(
            read(&path, &roots, &signal, |i, _, _, cursor, stamp| seen
                .push((i, cursor, stamp)))
            .is_err()
        );
        assert_eq!(seen, [(1, Some(pos), 7)]);
        assert!(blob(&path, "../bad").is_err());
        write(&path, &roots, &data, &cursors, &[5, 7], &signal).unwrap();
        read(&path, &roots, &signal, |_, _, _, _, _| {}).unwrap();
        super::super::write(&path, &roots, &data, &Signal::default()).unwrap();
        assert!(!segment.exists());
    }
}
