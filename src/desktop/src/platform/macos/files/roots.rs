//! Discover the startup namespace once and other mounted, browsable disks.
//! Never traverse /Volumes to discover disks: it can contain network mounts.
use super::scope::{self, NoDownload};
use std::{
    fs,
    path::{Path, PathBuf},
};

const DATA: &str = "/System/Volumes/Data";

fn disk_mount(path: &Path, device: &[u8], flags: u32) -> bool {
    let hidden =
        libc::MNT_DONTBROWSE | libc::MNT_AUTOMOUNTED | libc::MNT_SNAPSHOT | libc::MNT_ROOTFS;
    flags & libc::MNT_LOCAL as u32 != 0
        && flags & hidden as u32 == 0
        && device.starts_with(b"/dev/disk")
        && path.is_absolute()
        && path.parent().is_some()
        && !path.starts_with("/System/Volumes")
        && !path
            .components()
            .any(|part| part.as_os_str().as_encoded_bytes().starts_with(b"."))
}

// getmntinfo uses shared static storage. Give getfsstat a private buffer and
// retry if disks were mounted between the size lookup and the actual read.
fn mounts() -> Option<Vec<libc::statfs>> {
    // SAFETY: A null output pointer requests only the number of mounted filesystems.
    let count = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
    let mut capacity = usize::try_from(count).ok()?.checked_add(8)?;
    for _ in 0..3 {
        let bytes = i32::try_from(capacity.checked_mul(size_of::<libc::statfs>())?).ok()?;
        // SAFETY: Darwin statfs contains only integers and fixed-size arrays.
        // Zero-fill unused bytes beyond the NUL in each fixed-width name.
        let mut records = vec![unsafe { std::mem::zeroed::<libc::statfs>() }; capacity];
        // SAFETY: bytes covers exactly capacity statfs records. Only use the
        // entries initialized by getfsstat, which does not retain the pointer.
        let n = unsafe { libc::getfsstat(records.as_mut_ptr(), bytes, libc::MNT_NOWAIT) };
        let n = usize::try_from(n).ok()?;
        if n < capacity {
            records.truncate(n);
            return Some(records);
        }
        capacity *= 2;
    }
    None
}

fn startup_dir(path: &Path) -> bool {
    !matches!(
        path.to_str(),
        Some("/dev" | "/Volumes" | "/Network" | "/net" | "/home")
    ) && path
        .file_name()
        .is_some_and(|s| !s.as_encoded_bytes().starts_with(b"."))
}

fn startup_entries(
    base: &Path,
    mounted: &[PathBuf],
    candidates: &mut Vec<PathBuf>,
    missing: &mut bool,
) {
    let Ok(entries) = fs::read_dir(base) else {
        *missing = true;
        return;
    };
    for entry in entries {
        let Ok(entry) = entry else {
            *missing = true;
            continue;
        };
        let path = entry.path();
        let visible = scope::visible_path(&path);
        // A network volume can be mounted at a custom top-level location.
        // Leave independent mounts entirely to the mount table.
        if !startup_dir(visible)
            || mounted.iter().any(|p| p == visible || p == &path)
            || candidates.iter().any(|p| p == visible)
        {
            continue;
        }
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => candidates.push(path),
            Ok(_) => (),
            Err(_) => *missing = true,
        }
    }
}

pub fn local_roots() -> (Vec<PathBuf>, bool) {
    let Some(_policy) = NoDownload::enter() else {
        return (vec![], true);
    };
    let mut missing = false;
    let mut candidates = Vec::new();
    let mut mounted = Vec::new();
    let mut data = false;
    if let Some(mounts) = mounts() {
        for mount in mounts {
            let path = mount.f_mntonname.map(|c| c as u8);
            let Some(end) = path.iter().position(|&c| c == 0) else {
                missing = true;
                continue;
            };
            let Ok(name) = std::str::from_utf8(&path[..end]) else {
                missing |= mount.f_flags & libc::MNT_LOCAL as u32 != 0;
                continue;
            };
            let path = Path::new(name);
            mounted.push(path.to_path_buf());
            if path == Path::new(DATA) && mount.f_flags & libc::MNT_LOCAL as u32 != 0 {
                data = true;
            } else if disk_mount(path, &mount.f_mntfromname.map(|c| c as u8), mount.f_flags) {
                candidates.push(path.to_path_buf());
            }
        }
    } else {
        missing = true;
    }
    startup_entries(Path::new("/"), &mounted, &mut candidates, &mut missing);
    if data {
        // /Users, /Library, /Applications, etc. appear through firmlinks.
        // Keep the user-visible spelling, plus any Data-only top-level trees.
        startup_entries(Path::new(DATA), &mounted, &mut candidates, &mut missing);
    }
    let mut roots = Vec::new();
    for path in candidates {
        match scope::normalize(&path) {
            Ok(real) => roots.push(real),
            Err(_) => missing = true,
        }
    }
    roots.sort();
    roots.dedup();
    (roots, missing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_visible_local_disks_and_single_startup_namespace() {
        let local = libc::MNT_LOCAL as u32;
        let disk = Path::new("/Volumes/资料");
        assert!(disk_mount(disk, b"/dev/disk4s1", local));
        assert!(!disk_mount(disk, b"//server/share", 0));
        assert!(!disk_mount(disk, b"map auto_home", local));
        for flag in [
            libc::MNT_SNAPSHOT,
            libc::MNT_DONTBROWSE,
            libc::MNT_AUTOMOUNTED,
        ] {
            assert!(!disk_mount(disk, b"/dev/disk4s1", local | flag as u32));
        }
        for path in [
            "/",
            DATA,
            "/System/Volumes/Preboot",
            "/Volumes/.timemachine",
        ] {
            assert!(!disk_mount(Path::new(path), b"/dev/disk3s2", local));
        }
        for path in ["/dev", "/Volumes", "/home", "/net", "/Network", "/.hidden"] {
            assert!(!startup_dir(Path::new(path)));
        }
        for path in ["/Users", "/Library", "/Applications", "/opt", "/Projects"] {
            let backing = Path::new(DATA).join(&path[1..]);
            assert!(startup_dir(Path::new(path)));
            assert_eq!(scope::visible_path(&backing), Path::new(path));
        }
    }
}
