use super::{Pair, Store, bytes, decode, reject_newer};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, io};

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Reminder {
    pub id: String,
    pub at: u64,
    pub text: String,
}

const REMINDERS: Pair = Pair {
    name: "reminders",
    ext: "json",
    title: "便签提醒",
    limit: 1 << 20,
    check: |raw| {
        reject_newer(raw)?;
        let entries: Vec<Reminder> = decode(raw)?;
        let mut ids = HashSet::new();
        if entries.iter().any(|r| {
            r.id.is_empty()
                || r.id.len() > 256
                || r.text.trim().is_empty()
                || r.text.chars().count() > 160
                || r.at == 0
                || r.at > 253_402_300_799
                || !ids.insert(&r.id)
        }) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(())
    },
};
impl Store {
    pub fn load_reminders(&self) -> Result<(Vec<Reminder>, String), String> {
        let (raw, warning) = REMINDERS.load(self)?;
        let values = raw
            .as_deref()
            .map(decode)
            .transpose()
            .map_err(|_| "提醒数据损坏")?;
        Ok((values.unwrap_or_default(), warning))
    }
    pub fn save_reminders(&self, entries: &[Reminder]) -> io::Result<()> {
        REMINDERS.save(self, &bytes(entries)?)
    }
}
