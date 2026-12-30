//! In-memory names from an already scoped directory walk. Search and snapshots
//! never touch the filesystem. A hit is a display candidate, not permission to
//! execute it. The platform must revalidate roots, links and access at use time.

use crate::catalog::aliases::reading;
use pinyin::ToPinyin;
use std::path::{Path, PathBuf};

mod search;
mod snapshot;
#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub path: PathBuf,
    pub is_dir: bool,
}

/// Search categories are computed from names only. Opening a hit still requires
/// the platform's independent file-type and identity checks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FileScope {
    #[default]
    All,
    Folders,
    Pdf,
    Documents,
    Images,
    Text,
    Archives,
}

impl FileScope {
    pub const OPTIONS: [Self; 7] = [
        Self::All,
        Self::Folders,
        Self::Pdf,
        Self::Documents,
        Self::Images,
        Self::Text,
        Self::Archives,
    ];

    pub fn classify(name: &str, directory: bool) -> Option<Self> {
        if directory {
            return Some(Self::Folders);
        }
        let (_, suffix) = name.rsplit_once('.')?;
        let mut ext = [0u8; 8];
        let ext = ext.get_mut(..suffix.len())?;
        ext.copy_from_slice(suffix.as_bytes());
        ext.make_ascii_lowercase();
        Some(match &*ext {
            b"pdf" => Self::Pdf,
            b"doc" | b"docx" | b"docm" | b"xls" | b"xlsx" | b"xlsm" | b"ppt" | b"pptx"
            | b"pptm" | b"odt" | b"ods" | b"odp" | b"rtf" | b"pages" | b"numbers" | b"key"
            | b"wps" | b"et" | b"dps" | b"csv" | b"tsv" => Self::Documents,
            b"png" | b"jpg" | b"jpeg" | b"gif" | b"webp" | b"bmp" | b"svg" | b"avif" | b"heic"
            | b"heif" | b"tif" | b"tiff" | b"ico" | b"psd" => Self::Images,
            b"txt" | b"md" | b"markdown" | b"log" | b"rst" => Self::Text,
            b"zip" | b"rar" | b"7z" | b"gz" | b"tgz" | b"tar" | b"bz2" | b"xz" | b"zst"
            | b"cab" | b"lz4" => Self::Archives,
            _ => return None,
        })
    }
}

impl From<bool> for FileScope {
    fn from(folders_only: bool) -> Self {
        if folders_only {
            Self::Folders
        } else {
            Self::All
        }
    }
}

#[derive(Debug, Default)]
pub struct Matches {
    pub hits: Vec<Hit>,
    pub count: usize,
    pub alternatives: usize,
}

const DIRECTORY: usize = 52;
const FOLDED: usize = DIRECTORY + 1;
const PHONETIC: usize = FOLDED + 1;
const COMMON: [&str; 6] = ["pdf", "txt", "docx", "png", "exe", "dll"];
const SUFFIX: usize = PHONETIC + 1;
const CATEGORY: usize = SUFFIX + COMMON.len();
const PLANES: usize = CATEGORY + FileScope::OPTIONS.len() - FileScope::Pdf as usize;
const MAX_LEAF: usize = 1024;
const MAX_PARENT: usize = 128 * 1024;

// Each bit represents one of 64 consecutive rows. The 16 non-ASCII planes
// only prune impossible matches. Colliding names still get a full comparison.
struct Block {
    planes: [u64; PLANES],
    key_base: u32,
}

fn signature(text: &str) -> u64 {
    let mut mask = 0;
    for b in text.bytes() {
        let bit = match b {
            b'a'..=b'z' => b - b'a',
            b'0'..=b'9' => 26 + b - b'0',
            128.. => 36 + (b & 15),
            _ => continue,
        };
        mask |= 1_u64 << bit;
    }
    mask
}

fn bits(mut mask: u64) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        if mask == 0 {
            return None;
        }
        let bit = mask.trailing_zeros() as usize;
        mask &= mask - 1;
        Some(bit)
    })
}

fn narrow(ch: char) -> char {
    match ch {
        '！'..='～' => char::from_u32(ch as u32 - 0xfee0).unwrap(),
        '。' => '.',
        _ => ch,
    }
}

fn fold(text: &str, out: &mut String) {
    out.clear();
    if text.is_ascii() {
        if !text
            .bytes()
            .any(|b| matches!(b, b' ' | b'\t'..=b'\r' | b'\\'))
        {
            out.push_str(text);
            out.make_ascii_lowercase();
            return;
        }
        out.reserve(text.len());
        for b in text.bytes() {
            match b {
                b' ' | b'\t'..=b'\r' => continue,
                b'\\' => out.push('/'),
                _ => out.push(b.to_ascii_lowercase() as char),
            }
        }
        return;
    }
    out.extend(
        text.chars()
            .filter(|c| !c.is_whitespace())
            .map(narrow)
            .flat_map(char::to_lowercase)
            .map(|c| if c == '\\' { '/' } else { c }),
    );
}

#[derive(Default)]
struct Pair {
    full: String,
    initials: String,
}

impl Pair {
    fn fill(&mut self, text: &str) -> bool {
        self.fill_mapped(text, |_, _, _| {})
    }

    fn fill_mapped(&mut self, text: &str, mut map: impl FnMut(usize, usize, usize)) -> bool {
        self.full.clear();
        self.initials.clear();
        let mut prev = ' ';
        let mut chars = text.char_indices().peekable();
        let mut han = false;
        while let Some((i, ch)) = chars.next() {
            if let Some(py) = ch.to_pinyin() {
                han = true;
                let syllable = reading(prev, ch, chars.peek().map(|&(_, c)| c), py.plain());
                self.full.push_str(syllable);
                if let Some(first) = syllable.chars().next() {
                    self.initials.push(first);
                }
            } else if ch.is_ascii_alphanumeric() {
                self.full.push(ch);
                self.initials.push(ch);
            }
            map(i, self.full.len(), self.initials.len());
            prev = ch;
        }
        han
    }
    fn get(&self) -> (&str, &str) {
        (&self.full, &self.initials)
    }
}

/// Map a literal, syllable or initial match back to UTF-8 byte offsets in the
/// original display text. This runs for visible rows only, not for the index.
pub fn match_span(text: &str, term: &str, pinyin: bool) -> Option<std::ops::Range<usize>> {
    let mut word = String::new();
    fold(term, &mut word);
    if word.is_empty() {
        return None;
    }
    if let Some(start) = text.to_ascii_lowercase().find(&word) {
        return Some(start..start + word.len());
    }
    let mut normalized = String::new();
    let mut original = Vec::new();
    for (i, ch) in text.char_indices().filter(|(_, ch)| !ch.is_whitespace()) {
        normalized.extend(
            narrow(ch)
                .to_lowercase()
                .map(|c| if c == '\\' { '/' } else { c }),
        );
        original.resize(normalized.len(), i);
    }
    let span = |key: &str, offsets: &[usize]| {
        let start = key.find(&word)?;
        let first = offsets[start];
        let last = offsets[start + word.len() - 1];
        Some(first..last + text[last..].chars().next()?.len_utf8())
    };
    if let Some(found) = span(&normalized, &original) {
        return Some(found);
    }
    if !pinyin || normalized.is_ascii() || !word.is_ascii() {
        return None;
    }
    let mut keys = Pair::default();
    let (mut full, mut initials) = (Vec::new(), Vec::new());
    if !keys.fill_mapped(&normalized, |i, n, m| {
        full.resize(n, original[i]);
        initials.resize(m, original[i]);
    }) {
        return None;
    }
    span(&keys.initials, &initials).or_else(|| span(&keys.full, &full))
}

struct Key {
    at: u32,
    full: u16,
    initials: u16,
}

#[derive(PartialEq, Eq)]
struct Group {
    parent: Box<str>,
    // The normalized lookup path is prefixes[prefix] + folded. Prefixes
    // always end at a slash, so a single search word cannot straddle them.
    folded: Box<str>,
    prefix: u16,
    end: u32,
    cold: bool,
}

fn cold(parent: &str) -> bool {
    static ROOT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let root = ROOT.get_or_init(|| {
        std::env::var("SystemRoot").unwrap_or_else(|_| String::from(r"C:\Windows"))
    });
    let mut segments = parent.split(['/', '\\']);
    for part in root.trim_end_matches(['/', '\\']).split(['/', '\\']) {
        if part.is_empty()
            || !segments
                .next()
                .is_some_and(|s| s.eq_ignore_ascii_case(part))
        {
            return false;
        }
    }
    let Some(tree) = segments.next() else {
        return false;
    };
    let mut next = |name: &str| {
        segments
            .next()
            .is_some_and(|s| s.eq_ignore_ascii_case(name))
    };
    tree.eq_ignore_ascii_case("WinSxS")
        || tree.eq_ignore_ascii_case("Installer")
        || tree.eq_ignore_ascii_case("System32") && next("DriverStore") && next("FileRepository")
        || tree.eq_ignore_ascii_case("SoftwareDistribution") && next("Download")
}

fn valid_leaf(name: &str) -> bool {
    #[cfg(windows)]
    {
        if name.ends_with([' ', '.']) || name.bytes().any(|b| b < 32 || b"\\:*?\"<>|".contains(&b))
        {
            return false;
        }
        let base = name.split('.').next().unwrap_or_default().trim_end();
        if ["con", "prn", "aux", "nul", "conin$", "conout$"]
            .iter()
            .any(|n| base.eq_ignore_ascii_case(n))
        {
            return false;
        }
        if let Some(prefix) = base.get(..3)
            && (prefix.eq_ignore_ascii_case("com") || prefix.eq_ignore_ascii_case("lpt"))
            && matches!(
                &base[3..],
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        {
            return false;
        }
    }
    name.len() <= MAX_LEAF && !matches!(name, "" | "." | "..") && !name.contains(['\0', '/'])
}

fn valid_parent(parent: &str) -> bool {
    if parent.len() > MAX_PARENT || !Path::new(parent).is_absolute() {
        return false;
    }
    #[cfg(windows)]
    {
        let p = parent.as_bytes();
        if !p[0].is_ascii_alphabetic()
            || p.get(1) != Some(&b':')
            || !matches!(p.get(2), Some(b'/' | b'\\'))
        {
            return false;
        }
        parent[3..].split_terminator(['/', '\\']).all(valid_leaf)
    }
    #[cfg(not(windows))]
    {
        parent[1..].split_terminator('/').all(valid_leaf)
    }
}

fn stem(name: &str, is_dir: bool) -> &str {
    if !is_dir
        && let Some((base, _)) = name.rsplit_once('.')
        && !base.is_empty()
    {
        base
    } else {
        name
    }
}

/// Append entries in parent order. A separate immutable index may be kept for
/// each approved root, then searched together without copying the name pool.
#[derive(Default)]
pub struct Index {
    recent: std::sync::Mutex<std::collections::VecDeque<search::Recent>>,
    names: String,
    offsets: Vec<u32>,
    groups: Vec<Group>,
    prefixes: Vec<Box<str>>,
    blocks: Vec<Block>,
    keys: Vec<Key>,
    readings: String,
    parent_bytes: usize,
    folded: String,
    pair: Pair,
}

impl Index {
    fn parent_key(&mut self, parent: &str) -> (u16, Box<str>) {
        let mut key = String::new();
        fold(parent, &mut key);
        // Nearby siblings usually share a long base. Bound both the lookup
        // effort and table overhead on trees with few repeated prefixes.
        if let Some(slash) = key.rfind('/').filter(|&i| i >= 12) {
            let (base, tail) = key.split_at(slash + 1);
            let next = self.prefixes.len();
            let existing = self
                .prefixes
                .iter()
                .enumerate()
                .rev()
                .take(8)
                .find(|(_, s)| s.as_ref() == base)
                .map(|(i, _)| i);
            if let Some(i) = existing {
                return (i as u16, tail.into());
            }
            if next < (self.groups.len() / 8 + 8).min(u16::MAX as usize) {
                self.prefixes.push(base.into());
                self.parent_bytes += base.len();
                return (next as u16, tail.into());
            }
        }
        (u16::MAX, key.into())
    }
    pub fn len(&self) -> usize {
        self.offsets.len()
    }
    pub fn is_empty(&self) -> bool {
        self.offsets.is_empty()
    }

    /// Consecutive parent runs, for the caller's root-scope check on restore.
    /// The existence, permissions and link state still need native validation.
    pub fn parents(&self) -> impl Iterator<Item = &Path> {
        self.groups.iter().map(|g| Path::new(&*g.parent))
    }

    /// Compare all source rows (including directory bits) before reusing a
    /// segment during reconciliation. Remaining search columns are derived.
    pub fn same_rows(&self, other: &Self) -> bool {
        self.offsets == other.offsets
            && self.names == other.names
            && self.groups == other.groups
            && self.prefixes == other.prefixes
            && self
                .blocks
                .iter()
                .zip(&other.blocks)
                .all(|(a, b)| a.planes[DIRECTORY] == b.planes[DIRECTORY])
    }

    /// Keep untouched groups in their original order when replacing a subtree.
    /// Callers only rebuild the small segments intersecting a change.
    pub fn copy_groups(&self, mut keep: impl FnMut(&Path) -> bool) -> Self {
        let mut copy = Self::default();
        let mut start = 0;
        for group in &self.groups {
            let parent = Path::new(&*group.parent);
            if keep(parent) {
                for i in start..group.end as usize {
                    copy.add(parent, self.name(i), self.is_dir(i));
                }
            }
            start = group.end as usize;
        }
        copy
    }

    /// Complete immutable segments have no need for growth capacity.
    pub fn compact(&mut self) {
        self.names.shrink_to_fit();
        self.offsets.shrink_to_fit();
        self.groups.shrink_to_fit();
        self.prefixes.shrink_to_fit();
        self.blocks.shrink_to_fit();
        self.keys.shrink_to_fit();
        self.readings.shrink_to_fit();
    }

    fn name(&self, i: usize) -> &str {
        let end = self
            .offsets
            .get(i + 1)
            .map_or(self.names.len(), |&v| v as usize);
        &self.names[self.offsets[i] as usize..end]
    }

    fn is_dir(&self, i: usize) -> bool {
        self.blocks[i / 64].planes[DIRECTORY] & (1 << (i % 64)) != 0
    }

    fn hit(&self, i: usize) -> Hit {
        let group = &self.groups[self.groups.partition_point(|g| g.end as usize <= i)];
        Hit {
            path: Path::new(&*group.parent).join(self.name(i)),
            is_dir: self.is_dir(i),
        }
    }

    /// Owned column capacity, without allocator overhead or temporary search results.
    pub fn allocated_bytes(&self) -> usize {
        self.names.capacity()
            + self.offsets.capacity() * size_of::<u32>()
            + self.blocks.capacity() * size_of::<Block>()
            + self.groups.capacity() * size_of::<Group>()
            + self.prefixes.capacity() * size_of::<Box<str>>()
            + self.parent_bytes
            + self.keys.capacity() * size_of::<Key>()
            + self.readings.capacity()
            + self.folded.capacity()
            + self.pair.full.capacity()
            + self.pair.initials.capacity()
    }

    /// Invalid paths are never indexed. Callers reporting source coverage can
    /// compare len() before and after adding an entry.
    pub fn add(&mut self, parent: &Path, name: &str, is_dir: bool) {
        self.recent.get_mut().unwrap().clear();
        let Some(parent) = parent.to_str() else {
            return;
        };
        if !valid_leaf(name)
            || self.len() == u32::MAX as usize
            || self.names.len() + name.len() > u32::MAX as usize
        {
            return;
        }
        let new_group = self.groups.last().is_none_or(|g| &*g.parent != parent);
        if new_group && !valid_parent(parent) {
            return;
        }
        let group_key = new_group.then(|| self.parent_key(parent));
        let i = self.len();
        let cold = if new_group {
            cold(parent)
        } else {
            self.groups.last().unwrap().cold
        };
        let needs_fold = !name.is_ascii()
            || name
                .bytes()
                .any(|b| b.is_ascii_uppercase() || b.is_ascii_whitespace() || b == b'\\');
        let normalized = if needs_fold {
            fold(name, &mut self.folded);
            &self.folded
        } else {
            name
        };
        let phonetic = !normalized.is_ascii() && self.pair.fill(stem(normalized, is_dir));
        if phonetic
            && !cold
            && self.readings.len() + self.pair.full.len() + self.pair.initials.len()
                > u32::MAX as usize
        {
            return;
        }
        if let Some((prefix, folded)) = group_key {
            self.parent_bytes += parent.len() + folded.len();
            self.groups.push(Group {
                parent: parent.into(),
                folded,
                prefix,
                end: i as u32,
                cold,
            });
        }
        self.groups.last_mut().unwrap().end += 1;
        self.offsets.push(self.names.len() as u32);
        self.names.push_str(name);
        if i.is_multiple_of(64) {
            self.blocks.push(Block {
                planes: [0; PLANES],
                key_base: self.keys.len() as u32,
            });
        }
        let block = self.blocks.last_mut().unwrap();
        let bit = 1 << (i % 64);
        if normalized != name {
            block.planes[FOLDED] |= bit;
        }
        if is_dir {
            block.planes[DIRECTORY] |= bit;
        } else {
            if let Some((_, ext)) = normalized.rsplit_once('.')
                && let Some(slot) = COMMON.iter().position(|&s| s == ext)
            {
                block.planes[SUFFIX + slot] |= bit;
            }
            if let Some(scope) = FileScope::classify(name, false) {
                block.planes[CATEGORY + scope as usize - FileScope::Pdf as usize] |= bit;
            }
        }
        let mut mask = signature(normalized);
        if phonetic {
            mask |= signature(&self.pair.full);
            if !cold {
                self.keys.push(Key {
                    at: self.readings.len() as u32,
                    full: self.pair.full.len() as u16,
                    initials: self.pair.initials.len() as u16,
                });
                self.readings.push_str(&self.pair.full);
                self.readings.push_str(&self.pair.initials);
                block.planes[PHONETIC] |= bit;
            }
        }
        for plane in bits(mask) {
            block.planes[plane] |= bit;
        }
    }
}
