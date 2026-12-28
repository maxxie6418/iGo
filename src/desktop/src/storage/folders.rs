//! The original app favorite list remains authoritative for membership.
//! Store only directory references, display labels, and a mixed ordering here.
use super::{Pair, Store, bytes, decode, reject_newer};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    io,
    path::Path,
};

#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FolderBook {
    folders: BTreeMap<String, String>,
    order: Vec<String>,
}
const BOOK: Pair = Pair {
    name: "folder-favorites",
    ext: "json",
    title: "文件夹收藏",
    limit: 1 << 20,
    check: |raw| {
        reject_newer(raw)?;
        let book: FolderBook = decode(raw)?;
        let ids: HashSet<_> = book.order.iter().collect();
        if ids.len() != book.order.len()
            || book.folders.iter().any(|(key, label)| {
                !ids.contains(key)
                    || !label_ok(label)
                    || !key
                        .strip_prefix("folder:")
                        .is_some_and(|p| Path::new(p).is_absolute() && !p.contains('\0'))
            })
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(())
    },
};
fn label_ok(label: &str) -> bool {
    label.chars().count() <= 60 && !label.chars().any(char::is_control)
}
impl Store {
    pub fn load_folders(&self) -> Result<(FolderBook, String), String> {
        let (raw, warning) = BOOK.load(self)?;
        let book = raw
            .as_deref()
            .map(decode)
            .transpose()
            .map_err(|_| "无法读取文件夹收藏")?;
        Ok((book.unwrap_or_default(), warning))
    }
    pub fn save_folders(&self, book: &FolderBook) -> io::Result<()> {
        BOOK.save(self, &bytes(book)?)
    }
}
impl FolderBook {
    pub fn path(&self, id: &str) -> Option<&str> {
        self.folders.get_key_value(id)?.0.strip_prefix("folder:")
    }
    pub fn label(&self, id: &str) -> Option<&str> {
        let name = self.folders.get(id)?;
        if !name.is_empty() {
            return Some(name);
        }
        let path = self.path(id)?;
        Some(
            Path::new(path)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(path),
        )
    }
    pub fn find(&self, path: &str) -> Option<&str> {
        let key = format!("folder:{path}");
        self.folders.get_key_value(&key).map(|(k, _)| k.as_str())
    }
    pub fn ids(&self) -> &[String] {
        &self.order
    }
    pub fn reconcile(&mut self, apps: &[String]) {
        let mut remaining: HashSet<_> = apps.iter().collect();
        self.order
            .retain(|id| self.folders.contains_key(id) || remaining.remove(id));
        self.order
            .extend(apps.iter().filter(|id| remaining.remove(id)).cloned());
    }
    pub fn move_item(&mut self, id: &str, delta: i32) -> bool {
        let Some(idx) = self.order.iter().position(|s| s == id) else {
            return false;
        };
        let to = idx
            .saturating_add_signed(delta as isize)
            .min(self.order.len() - 1);
        if idx == to {
            return false;
        }
        let target = self.order.remove(idx);
        self.order.insert(to, target);
        true
    }
    pub fn rename(&mut self, id: &str, name: &str) -> Result<(), &'static str> {
        let name = name.trim();
        if !label_ok(name) {
            return Err("请使用不超过 60 个字符的单行名称");
        }
        *self.folders.get_mut(id).ok_or("收藏已移除")? = name.into();
        Ok(())
    }
    pub fn remove(&mut self, id: &str) -> bool {
        if self.folders.remove(id).is_none() {
            return false;
        }
        self.order.retain(|old| old != id);
        true
    }
    pub fn put(&mut self, path: &Path, replace: Option<&str>) -> Result<(), &'static str> {
        let key = format!("folder:{}", path.to_str().ok_or("无法识别文件夹路径")?);
        if self.folders.contains_key(&key) && replace != Some(&key) {
            return Err("已收藏该文件夹");
        }
        let label = if let Some(old) = replace {
            let slot = self
                .order
                .iter_mut()
                .find(|id| *id == old)
                .ok_or("收藏已移除")?;
            let label = self.folders.remove(old).ok_or("收藏已移除")?;
            *slot = key.clone();
            label
        } else {
            self.order.push(key.clone());
            String::new()
        };
        self.folders.insert(key, label);
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mix_and_repair_without_modifying_older_app_favorites() {
        let root = std::env::temp_dir();
        let a = root.join("a/work");
        let b = root.join("b/work");
        let mut book = FolderBook::default();
        let apps = ["one".to_owned(), "two".to_owned()];
        book.reconcile(&apps);
        book.put(&a, None).unwrap();
        book.put(&b, None).unwrap();
        assert!(book.put(&a, None).is_err());
        let id = book.find(a.to_str().unwrap()).unwrap().to_owned();
        assert!(book.move_item(&id, -2));
        book.rename(&id, "项目").unwrap();
        assert!(book.put(&b, Some(&id)).is_err());
        assert_eq!(book.label(&id), Some("项目"));
        book.put(&root.join("new"), Some(&id)).unwrap();
        book.reconcile(&["one".into(), "three".into()]);
        assert_eq!(book.label(&book.ids()[0]), Some("项目"));
        assert_eq!(book.ids()[1], "one");
        assert_eq!(book.ids()[3], "three");
        assert_eq!(apps, ["one", "two"]);
    }
}
