//! Files the app keeps between runs, all in the per-user data folder:
//! `session.json` (Facebook cookies, readable only by the user) and `device.txt`
//! (random install id). The log file next to them is opened by `main.rs`.

use std::fs;
use std::io::Write;
use std::path::PathBuf;

use anyhow::{Context, Result};

use crate::proto::http::Cookies;

pub(super) fn data_dir() -> Result<PathBuf> {
    let dir = dirs::data_local_dir()
        .context("no data folder on this system")?
        .join("messenger-native");
    fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    Ok(dir)
}

/// Write a file only the current user can read (0600 on Unix; on Windows the
/// per-user AppData folder is already private).
fn write_private(path: &PathBuf, data: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts
            .open(&tmp)
            .with_context(|| format!("writing {}", tmp.display()))?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

pub fn load_cookies() -> Result<Option<Cookies>> {
    let path = data_dir()?.join("session.json");
    match fs::read_to_string(&path) {
        Ok(s) => Ok(Some(Cookies::from_json(&s)?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub fn save_cookies(c: &Cookies) -> Result<()> {
    write_private(&data_dir()?.join("session.json"), c.to_json().as_bytes())
}

pub fn delete_cookies() -> Result<()> {
    match fs::remove_file(data_dir()?.join("session.json")) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// Stable random device id for this install. Uses the server-provided id when the
/// page has one.
pub fn device_id(from_page: Option<&str>) -> String {
    if let Some(id) = from_page.filter(|s| !s.is_empty()) {
        return id.to_string();
    }
    let Ok(dir) = data_dir() else {
        return uuid::Uuid::new_v4().to_string();
    };
    let path = dir.join("device.txt");
    if let Ok(s) = fs::read_to_string(&path)
        && uuid::Uuid::parse_str(s.trim()).is_ok()
    {
        return s.trim().to_string();
    }
    let id = uuid::Uuid::new_v4().to_string();
    let _ = write_private(&path, id.as_bytes());
    id
}
