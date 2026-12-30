//! Platform-independent application identity, search and usage rules.
use serde::{Deserialize, Serialize};

pub mod calculator;
mod catalog;
pub mod dictionary;
pub mod files;
pub use catalog::{Catalog, SearchPolicy, Usage};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum AppKind {
    Shortcut,
    Packaged,
    #[cfg(target_os = "macos")]
    Bundle,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppEntry {
    pub id: String,
    pub name: String,
    pub source: String,
    pub kind: AppKind,
}
