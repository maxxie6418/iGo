//! One owner per user profile. A stale PID by itself never means a process
//! is live: first acquire the file lock, then verify the other executable.
use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt},
    path::Path,
    thread,
    time::Duration,
};

pub struct Endpoint {
    _lock: File,
    pub(super) login: bool,
}

const LOCK_ERROR: &str = "无法核对 iGo 数据目录的使用状态";

impl Endpoint {
    #[cfg(test)]
    #[allow(dead_code)]
    pub fn open(instance: &str) -> Result<Option<Self>, String> {
        Self::acquire(&std::env::temp_dir(), instance, false)
    }

    pub fn launch(instance: &str, login: bool) -> Result<Option<Self>, String> {
        let store = crate::storage::Store::local()?;
        Self::acquire(store.root(), instance, login)
    }

    fn acquire(root: &Path, instance: &str, login: bool) -> Result<Option<Self>, String> {
        if instance.is_empty()
            || !instance
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err("无效的实例名称".into());
        }
        fs::create_dir_all(root).map_err(|_| LOCK_ERROR)?;
        // Never truncate a running owner's record or follow a link. Keep the
        // lock file in place across exits to avoid races on a replaced inode.
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(root.join(format!(".{instance}.lock")))
            .map_err(|_| LOCK_ERROR)?;
        let meta = file.metadata().map_err(|_| LOCK_ERROR)?;
        // SAFETY: geteuid takes no arguments and has no preconditions.
        if !meta.is_file() || meta.nlink() != 1 || meta.uid() != unsafe { libc::geteuid() } {
            return Err(LOCK_ERROR.into());
        }
        match file.try_lock() {
            Ok(()) => {
                file.write_all_at(&std::process::id().to_ne_bytes(), 0)
                    .map_err(|_| LOCK_ERROR)?;
                Ok(Some(Self { _lock: file, login }))
            }
            Err(TryLockError::WouldBlock) if login => Ok(None),
            Err(TryLockError::WouldBlock) => {
                wake(&file)?;
                Ok(None)
            }
            Err(TryLockError::Error(_)) => Err(LOCK_ERROR.into()),
        }
    }
}

fn wake(file: &File) -> Result<(), String> {
    let ours = std::env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(|_| LOCK_ERROR)?;
    for _ in 0..40 {
        let mut bytes = [0u8; 4];
        if file.read_exact_at(&mut bytes, 0).is_ok() {
            let pid = libc::pid_t::from_ne_bytes(bytes);
            if pid > 0
                && let Some(other) =
                    NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
                && let Some(path) = other.executableURL().and_then(|url| url.to_file_path())
            {
                if fs::canonicalize(path).map_err(|_| LOCK_ERROR)? != ours {
                    return Err("另一目录的 iGo 正在运行，请先用 ⌘Q 退出再启动此版本".into());
                }
                if other.isFinishedLaunching()
                    && other.activateWithOptions(NSApplicationActivationOptions::ActivateAllWindows)
                {
                    return Ok(());
                }
            }
        }
        thread::sleep(Duration::from_millis(25));
    }
    Err("iGo 正在启动或尚未响应，请稍后重试".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_does_not_wake_a_busy_profile_and_stale_locks_are_reusable() {
        let root = std::env::temp_dir();
        let instance = format!("igo-lock-test-{}", std::process::id());
        let acquire = || Endpoint::acquire(&root, &instance, true).unwrap();
        let owner = acquire().unwrap();
        assert!(acquire().is_none());
        drop(owner);
        assert!(acquire().is_some());
        fs::remove_file(root.join(format!(".{instance}.lock"))).unwrap();
    }
}
