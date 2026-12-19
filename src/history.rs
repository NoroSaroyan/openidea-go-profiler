// The private store is opt-in. Keys include the length of the project root so a
// second project can never share its prefix. A failed write leaves recents intact.
use super::{STANDARD, nonce};
use base64::Engine;
use openidea_plugin::{
    Error,
    host::{self, storage},
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub size: usize,
    pub time: u64,
    pub session: Option<String>,
    #[serde(default)]
    pub hidden: bool,
}

pub fn enabled() -> bool {
    host::setting_bool("retainProfiles") == Some(true)
}

fn prefix(root: &str) -> String {
    format!("profiles:{}:{root}:", root.len())
}

pub fn list(root: &str) -> Result<Vec<Entry>, Error> {
    let Some(value) = storage::get(&prefix(root))? else {
        return Ok(Vec::new());
    };
    serde_json::from_str(&value).map_err(|_| {
        "Cannot read the profile history index. Clear saved copies to reset it.".into()
    })
}

fn update(root: &str, entries: &[Entry]) -> Result<(), Error> {
    storage::set(
        &prefix(root),
        &serde_json::to_string(entries).map_err(|e| e.to_string())?,
    )
}

pub fn save(root: &str, name: &str, session: Option<&str>, data: &[u8]) -> Result<Entry, Error> {
    if !enabled() {
        return Err("Turn on profile retention in Go Profiler settings first.".into());
    }
    if data.is_empty()
        || data.len() > 16 << 20
        || name.is_empty()
        || name.len() > 512
        || name.chars().any(char::is_control)
    {
        return Err("Invalid profile name or size.".into());
    }
    let mut entries = list(root)?;
    let now = nonce();
    let item = Entry {
        id: now.to_string(),
        time: (now / 1_000_000) as u64,
        size: data.len(),
        name: name.to_owned(),
        session: session.map(str::to_owned),
        hidden: false,
    };
    let prefix = prefix(root);
    let key = format!("{prefix}{}", item.id);
    if entries.iter().any(|e| e.id == item.id) {
        return Err("Duplicate profile timestamp. Retry the capture.".into());
    }
    storage::set(&key, &STANDARD.encode(data))?;
    entries.insert(0, item.clone());
    let mut expired = Vec::new();
    while entries.len() > 20 || entries.iter().map(|e| e.size).sum::<usize>() > 32 << 20 {
        expired.push(entries.pop().unwrap());
    }
    if let Err(error) = update(root, &entries) {
        let _ = storage::delete(&key);
        return Err(error);
    }
    for old in expired {
        storage::delete(&format!("{prefix}{}", old.id))?;
    }
    Ok(item)
}

pub fn get(root: &str, id: &str) -> Result<(Entry, Vec<u8>), Error> {
    let missing =
        "Profile expired or missing. Refresh recent profiles or reimport the original file.";
    let item = list(root)?
        .into_iter()
        .find(|e| e.id == id)
        .ok_or(missing)?;
    let data = storage::get(&format!("{}{id}", prefix(root)))?.ok_or(missing)?;
    let bytes = STANDARD.decode(data).map_err(|_| missing)?;
    if bytes.len() != item.size {
        return Err(missing.into());
    }
    Ok((item, bytes))
}

pub fn hide(root: &str, id: &str) -> Result<(), Error> {
    let mut entries = list(root)?;
    if let Some(entry) = entries.iter_mut().find(|e| e.id == id) {
        entry.hidden = true;
    }
    update(root, &entries)
}

pub fn clear(root: &str) -> Result<(), Error> {
    let prefix = prefix(root);
    for key in storage::keys(&prefix)? {
        storage::delete(&key)?;
    }
    Ok(())
}
