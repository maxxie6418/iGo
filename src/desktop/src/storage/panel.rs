//! User-controlled panel settings and the note live outside settings.json.
//! Older releases can continue to read and write their own documents.
use super::{Store, bytes, decode, read_file, reject_newer, replace};
use serde::{Deserialize, Serialize};
#[cfg(target_os = "macos")]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
#[cfg(windows)]
use std::os::windows::{
    fs::{MetadataExt, OpenOptionsExt},
    io::AsRawHandle,
};
use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
};
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
    GetFileInformationByHandle,
};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Engine {
    #[default]
    Google,
    Bing,
    Baidu,
    DuckDuckGo,
}
impl Engine {
    pub fn label(self) -> &'static str {
        match self {
            Self::Google => "Google",
            Self::Bing => "必应",
            Self::Baidu => "百度",
            Self::DuckDuckGo => "DuckDuckGo",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Panel {
    pub apps: bool,
    pub files: bool,
    pub translation: bool,
    pub chat: bool,
    pub note: bool,
    pub bottom: bool,
    // A missing field in a legacy panel means single toolbar, even for bottom placement.
    #[serde(default)]
    pub status: bool,
    pub engine: Engine,
}
impl Default for Panel {
    fn default() -> Self {
        Self {
            apps: true,
            files: true,
            translation: true,
            chat: true,
            note: true,
            bottom: false,
            status: true,
            engine: Engine::default(),
        }
    }
}

fn panel(raw: &[u8]) -> io::Result<Panel> {
    reject_newer(raw)?;
    let value: Panel = decode(raw)?;
    if (value.bottom && value.status)
        || !(value.apps || value.files || value.translation || value.chat || value.note)
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(value)
}

/// Window geometry is independent of the RTF and paragraph metadata.
/// Sizes are logical, positions physical so negative monitor origins work.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DeskPreferences {
    pub open: bool,
    pub front: bool,
    pub position: Option<[i32; 2]>,
    pub size: Option<[u32; 2]>,
    pub edge: i8,
}

// A separate document lets an older release continue reading its strict panel.json.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Interaction {
    pub desk: DeskPreferences,
    pub show_paths: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub compact_files: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub smart_search: bool,
    pub show_dock: bool,
    pub show_menu_bar: bool,
    pub search_hints: bool,
    pub frost: bool,
    pub pin_tab: bool,
    pub hotkey: Option<String>,
    pub keys: [String; 7],
    pub prefixes: [String; 5],
    // Preserve the original five-element array, including the dormant chat binding.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note_prefix: Option<String>,
}
impl Default for Interaction {
    fn default() -> Self {
        Self {
            desk: DeskPreferences::default(),
            show_paths: true,
            compact_files: false,
            smart_search: false,
            show_dock: true,
            show_menu_bar: true,
            search_hints: true,
            frost: true,
            pin_tab: false,
            hotkey: None,
            keys: ["F1", "F5", "Tab", "F6", "Shift+F6", "Alt+Enter", "Alt+P"].map(String::from),
            prefixes: ["/", "//", "#", "@", ":"].map(String::from),
            note_prefix: None,
        }
    }
}
#[path = "folders.rs"]
pub mod folders;

const INTERACTION: Pair = Pair {
    name: "interaction",
    ext: "json",
    title: "交互偏好",
    limit: 4096,
    check: |raw| {
        reject_newer(raw)?;
        decode::<Interaction>(raw).map(drop)
    },
};
const PANEL: Pair = Pair {
    name: "panel",
    ext: "json",
    title: "功能设置",
    limit: 4096,
    check: |raw| panel(raw).map(drop),
};
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Marks {
    pub next: u64,
    pub anchors: Vec<(usize, u64, String)>,
    pub pin: Option<String>,
    pub label: String,
    pub quick: bool,
}
const MARKS: Pair = Pair {
    name: "note-marks",
    ext: "json",
    title: "便签标记",
    limit: 16 << 20,
    check: |raw| {
        reject_newer(raw)?;
        decode::<Marks>(raw).map(drop)
    },
};
impl Store {
    pub fn load_marks(&self) -> Result<(Marks, String), String> {
        let (raw, warning) = MARKS.load(self)?;
        let data = raw
            .as_deref()
            .map(decode)
            .transpose()
            .map_err(|_| "便签标记损坏")?;
        Ok((data.unwrap_or_default(), warning))
    }
    pub fn save_marks(&self, value: &Marks) -> io::Result<()> {
        MARKS.save(self, &bytes(value)?)
    }
}
const NOTE: Pair = Pair {
    name: "note",
    ext: "rtf",
    title: "便签",
    limit: 16 << 20,
    check: check_rtf,
};

impl Store {
    pub fn load_interaction(&self) -> Result<(Interaction, String), String> {
        let (raw, warning) = INTERACTION.load(self)?;
        let prefs = raw
            .as_deref()
            .map(decode)
            .transpose()
            .map_err(|_| "交互偏好损坏")?;
        Ok((prefs.unwrap_or_default(), warning))
    }
    pub fn save_interaction(&self, value: &Interaction) -> io::Result<()> {
        INTERACTION.save(self, &bytes(value)?)
    }
    pub fn load_panel(&self) -> Result<(Panel, String), String> {
        let (raw, warning) = PANEL.load(self)?;
        let prefs = raw
            .as_deref()
            .map(panel)
            .transpose()
            .map_err(|_| "功能设置损坏")?;
        Ok((prefs.unwrap_or_default(), warning))
    }
    pub fn save_panel(&self, value: &Panel) -> io::Result<()> {
        PANEL.save(self, &bytes(value)?)
    }
    pub fn load_note(&self) -> Result<(Vec<u8>, String), String> {
        let (raw, warning) = NOTE.load(self)?;
        Ok((raw.unwrap_or_default(), warning))
    }
    pub fn save_note(&self, value: &[u8]) -> io::Result<()> {
        NOTE.save(self, value)
    }
}

#[path = "reminders.rs"]
mod reminders;
pub use reminders::Reminder;

// The native reader and backup rotation must accept the same text-only
// subset. A newer format is protected even when another copy is readable.
fn check_rtf(raw: &[u8]) -> io::Result<()> {
    if let Some(version) = raw.strip_prefix(br"{\rtf")
        && version.first().is_some_and(u8::is_ascii_digit)
        && (version[0] > b'1' || version.get(1).is_some_and(u8::is_ascii_digit))
    {
        return Err(io::ErrorKind::Unsupported.into());
    }
    if !crate::platform::note_common::text_rtf(raw) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

struct Pair {
    name: &'static str,
    ext: &'static str,
    title: &'static str,
    limit: u64,
    check: fn(&[u8]) -> io::Result<()>,
}
impl Pair {
    fn read(&self, path: &Path) -> io::Result<Option<Vec<u8>>> {
        #[cfg(windows)]
        for dir in path.ancestors().skip(1) {
            match dir.symlink_metadata() {
                Ok(meta) if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 => {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        #[cfg(windows)]
        let flags = FILE_FLAG_OPEN_REPARSE_POINT;
        #[cfg(target_os = "macos")]
        let flags = libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK;
        let file = match File::options().read(true).custom_flags(flags).open(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            other => other?,
        };
        let meta = file.metadata()?;
        #[cfg(target_os = "macos")]
        let linked = meta.nlink() != 1;
        #[cfg(windows)]
        let linked = {
            let mut info = BY_HANDLE_FILE_INFORMATION::default();
            // SAFETY: file owns the handle and info receives the fixed-size result.
            if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
                return Err(io::Error::last_os_error());
            }
            info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 || info.nNumberOfLinks != 1
        };
        if linked || !meta.is_file() || meta.len() > self.limit {
            return Err(io::ErrorKind::InvalidData.into());
        }
        read_file(file, self.limit).map(Some)
    }
    fn paths(&self, store: &Store) -> [PathBuf; 2] {
        ["", ".backup"].map(|suffix| {
            store
                .root
                .join(format!("{}{suffix}.{}", self.name, self.ext))
        })
    }
    fn load(&self, store: &Store) -> Result<(Option<Vec<u8>>, String), String> {
        let title = self.title;
        let mut missing = true;
        for (index, path) in self.paths(store).iter().enumerate() {
            let Some(raw) = self
                .read(path)
                .map_err(|_| format!("无法读取{title}，已保留原件"))?
            else {
                continue;
            };
            missing = false;
            match (self.check)(&raw) {
                Ok(()) => {
                    let warning = if index == 0 {
                        String::new()
                    } else {
                        format!("已从备份恢复{title}，已保留原件")
                    };
                    return Ok((Some(raw), warning));
                }
                Err(e) if e.kind() == io::ErrorKind::Unsupported => {
                    return Err(format!("{title}版本更高，请使用对应版本的 iGo"));
                }
                Err(_) => {}
            }
        }
        if missing {
            Ok((None, String::new()))
        } else {
            Err(format!("{title}损坏且没有有效备份，已保留原件"))
        }
    }
    fn save(&self, store: &Store, raw: &[u8]) -> io::Result<()> {
        if raw.len() as u64 > self.limit {
            return Err(io::ErrorKind::InvalidData.into());
        }
        (self.check)(raw)?;
        let [path, backup] = self.paths(store);
        let current = self.read(&path)?;
        let previous = self.read(&backup)?;
        // Inspect both before any write, including a damaged-file copy.
        let mut good = None;
        let mut damaged = None;
        for data in [current.as_deref(), previous.as_deref()]
            .into_iter()
            .flatten()
        {
            match (self.check)(data) {
                Ok(()) => {
                    good.get_or_insert(data);
                }
                Err(e) if e.kind() == io::ErrorKind::Unsupported => return Err(e),
                Err(_) => damaged = Some(data),
            }
        }
        if let Some(data) = damaged {
            if good.is_none() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            store.preserve_damaged(self.name, data)?;
        }
        // An unchanged, valid pair must not lose its previous version.
        if current.as_deref() == Some(raw) && previous.is_some() && damaged.is_none() {
            return Ok(());
        }
        let last = good.unwrap_or(raw);
        if previous.as_deref() != Some(last) {
            replace(&backup, last, true)?;
        }
        replace(&path, raw, true)
    }
}
