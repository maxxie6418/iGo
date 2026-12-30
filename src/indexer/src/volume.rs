//! NTFS V2 only. Raw records never leave this process. MFT supplies the
//! directory graph; enumerate each permitted directory as the caller to
//! retain all hard-link names and avoid leaking deleted/denied names.
use igo_indexer::{DELTA, ENUM, PROBE, invalid, wide};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File},
    io::{self, Write},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::*,
    Storage::FileSystem::*,
    System::{IO::DeviceIoControl, Ioctl::*, WindowsProgramming::DRIVE_FIXED},
};
const SKIP: u32 = FILE_ATTRIBUTE_REPARSE_POINT
    | FILE_ATTRIBUTE_OFFLINE
    | FILE_ATTRIBUTE_RECALL_ON_OPEN
    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
const FLAGS: u32 =
    FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL;

fn packet(out: &mut impl Write, kind: u8, s: &str) -> io::Result<()> {
    out.write_all(&[kind])?;
    out.write_all(&(s.len() as u32).to_le_bytes())?;
    out.write_all(s.as_bytes())
}
fn number(data: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(data[i..i + 8].try_into().unwrap())
}
fn records(
    mut data: &[u8],
    mut visit: impl FnMut(u64, u64, u32, u32, &[u8]) -> io::Result<()>,
) -> io::Result<()> {
    while !data.is_empty() {
        if data.len() < 60 || data[4..6] != [2, 0] {
            return Err(invalid());
        }
        let len = u32::from_le_bytes(data[..4].try_into().unwrap()) as usize;
        if len < 60 || !len.is_multiple_of(8) || len > data.len() {
            return Err(invalid());
        }
        let (row, rest) = data.split_at(len);
        data = rest;
        let size = u16::from_le_bytes(row[56..58].try_into().unwrap()) as usize;
        let off = u16::from_le_bytes(row[58..60].try_into().unwrap()) as usize;
        if off < 60 || !off.is_multiple_of(2) || !size.is_multiple_of(2) || off + size > len {
            return Err(invalid());
        }
        let attrs = u32::from_le_bytes(row[52..56].try_into().unwrap());
        let reason = u32::from_le_bytes(row[40..44].try_into().unwrap());
        visit(
            number(row, 8),
            number(row, 16),
            attrs,
            reason,
            &row[off..off + size],
        )?;
    }
    Ok(())
}

fn directory(path: &Path) -> io::Result<File> {
    let f = File::options()
        .access_mode(FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FLAGS)
        .open(path)?;
    let attrs = f.metadata()?.file_attributes();
    if attrs & (FILE_ATTRIBUTE_DIRECTORY | SKIP) != FILE_ATTRIBUTE_DIRECTORY {
        return Err(invalid());
    }
    Ok(f)
}
fn identity(f: &File) -> io::Result<u64> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((info.nFileIndexHigh as u64) << 32 | info.nFileIndexLow as u64)
}
use igo_indexer::valid_name as safe_leaf;
struct Journal {
    id: u64,
    first: u64,
    next: u64,
}
pub struct Volume {
    exclusions: Vec<PathBuf>,
    raw: File,
    root: PathBuf,
}
impl Volume {
    pub fn open(letter: u8, exclusions: Vec<PathBuf>) -> io::Result<Self> {
        if !letter.is_ascii_uppercase() {
            return Err(invalid());
        }
        let drive = letter as char;
        let path = format!("{drive}:\\");
        let wide = wide(&path);
        let mut kind = [0u16; 32];
        // SAFETY: all optional outputs are null. Restrict this privileged
        // handle to a fixed NTFS drive constructed from a single letter.
        if unsafe { GetDriveTypeW(wide.as_ptr()) } != DRIVE_FIXED
            || unsafe {
                GetVolumeInformationW(
                    wide.as_ptr(),
                    null_mut(),
                    0,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    kind.as_mut_ptr(),
                    32,
                )
            } == 0
            || kind[..5] != [78, 84, 70, 83, 0]
        {
            return Err(invalid());
        }
        let raw = File::options()
            .read(true)
            .share_mode(7)
            .open(format!(r"\\.\{drive}:"))?;
        Ok(Self {
            raw,
            exclusions,
            root: path.into(),
        })
    }
    fn blocked(&self, path: &Path) -> bool {
        self.exclusions.iter().any(|base| {
            let mut parts = path.components();
            base.components().all(|p| {
                parts.next().is_some_and(|item| {
                    item.as_os_str().eq_ignore_ascii_case(p.as_os_str())
                        || item.as_os_str().to_string_lossy().to_lowercase()
                            == p.as_os_str().to_string_lossy().to_lowercase()
                })
            })
        })
    }
    fn io<'a>(&self, op: u32, input: &[u64], buf: &'a mut [u8]) -> io::Result<&'a [u8]> {
        let mut n = 0;
        // SAFETY: input arrays use aligned 64-bit words, synchronous operation.
        if unsafe {
            DeviceIoControl(
                self.raw.as_raw_handle(),
                op,
                if input.is_empty() {
                    null()
                } else {
                    input.as_ptr().cast()
                },
                size_of_val(input) as u32,
                buf.as_mut_ptr().cast(),
                buf.len() as u32,
                &mut n,
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        buf.get(..n as usize).ok_or_else(invalid)
    }
    fn journal(&self) -> io::Result<Journal> {
        let mut buf = [0; 128];
        let data = self.io(FSCTL_QUERY_USN_JOURNAL, &[], &mut buf)?;
        if data.len() < 56 {
            return Err(invalid());
        }
        Ok(Journal {
            id: number(data, 0),
            first: number(data, 8).max(number(data, 24)),
            next: number(data, 16),
        })
    }
    pub fn request(
        &self,
        op: u8,
        id: u64,
        start: u64,
        end: u64,
        out: &mut impl Write,
    ) -> io::Result<()> {
        if self.blocked(&self.root) {
            return Err(invalid());
        }
        let guard = directory(&self.root)?;
        let before = self.journal()?;
        if op == PROBE {
            out.write_all(&before.id.to_le_bytes())?;
            return out.write_all(&before.next.to_le_bytes());
        }
        let valid = |j: &Journal| j.id == id && j.first <= start && start <= end && end <= j.next;
        if !valid(&before) {
            return Err(invalid());
        }
        match op {
            ENUM => self.enumerate(&guard, out)?,
            DELTA => self.delta(id, start, end, out)?,
            _ => return Err(invalid()),
        }
        if !valid(&self.journal()?) {
            return Err(invalid());
        }
        out.write_all(&[0; 5])
    }

    fn enumerate(&self, root: &File, out: &mut impl Write) -> io::Result<()> {
        let mut dirs: HashMap<u64, Vec<(u64, String)>> = HashMap::new();
        let mut budget = 96usize << 20;
        let mut buf = vec![0u8; 1024 * 1024];
        let mut cursor = 0;
        loop {
            let data = match self.io(FSCTL_ENUM_USN_DATA, &[cursor, 0, i64::MAX as u64], &mut buf) {
                Err(e) if e.raw_os_error() == Some(ERROR_HANDLE_EOF as i32) => break,
                result => result?,
            };
            if data.len() < 8 || number(data, 0) <= cursor {
                return Err(invalid());
            }
            cursor = number(data, 0);
            records(&data[8..], |id, parent, attrs, _, name| {
                if id != parent
                    && attrs & (SKIP | FILE_ATTRIBUTE_DIRECTORY) == FILE_ATTRIBUTE_DIRECTORY
                {
                    let units: Vec<_> = name
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|b| u16::from_le_bytes([b[0], b[1]]))
                        .collect();
                    if let Ok(name) = String::from_utf16(&units)
                        && safe_leaf(&name)
                    {
                        budget = budget.checked_sub(name.len() + 96).ok_or_else(invalid)?;
                        dirs.entry(parent).or_default().push((id, name))
                    }
                }
                Ok(())
            })?;
        }
        self.publish(root, dirs, out)
    }

    fn publish(
        &self,
        root: &File,
        mut dirs: HashMap<u64, Vec<(u64, String)>>,
        out: &mut impl Write,
    ) -> io::Result<()> {
        // Keep the verified ancestor handles until enumeration of that
        // subtree finishes. A replacement cannot redirect the walk.
        let mut stack = Vec::new();
        let mut next = Some((self.root.clone(), root.try_clone()?));
        let mut seen = HashSet::new();
        while let Some((path, handle)) = next.take() {
            let id = identity(&handle)?;
            if !seen.insert(id) {
                return Err(invalid());
            }
            let mut children = dirs.remove(&id).unwrap_or_default();
            children.sort_unstable_by(|a, b| b.1.cmp(&a.1));
            packet(out, 1, path.to_str().ok_or_else(invalid)?)?;
            // MFT has one record per file, not one per hard link. Take names
            // only from a fresh caller-authorized directory enumeration.
            let mut listed = HashSet::new();
            for entry in fs::read_dir(&path)? {
                let item = entry?;
                let attrs = item.metadata()?.file_attributes();

                let Ok(name) = item.file_name().into_string() else {
                    continue;
                };
                if !safe_leaf(&name) || self.blocked(&path.join(&name)) {
                    continue;
                }
                if attrs & SKIP != 0 {
                    if attrs & SKIP == FILE_ATTRIBUTE_REPARSE_POINT {
                        packet(out, 5, &name)?
                    }
                    continue;
                }
                if attrs & FILE_ATTRIBUTE_DIRECTORY != 0 {
                    listed.insert(name);
                } else {
                    packet(out, 2, &name)?
                }
            }
            children.retain(|(_, s)| listed.remove(s));
            if !listed.is_empty() {
                return Err(invalid());
            }
            stack.push((path, handle, children));
            while let Some((parent, _guard, queue)) = stack.last_mut() {
                if let Some((expected, name)) = queue.pop() {
                    let child = parent.join(&name);
                    let dir = match directory(&child) {
                        Ok(dir) => dir,
                        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => continue,
                        Err(e) => return Err(e),
                    };
                    if identity(&dir)? != expected {
                        return Err(invalid());
                    }
                    next = Some((child, dir));
                    break;
                }
                stack.pop();
            }
        }
        Ok(())
    }

    fn delta(&self, id: u64, start: u64, end: u64, out: &mut impl Write) -> io::Result<()> {
        let mut changed = BTreeMap::<u64, bool>::new();
        let mut cursor = start;
        let mut buf = vec![0; 1024 * 1024];
        while cursor < end {
            // READ_USN_JOURNAL_DATA_V0: no blocking, include both rename sides.
            let rows = self.io(
                FSCTL_READ_USN_JOURNAL,
                &[cursor, 0x0000_bf00 | 0x8000 | 0x10000 | 0x100000, 0, 0, id],
                &mut buf,
            )?;
            if rows.len() < 8 || number(rows, 0) <= cursor {
                return Err(invalid());
            }
            cursor = number(rows, 0);
            records(&rows[8..], |_, parent, attrs, _, _| {
                *changed.entry(parent).or_default() |= attrs & FILE_ATTRIBUTE_DIRECTORY != 0;
                if changed.len() > 8192 {
                    return Err(invalid());
                }
                Ok(())
            })?;
        }
        for (frn, recursive) in changed {
            let desc = FILE_ID_DESCRIPTOR {
                dwSize: size_of::<FILE_ID_DESCRIPTOR>() as u32,
                Type: FileIdType,
                Anonymous: FILE_ID_DESCRIPTOR_0 { FileId: frn as i64 },
            };
            // Only resolve the *parent* of a changed item. Never send raw
            // journal names, which can contain previously inaccessible data.
            let raw = unsafe {
                OpenFileById(
                    self.raw.as_raw_handle(),
                    &desc,
                    FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES,
                    3,
                    null(),
                    FLAGS,
                )
            };
            if raw == INVALID_HANDLE_VALUE {
                return Err(invalid());
            }
            let f = unsafe { File::from_raw_handle(raw) };
            let mut name = vec![0u16; 32768];
            let n = unsafe { GetFinalPathNameByHandleW(raw, name.as_mut_ptr(), 32768, 0) } as usize;
            if n == 0 || n >= name.len() {
                return Err(invalid());
            }
            let text = String::from_utf16(&name[..n]).map_err(|_| invalid())?;
            let path = Path::new(text.strip_prefix(r"\\?\").ok_or_else(invalid)?);
            if !path.starts_with(&self.root) {
                return Err(invalid());
            }
            if self.blocked(path) {
                continue;
            }
            let mut chain = path.ancestors().collect::<Vec<_>>();
            chain.reverse();
            let guards = chain
                .into_iter()
                .map(directory)
                .collect::<io::Result<Vec<_>>>()?;
            if identity(guards.last().ok_or_else(invalid)?)? != identity(&f)? {
                return Err(invalid());
            }
            packet(
                out,
                if recursive { 4 } else { 3 },
                path.to_str().ok_or_else(invalid)?,
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filtered_graph_preserves_links_and_rejects_reused_directory_ids() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_owned();
        let child = root.join("docs");
        let hidden = root.join("excluded");
        fs::create_dir(&child).unwrap();
        fs::create_dir(&hidden).unwrap();
        fs::write(child.join("original.txt"), []).unwrap();
        fs::hard_link(child.join("original.txt"), root.join("other.txt")).unwrap();
        fs::write(hidden.join("secret.txt"), []).unwrap();
        let handle = directory(&root).unwrap();
        let parent = identity(&handle).unwrap();
        let id = identity(&directory(&child).unwrap()).unwrap();
        let graph =
            |id| HashMap::from([(parent, vec![(id, "docs".into()), (0, "excluded".into())])]);
        let volume = Volume {
            raw: handle.try_clone().unwrap(),
            root,
            exclusions: vec![hidden],
        };
        let mut stream = vec![];
        volume.publish(&handle, graph(id), &mut stream).unwrap();
        for word in ["original.txt", "other.txt"] {
            assert!(stream.windows(word.len()).any(|b| b == word.as_bytes()))
        }
        assert!(!stream.windows(6).any(|b| b == b"secret"));
        assert!(volume.publish(&handle, graph(id + 1), &mut vec![]).is_err());
        assert!(
            volume
                .publish(&handle, HashMap::new(), &mut vec![])
                .is_err()
        );
    }
    #[test]
    fn bounded_usn_records() {
        let mut r = [0u8; 64];
        r[0] = 64;
        r[4] = 2;
        r[56] = 2;
        r[58] = 60;
        r[60] = b'a';
        assert!(
            records(&r, |_, _, _, _, n| {
                assert_eq!(n, b"a\0");
                Ok(())
            })
            .is_ok()
        );
        for i in 1..64 {
            assert!(records(&r[..i], |_, _, _, _, _| Ok(())).is_err())
        }
        for (field, value) in [(4, 3), (0, 0), (56, 9), (58, 0), (58, 64)] {
            let mut bad = r;
            bad[field] = value;
            assert!(records(&bad, |_, _, _, _, _| Ok(())).is_err())
        }
    }
}
