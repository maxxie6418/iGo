//! Prepare a signed, same-volume replacement while the old app is still live.
use std::{
    env, fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{self, Command, Stdio},
};
use tempfile::TempDir;

const INSTALLER: &str = include_str!("install-macos.sh");
const INVALID: &str = "应用包包含链接或签名校验失败，请手动更新";

#[derive(Debug)]
pub(super) struct Prepared {
    app: PathBuf,
    stage: TempDir,
    version: String,
    proof: String,
}

fn bundle(executable: &Path) -> Option<&Path> {
    let path = executable.ancestors().nth(3)?;
    (path.extension()? == "app" && executable.ends_with("Contents/MacOS/iGo")).then_some(path)
}

pub(super) fn prepare(package: &Path, version: &str) -> Result<Prepared, String> {
    let exe = env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(|_| INVALID)?;
    let app = bundle(&exe).ok_or("请先将 iGo.app 拖到应用程序目录再更新")?;
    let stage = tempfile::Builder::new()
        .prefix(".igo-update-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(app.parent().ok_or(INVALID)?)
        .map_err(|_| "安装目录不可写，请将 iGo 拖到可写的应用程序目录")?;
    // Only the shared updater's authenticated ZIP reaches ditto.
    if !Command::new("/usr/bin/ditto")
        .args(["-x", "-k"])
        .arg(package)
        .arg(stage.path())
        .status()
        .is_ok_and(|status| status.success())
    {
        return Err("无法解压更新包，请检查剩余空间".into());
    }
    let mut result = Prepared {
        app: app.into(),
        stage,
        version: version.into(),
        proof: String::new(),
    };
    let check = result.helper().output().map_err(|_| INVALID)?;
    if !check.status.success() || check.stdout.is_empty() {
        let message = match check.status.code() {
            Some(20) => "本地词包校验失败，已停止更新",
            Some(21) => "词包目录存在链接或内容冲突，已停止更新",
            Some(22) => "无法写入应用支持目录，已停止更新",
            _ => INVALID,
        };
        return Err(message.into());
    }
    result.proof = String::from_utf8(check.stdout)
        .map_err(|_| INVALID)?
        .trim_end()
        .into();
    Ok(result)
}

impl Prepared {
    fn helper(&self) -> Command {
        let mut command = Command::new("/bin/bash");
        // No script on disk or interpolated user paths. Ignore shell startup
        // files, exported functions and a developer's toolchain search path.
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin");
        if let Some(home) = env::home_dir() {
            command.env("HOME", home);
        }
        command
            .args(["-p", "-c", INSTALLER, "iGo-update"])
            .arg(&self.app)
            .arg(self.stage.path())
            .arg(env!("CARGO_PKG_VERSION"))
            .arg(&self.version)
            .stdin(Stdio::null());
        command
    }

    pub(super) fn install(self) -> Result<bool, String> {
        self.helper()
            .arg(process::id().to_string())
            .arg(&self.proof)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "无法启动更新助手，请重试")?;
        // Only transfer cleanup after spawn. The UI will now quit normally.
        let _ = self.stage.keep();
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_bundle_executable_can_select_an_install_target() {
        assert_eq!(
            bundle(Path::new("/我的应用/iGo 2.app/Contents/MacOS/iGo")),
            Some(Path::new("/我的应用/iGo 2.app"))
        );
        assert!(bundle(Path::new("/tmp/target/release/iGo")).is_none());
        assert!(bundle(Path::new("/tmp/iGo/Contents/MacOS/iGo")).is_none());
        assert!(bundle(Path::new("/tmp/iGo.app/Contents/MacOS/other")).is_none());
    }

    #[test]
    fn dictionary_moves_only_on_confirmation_and_an_early_exit_restores_the_old_app() {
        let root = tempfile::tempdir().unwrap();
        let app = root.path().join("我的 iGo.app");
        let stage = root.path().join(".igo-update-test");
        let target = root
            .path()
            .join("Library/Application Support/iGo/dictionary");
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        for (folder, version) in [(app.clone(), "1"), (stage.join("iGo.app"), "2")] {
            let exe = folder.join("Contents/MacOS/iGo");
            fs::create_dir_all(exe.parent().unwrap()).unwrap();
            fs::write(&exe, version).unwrap();
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
            fs::write(folder.join("Contents/Info.plist"), version).unwrap();
        }
        let bundled = app.join("Contents/Resources/dictionary");
        fs::create_dir_all(&bundled).unwrap();
        fs::write(bundled.join("zh-en.isd"), b"offline").unwrap();
        let notice =
            "zh-en.isd SHA-256 8e2c7ac508139a02af859de64a4743c1f3946837279332c35ec8f5ddf20654ae\n";
        fs::write(bundled.join("NOTICE.txt"), notice).unwrap();

        // Use only fixture paths, with no Launch Services, alerts or real PIDs.
        // open -W exiting immediately (even successfully) must cause rollback.
        let mocks = r#"
            codesign() { if [[ $1 == -dv ]]; then echo Signature=adhoc; fi; }
            plutil() {
                case $2 in
                    CFBundleIdentifier) echo local.igo.rewrite ;;
                    CFBundleExecutable) echo iGo ;;
                    IGoVersion) cat "$4" ;;
                esac
            }
            open() { if [[ $1 != -n ]]; then cat "$1/Contents/Info.plist" >"$HOME/reopened"; fi; }
            osascript() { :; }
            lsof() { :; }
        "#;
        let script = format!("{mocks}\n{INSTALLER}");
        let run = || {
            let mut command = Command::new("/bin/bash");
            command
                .env_clear()
                .env("HOME", root.path())
                .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
                .args(["-p", "-c", &script, "test"])
                .arg(&app)
                .arg(&stage)
                .args(["1", "2"]);
            command
        };
        let check = run().output().unwrap();
        assert!(check.status.success(), "{check:?}");
        assert!(!target.exists());
        let proof = String::from_utf8(check.stdout).unwrap();
        let result = run()
            .args(["2147483647", proof.trim_end()])
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert_eq!(
            fs::read_to_string(root.path().join("reopened")).unwrap(),
            "1"
        );
        assert!(bundled.exists() && !stage.exists());
        assert_eq!(fs::read(target.join("zh-en.isd")).unwrap(), b"offline");
        assert_eq!(
            fs::read_to_string(target.join("NOTICE.txt")).unwrap(),
            notice
        );
    }
}
