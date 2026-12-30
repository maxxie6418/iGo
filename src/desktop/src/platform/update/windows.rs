//! Both Windows editions use the verified, self-contained iGo installer.
//! No subprocess is started until the user explicitly confirms installation.
use crate::platform::window::installed_command;
use std::{
    env,
    fs::File,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
};
use tempfile::TempDir;

const LOCATION: &str = "无法核对安装位置，请从发布页手动更新";
static RUNNING: AtomicBool = AtomicBool::new(false);

pub(super) struct Prepared {
    current: PathBuf,
    setup: PathBuf,
    version: String,
    portable: bool,
    // Deny writes and deletion from SHA-256 verification through CreateProcess.
    // Close this handle before TempDir tries to remove the download.
    _guard: File,
    _stage: TempDir,
}

pub(super) fn prepare(
    setup: PathBuf,
    version: &str,
    guard: File,
    stage: TempDir,
) -> Result<Prepared, String> {
    let current = env::current_exe().map_err(|_| LOCATION)?;
    let portable = installed_command()?.is_none();
    let expected = format!("iGo-v{version}-windows-x64-lite-setup.exe");
    if setup != stage.path().join(expected)
        || !current
            .file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case("iGo.exe"))
        || (portable
            && current
                .with_file_name("Uninstall.exe")
                .try_exists()
                .map_err(|_| LOCATION)?)
    {
        return Err(LOCATION.into());
    }
    Ok(Prepared {
        current,
        setup,
        version: version.into(),
        portable,
        _guard: guard,
        _stage: stage,
    })
}

fn installer(setup: &Path, current: &Path, version: &str, portable: bool) -> Command {
    let mut command = Command::new(setup);
    command.current_dir(setup.parent().expect("staged installer"));
    command
        .arg(if portable {
            "--portable-update"
        } else {
            "--update"
        })
        .arg(current)
        .arg(version);
    if portable {
        command.arg(std::process::id().to_string());
    }
    command
}

impl Prepared {
    pub(super) fn install(self) -> Result<bool, String> {
        if installed_command()?.is_none() != self.portable {
            return Err(LOCATION.into());
        }
        if RUNNING.swap(true, Ordering::AcqRel) {
            return Err("已有更新程序正在运行".into());
        }
        let mut child = installer(&self.setup, &self.current, &self.version, self.portable)
            .spawn()
            .map_err(|_| {
                RUNNING.store(false, Ordering::Release);
                "无法启动更新程序，请检查系统提示"
            })?;
        // If the wizard is cancelled the old application is still running.
        // Both modes request a normal, save-checked exit via the resident HWND.
        std::thread::spawn(move || {
            let _ = child.wait();
            drop(self);
            RUNNING.store(false, Ordering::Release);
        });
        Ok(false)
    }
}

#[test]
fn only_the_verified_installer_is_launched_with_separate_arguments() {
    let app = Path::new(r"C:\我的应用 100% & other\iGo.exe");
    let setup = Path::new(r"C:\Temp\iGo-download-a\iGo-v1.2.3-windows-x64-lite-setup.exe");
    for portable in [false, true] {
        let cmd = installer(setup, app, "1.2.3", portable);
        assert_eq!(cmd.get_program(), setup.as_os_str());
        let args: Vec<_> = cmd.get_args().collect();
        assert_eq!(
            args[0],
            if portable {
                "--portable-update"
            } else {
                "--update"
            }
        );
        assert_eq!(args[1], app.as_os_str());
        assert_eq!(args[2], "1.2.3");
        assert_eq!(args.len(), if portable { 4 } else { 3 });
        if portable {
            assert_eq!(args[3], std::process::id().to_string().as_str());
        }
    }
}
