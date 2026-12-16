//! Files the app keeps between runs, all in the per-user data folder:
//! `session.json` (Facebook cookies, readable only by the user), `device.txt`
//! (random install id) and `e2ee/` (the encrypted-chat device keys and the
//! messages of encrypted chats, which the server does not keep). The log file
//! next to them is opened by `main.rs`.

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

/// Bumped each time the encrypted-chat files are deleted, under this lock:
/// writes made for an earlier generation are dropped instead of bringing the
/// files back after a logout.
static E2EE_GENERATION: std::sync::Mutex<u64> = std::sync::Mutex::new(0);

fn e2ee_lock() -> std::sync::MutexGuard<'static, u64> {
    E2EE_GENERATION
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The current generation of the encrypted-chat files.
pub fn e2ee_generation() -> u64 {
    *e2ee_lock()
}

fn e2ee_dir() -> Result<PathBuf> {
    let dir = data_dir()?.join("e2ee");
    fs::create_dir_all(dir.join("history"))
        .with_context(|| format!("creating {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }
    Ok(dir)
}

fn read_optional(path: &PathBuf) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(anyhow::Error::new(e).context(format!("reading {}", path.display()))),
    }
}

/// This computer's encrypted-chat device (keys and sessions), as JSON.
pub fn load_e2ee_device() -> Result<Option<String>> {
    read_optional(&e2ee_dir()?.join("device.json"))
}

/// Write the device, unless the files were deleted since `generation`.
pub fn save_e2ee_device(generation: u64, json: &str) -> Result<()> {
    let current = e2ee_lock();
    if *current != generation {
        return Ok(());
    }
    write_private(&e2ee_dir()?.join("device.json"), json.as_bytes())
}

/// The kept messages of every encrypted chat, as JSON per chat.
pub fn load_e2ee_history() -> Result<Vec<(i64, String)>> {
    let dir = e2ee_dir()?.join("history");
    let mut out = Vec::new();
    for entry in fs::read_dir(&dir).with_context(|| format!("reading {}", dir.display()))? {
        let path = entry?.path();
        let Some(thread) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_suffix(".json"))
            .and_then(|n| n.parse::<i64>().ok())
        else {
            continue;
        };
        if let Some(json) = read_optional(&path)? {
            out.push((thread, json));
        }
    }
    Ok(out)
}

/// Write a chat's kept messages, unless the files were deleted since `generation`.
pub fn save_e2ee_history(generation: u64, thread: i64, json: &str) -> Result<()> {
    let current = e2ee_lock();
    if *current != generation {
        return Ok(());
    }
    let path = e2ee_dir()?.join("history").join(format!("{thread}.json"));
    write_private(&path, json.as_bytes())
}

/// A decrypted photo or file from an encrypted chat, kept so it is
/// downloaded once (in `e2ee/media`, deleted with the rest on log out).
pub fn load_e2ee_media(name: &str) -> Option<Vec<u8>> {
    fs::read(e2ee_dir().ok()?.join("media").join(name)).ok()
}

/// Keep a decrypted file, unless the files were deleted since `generation`.
pub fn save_e2ee_media(generation: u64, name: &str, data: &[u8]) -> Result<PathBuf> {
    let current = e2ee_lock();
    anyhow::ensure!(*current == generation, "logged out meanwhile");
    let dir = e2ee_dir()?.join("media");
    fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let path = dir.join(name);
    write_private(&path, data)?;
    Ok(path)
}

/// Forget the encrypted-chat device and every kept encrypted message.
pub fn delete_e2ee() -> Result<()> {
    let mut generation = e2ee_lock();
    *generation += 1;
    match fs::remove_dir_all(data_dir()?.join("e2ee")) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}
