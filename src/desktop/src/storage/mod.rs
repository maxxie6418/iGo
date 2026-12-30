//! Preferences are user data. The application directory is disposable and
//! never authorizes execution. All writes are serialized by a single owner.
use igo_core::{AppEntry, SearchPolicy, Usage};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use crate::platform::window::shortcut_names;

pub const DEFAULT_POSITION: (f32, f32) = (0.5, 0.46);

#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IndexEngine {
    #[default]
    Auto,
    Standard,
    Fast,
}
impl IndexEngine {
    fn automatic(&self) -> bool {
        *self == Self::Auto
    }
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct FilePreferences {
    #[serde(skip_serializing_if = "IndexEngine::automatic")]
    pub engine: IndexEngine,
    pub enabled: bool,
    pub standard: [bool; 3],
    pub extra: Vec<PathBuf>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub all_local: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub auto_index: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub excluded: Vec<PathBuf>,
}
impl Default for FilePreferences {
    fn default() -> Self {
        Self {
            engine: IndexEngine::Auto,
            enabled: true,
            standard: [true; 3],
            extra: vec![],
            all_local: false,
            auto_index: false,
            excluded: vec![],
        }
    }
}
impl FilePreferences {
    fn unchanged(&self) -> bool {
        self == &Self::default()
    }
}

mod panel;
pub use panel::Marks;
pub use panel::Reminder;
pub use panel::folders::FolderBook;
pub use panel::{Engine, Interaction, Panel};
mod tools;
pub use tools::{CloudService, Provider, Tools};

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Preferences {
    #[serde(skip_serializing_if = "Tools::unchanged")]
    pub tools: Tools,
    pub shortcut: String,
    pub dark: bool,
    pub icons: bool,
    pub show_recent: bool,
    // The first A preview rejected unknown fields. Keep the default wire
    // representation readable by that build until the user opts out.
    #[serde(skip_serializing_if = "is_true")]
    pub hide_on_blur: bool,
    pub numbers: bool,
    // Keep the old wire format for rollback. Window placement no longer
    // uses this saved value.
    pub position: (f32, f32),
    pub usage: Usage,
    pub search: SearchPolicy,
    // Older profiles omitted the whole section for on-demand, selected folders.
    #[serde(default, skip_serializing_if = "FilePreferences::unchanged")]
    pub files: FilePreferences,
}
fn is_true(value: &bool) -> bool {
    *value
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            tools: Tools::default(),
            shortcut: shortcut_names()[0].into(),
            dark: false,
            icons: true,
            show_recent: true,
            hide_on_blur: true,
            numbers: false,
            position: DEFAULT_POSITION,
            usage: Usage::default(),
            search: SearchPolicy::default(),
            files: FilePreferences {
                all_local: true,
                auto_index: true,
                engine: IndexEngine::Standard,
                ..Default::default()
            },
        }
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document<T> {
    version: u32,
    data: T,
}

static SERIAL: AtomicU64 = AtomicU64::new(0);
fn unique(dir: &Path, prefix: &str) -> PathBuf {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    dir.join(format!(
        "{}-{}-{}-{}",
        prefix,
        std::process::id(),
        t,
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ))
}
fn bytes<T: Serialize>(data: T) -> io::Result<Vec<u8>> {
    Ok(serde_json::to_vec(&Document { version: 1, data })?)
}
fn decode<T: DeserializeOwned>(raw: &[u8]) -> io::Result<T> {
    let doc: Document<T> = serde_json::from_slice(raw)?;
    if doc.version != 1 {
        return Err(io::ErrorKind::Unsupported.into());
    }
    Ok(doc.data)
}
fn read(path: &Path, limit: u64) -> io::Result<Option<Vec<u8>>> {
    let file = match File::open(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    read_file(file, limit).map(Some)
}
fn read_file(file: File, limit: u64) -> io::Result<Vec<u8>> {
    let mut raw = vec![];
    file.take(limit + 1).read_to_end(&mut raw)?;
    if raw.len() as u64 > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(raw)
}
fn private_file(path: &Path) -> io::Result<File> {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW_ANY)
            .open(path)
    }
    #[cfg(windows)]
    File::create_new(path)
}
fn replace(path: &Path, raw: &[u8], durable: bool) -> io::Result<()> {
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(dir)?;
    let tmp = unique(dir, "writing");
    let mut f = private_file(&tmp)?;
    let result = (|| {
        f.write_all(raw)?;
        if durable {
            f.sync_all()?;
        }
        drop(f);
        if durable && fs::read(&tmp)? != raw {
            return Err(io::ErrorKind::InvalidData.into());
        }
        #[cfg(test)]
        tests::before_publish(path);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}
fn reject_newer(raw: &[u8]) -> io::Result<()> {
    // Do not overwrite a file owned by a newer release, even if its data differs.
    if let Ok(v) = serde_json::from_slice::<serde_json::Value>(raw)
        && v["version"].as_u64().is_some_and(|n| n > 1)
    {
        return Err(io::ErrorKind::Unsupported.into());
    }
    Ok(())
}

fn validated(raw: &[u8]) -> io::Result<Preferences> {
    reject_newer(raw)?;
    let p: Preferences = decode(raw)?;
    let (x, y) = p.position;
    if !(0.0..=1.0).contains(&x)
        || !(0.0..=1.0).contains(&y)
        || !shortcut_names().contains(&p.shortcut.as_str())
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(p)
}
const FLAG_LIMIT: u64 = 1024;
const PREF_LIMIT: u64 = 2 << 20;
const CACHE_LIMIT: u64 = 16 << 20;

fn valid_entries(entries: &[AppEntry]) -> bool {
    if entries.is_empty()
        || entries
            .iter()
            .any(|e| e.id.is_empty() || e.name.is_empty() || e.source.is_empty())
    {
        return false;
    }
    // Discovery already sorts by ID. Only allocate for unordered snapshots.
    if entries.windows(2).all(|pair| pair[0].id < pair[1].id) {
        return true;
    }
    let mut ids = std::collections::HashSet::new();
    entries.iter().all(|entry| ids.insert(&entry.id))
}

// macOS temp_dir() commonly starts with /var, a symlink. Use its
// canonical path so isolated writes exercise the production no-link policy.
#[cfg(test)]
pub fn test_base() -> PathBuf {
    let base = std::env::temp_dir();
    #[cfg(target_os = "macos")]
    let base = base.canonicalize().unwrap();
    base
}

const PRODUCT: &str = "iGo";
const LEGACY_PRODUCT: &str = "iSpace";
type Profile = (&'static str, PathBuf);
static LOCAL: std::sync::OnceLock<Result<Profile, String>> = std::sync::OnceLock::new();

pub(crate) fn profile_name() -> &'static str {
    LOCAL
        .get()
        .and_then(|p| p.as_ref().ok())
        .map_or(PRODUCT, |p| p.0)
}

fn data_base() -> Result<PathBuf, String> {
    #[cfg(target_os = "macos")]
    let base = std::env::home_dir().map(|p| p.join("Library/Application Support"));
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    base.filter(|p| p.is_absolute())
        .ok_or_else(|| "找不到本地应用数据目录".into())
}

// Exclude both locations from search even when the other one is active.
pub(crate) fn private_dirs() -> Vec<PathBuf> {
    let Ok(base) = data_base() else {
        return Vec::new();
    };
    [PRODUCT, LEGACY_PRODUCT]
        .map(|name| base.join(name).join("rewrite"))
        .into()
}

fn select_profile(base: &Path) -> io::Result<Profile> {
    // Never merge, move or silently reset an existing profile. A missing
    // directory is distinct from one we could not inspect.
    'profile: for name in [PRODUCT, LEGACY_PRODUCT] {
        let parent = base.join(name);
        let root = parent.join("rewrite");
        for path in [&parent, &root] {
            match fs::symlink_metadata(path) {
                Ok(meta) => {
                    #[cfg(windows)]
                    let linked = {
                        use std::os::windows::fs::MetadataExt;
                        meta.file_attributes() & 0x400 != 0
                    };
                    #[cfg(not(windows))]
                    let linked = meta.is_symlink();
                    if !meta.is_dir() || linked {
                        return Err(io::ErrorKind::InvalidInput.into());
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue 'profile,
                Err(e) => return Err(e),
            }
        }
        return Ok((name, root));
    }
    Ok((PRODUCT, base.join(PRODUCT).join("rewrite")))
}

#[derive(Clone)]
pub struct Store {
    root: PathBuf,
}
impl Store {
    #[cfg(test)]
    #[allow(dead_code)]
    pub fn isolated(root: PathBuf) -> Self {
        Self { root }
    }

    #[cfg(target_os = "macos")]
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn local() -> Result<Self, String> {
        // Bind the vault and data files to one profile for this entire launch.
        let (_, root) = LOCAL
            .get_or_init(|| {
                select_profile(&data_base()?)
                    .map_err(|_| "无法访问本地数据目录，请检查权限和文件夹类型".into())
            })
            .clone()?;
        Ok(Self { root })
    }

    fn primary(&self) -> PathBuf {
        self.root.join("settings.json")
    }
    fn previous(&self) -> PathBuf {
        self.root.join("settings.backup.json")
    }
    fn cache(&self) -> PathBuf {
        self.root.join("cache").join("applications.json")
    }
    pub fn file_cache(&self) -> PathBuf {
        self.root.join("cache").join("files.bin")
    }

    // Older builds reject unknown settings fields. Each opt-in has a
    // separate document. Backups never silently re-enable either feature.
    pub fn preview(&self) -> io::Result<bool> {
        self.flag("preview")
    }
    pub fn save_preview(&self, enabled: bool) -> io::Result<()> {
        self.save_flag("preview", enabled)
    }
    pub fn quick_restore(&self) -> io::Result<bool> {
        self.flag("quick-restore")
    }
    pub fn save_quick_restore(&self, enabled: bool) -> io::Result<()> {
        self.save_flag("quick-restore", enabled)
    }

    fn flag(&self, name: &str) -> io::Result<bool> {
        let Some(raw) = read(&self.root.join(format!("{name}.json")), FLAG_LIMIT)? else {
            return Ok(false);
        };
        reject_newer(&raw)?;
        decode(&raw)
    }
    fn save_flag(&self, name: &str, enabled: bool) -> io::Result<()> {
        let path = self.root.join(format!("{name}.json"));
        let backup = self.root.join(format!("{name}.backup.json"));
        let old = read(&path, FLAG_LIMIT)?;
        let previous = read(&backup, FLAG_LIMIT)?;
        let copies = [old.as_deref(), previous.as_deref()];
        // Check both versions before touching either copy or creating
        // recovery files, even if a future schema no longer uses a bool.
        for data in copies.into_iter().flatten() {
            reject_newer(data)?;
        }
        let raw = bytes(enabled)?;
        let mut last = None;
        for data in copies.into_iter().flatten() {
            if decode::<bool>(data).is_ok() {
                last.get_or_insert(data);
            } else {
                self.preserve_damaged(name, data)?;
            }
        }
        replace(&backup, last.unwrap_or(&raw), true)?;
        replace(&path, &raw, true)
    }

    pub fn load(&self) -> Result<(Preferences, String), String> {
        let current =
            read(&self.primary(), PREF_LIMIT).map_err(|_| "无法读取新版设置，原件未更改")?;
        if let Some(ref data) = current {
            match validated(data) {
                Ok(p) => return Ok((p, String::new())),
                Err(e) if e.kind() == io::ErrorKind::Unsupported => {
                    return Err("设置版本更高，请使用对应版本的 iGo".into());
                }
                _ => {}
            }
        }
        let backup =
            read(&self.previous(), PREF_LIMIT).map_err(|_| "无法读取设置备份，原件未更改")?;
        if let Some(data) = backup {
            let p = validated(&data)
                .map_err(|_| "设置和备份均不可用，已保留原件，请检查新版数据目录")?;
            return Ok((p, "已从上一份有效备份恢复设置，原文件已保留".into()));
        }
        if current.is_some() {
            return Err("设置损坏且没有有效备份，已保留原件，请检查新版数据目录".into());
        }
        Ok((Preferences::default(), String::new()))
    }
    fn preserve_damaged(&self, name: &str, raw: &[u8]) -> io::Result<()> {
        let mut f = private_file(&unique(&self.root, &format!("{name}.damaged")))?;
        f.write_all(raw)?;
        f.sync_all()
    }

    pub fn save(&self, p: &Preferences) -> io::Result<()> {
        let raw = bytes(p)?;
        if raw.len() as u64 > PREF_LIMIT || &validated(&raw)? != p {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if let Some(old) = read(&self.primary(), PREF_LIMIT)? {
            if raw == old {
                return Ok(());
            }
            let backup = read(&self.previous(), PREF_LIMIT)?;
            match validated(&old) {
                Ok(_) => {
                    // Protect both copies, including a newer backup left by a
                    // different build. A broken backup is retained for recovery.
                    if let Some(data) = backup
                        && let Err(e) = validated(&data)
                    {
                        if e.kind() == io::ErrorKind::Unsupported {
                            return Err(e);
                        }
                        self.preserve_damaged("settings", &data)?;
                    }
                    replace(&self.previous(), &old, true)?;
                }
                Err(e) if e.kind() == io::ErrorKind::Unsupported => return Err(e),
                Err(_) => {
                    // Recover only with a known good backup. Keep the failed bytes separately.
                    validated(&backup.ok_or(io::ErrorKind::InvalidData)?)?;
                    self.preserve_damaged("settings", &old)?;
                }
            }
        } else if let Some(backup) = read(&self.previous(), PREF_LIMIT)? {
            validated(&backup)?;
        } else {
            replace(&self.previous(), &raw, true)?;
        }
        replace(&self.primary(), &raw, true)
    }
    pub fn cached(&self) -> Option<Vec<AppEntry>> {
        let result: Vec<AppEntry> = decode(&read(&self.cache(), CACHE_LIMIT).ok()??).ok()?;
        valid_entries(&result).then_some(result)
    }
    pub fn snapshot(&self, entries: &[AppEntry]) -> io::Result<()> {
        if !valid_entries(entries) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let raw = bytes(entries)?;
        if raw.len() as u64 > CACHE_LIMIT {
            return Err(io::ErrorKind::InvalidData.into());
        }
        replace(&self.cache(), &raw, false)
    }
}
#[cfg(test)]
mod tests;
