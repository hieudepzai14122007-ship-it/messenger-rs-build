//! Files the app keeps between runs, all in the per-user data folder:
//! `session.json` (Facebook cookies, readable only by the user), `device.txt`
//! (random install id), `cache.json` (the chat list and recent messages, so
//! the app opens with them) and `e2ee/` (the encrypted-chat device keys and
//! the messages of encrypted chats, which the server does not keep). The log file
//! next to them is opened by `main.rs`.
//!
//! `cache.json` and the `e2ee/` files are also encrypted (AES-256-GCM) with a key kept in the
//! system keychain (macOS Keychain, Windows Credential Manager, the Secret
//! Service on Linux), so a copy of the folder alone (a backup, another program
//! reading files) does not give away the chat keys or messages. Where there is
//! no keychain they are written as before, readable only by the user.

use std::fs;
use std::io::Write;
use std::path::PathBuf;

use anyhow::{Context, Result};

use crate::proto::http::Cookies;

pub(crate) fn data_dir() -> Result<PathBuf> {
    let dir = dirs::data_local_dir()
        .context("no data folder on this system")?
        .join("messenger-native");
    fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    make_private_dir(&dir);
    Ok(dir)
}

/// Make a folder only the current user can open (0700 on Unix), so the log,
/// the downloaded photos and the voice clips inside it are private too. On
/// Windows the per-user AppData folder already is.
pub fn make_private_dir(dir: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let private = fs::metadata(dir).is_ok_and(|m| m.permissions().mode() & 0o077 == 0);
        if !private && let Err(e) = fs::set_permissions(dir, fs::Permissions::from_mode(0o700)) {
            tracing::warn!(error = %e, dir = %dir.display(), "could not make the folder private");
        }
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// Write a file only the current user can read (0600 on Unix; on Windows the
/// per-user AppData folder is already private).
pub(crate) fn write_private(path: &PathBuf, data: &[u8]) -> Result<()> {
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

/// Start of a file encrypted by [`seal`]; anything else is plain JSON (files
/// from before, or written where there is no keychain).
const SEALED_MAGIC: &[u8] = b"MNSEAL1\0";
const KEYCHAIN_SERVICE: &str = "messenger-native";
const KEYCHAIN_ACCOUNT: &str = "encrypted-chat-storage-key";

/// The key for the `e2ee/` files, read from (or, the first time, put in) the
/// system keychain once per run. `None`: no usable keychain.
///
/// Call it off the async runtime: the keychain is asked synchronously. The key
/// is never deleted, not even on log out: a write made with a cached key must
/// stay readable.
fn storage_key() -> Option<[u8; 32]> {
    static KEY: std::sync::OnceLock<Option<[u8; 32]>> = std::sync::OnceLock::new();
    *KEY.get_or_init(load_or_create_storage_key)
}

fn load_or_create_storage_key() -> Option<[u8; 32]> {
    // Tests never touch the keychain of the person running them.
    if cfg!(test) {
        return None;
    }
    let entry = match keyring::Entry::new(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT) {
        Ok(entry) => entry,
        Err(e) => {
            tracing::warn!(error = %e, "no system keychain: encrypted-chat files stay unencrypted on disk");
            return None;
        }
    };
    match entry.get_secret() {
        Ok(secret) => match <[u8; 32]>::try_from(secret.as_slice()) {
            Ok(key) => Some(key),
            Err(_) => {
                tracing::warn!("the keychain entry for the encrypted-chat files is not a key");
                None
            }
        },
        Err(keyring::Error::NoEntry) => {
            let mut key = [0u8; 32];
            rand::fill(&mut key);
            // Only trust the key once the keychain gives it back.
            let stored = entry
                .set_secret(&key)
                .and_then(|()| entry.get_secret())
                .map(|back| back == key);
            match stored {
                Ok(true) => Some(key),
                Ok(false) => {
                    tracing::warn!("the keychain did not keep the encrypted-chat files key");
                    None
                }
                Err(e) => {
                    tracing::warn!(error = %e, "could not put the encrypted-chat files key in the keychain");
                    None
                }
            }
        }
        Err(e) => {
            tracing::warn!(error = %e, "could not read the encrypted-chat files key from the keychain");
            None
        }
    }
}

/// `data` encrypted for the file `name` when there is a key, else as is.
fn seal(key: Option<&[u8; 32]>, name: &str, data: &[u8]) -> Vec<u8> {
    use aes_gcm::aead::{Aead, KeyInit, Payload};
    let Some(key) = key else {
        return data.to_vec();
    };
    let mut nonce = [0u8; 12];
    rand::fill(&mut nonce);
    let ciphertext = aes_gcm::Aes256Gcm::new(key.into())
        .encrypt(
            &nonce.into(),
            Payload {
                msg: data,
                aad: name.as_bytes(),
            },
        )
        .expect("AES-GCM encryption of a file cannot fail");
    [SEALED_MAGIC, &nonce, &ciphertext].concat()
}

/// The text of a file written by [`seal`]. A sealed file without its key is an
/// error, never "empty": the caller must not take it for a missing file and
/// start over, which would delete the chats.
fn unseal(key: Option<&[u8; 32]>, name: &str, data: Vec<u8>) -> Result<String> {
    use aes_gcm::aead::{Aead, KeyInit, Payload};
    let Some(body) = data.strip_prefix(SEALED_MAGIC) else {
        return String::from_utf8(data).context("the file is not text");
    };
    let key = key.context(
        "the encrypted chats are locked with a key in the system keychain, which \
         could not be read; unlock the keychain and restart, or log out to start over",
    )?;
    anyhow::ensure!(body.len() > 12, "the file is cut short");
    let (nonce, ciphertext) = body.split_at(12);
    let nonce: [u8; 12] = nonce.try_into().expect("12 bytes");
    let plain = aes_gcm::Aes256Gcm::new(key.into())
        .decrypt(
            &nonce.into(),
            Payload {
                msg: ciphertext,
                aad: name.as_bytes(),
            },
        )
        .map_err(|_| {
            anyhow::anyhow!(
                "the encrypted chats do not open with the key in the system keychain; \
                 log out to start over"
            )
        })?;
    String::from_utf8(plain).context("the file is not text")
}

fn read_sealed(path: &PathBuf, name: &str) -> Result<Option<String>> {
    match fs::read(path) {
        Ok(data) => unseal(storage_key().as_ref(), name, data)
            .with_context(|| format!("reading {}", path.display()))
            .map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(anyhow::Error::new(e).context(format!("reading {}", path.display()))),
    }
}

fn write_sealed(path: &PathBuf, name: &str, text: &str) -> Result<()> {
    write_sealed_with(storage_key().as_ref(), path, name, text)
}

/// A keychain that does not answer this time must not turn a sealed file into
/// a plain one: the write fails, and the sealed file stays as it is.
fn write_sealed_with(key: Option<&[u8; 32]>, path: &PathBuf, name: &str, text: &str) -> Result<()> {
    anyhow::ensure!(
        key.is_some() || !is_sealed(path)?,
        "{} is locked with a key in the system keychain, which could not be read",
        path.display()
    );
    write_private(path, &seal(key, name, text.as_bytes()))
}

fn is_sealed(path: &PathBuf) -> Result<bool> {
    use std::io::Read;
    let file = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    let mut start = Vec::new();
    file.take(SEALED_MAGIC.len() as u64)
        .read_to_end(&mut start)?;
    Ok(start == SEALED_MAGIC)
}

fn history_name(thread: i64) -> String {
    format!("history/{thread}")
}

/// Bumped each time the cache is deleted (log out), under this lock: a save
/// started before is dropped instead of bringing the cache back.
static CACHE_GENERATION: std::sync::Mutex<u64> = std::sync::Mutex::new(0);

fn cache_lock() -> std::sync::MutexGuard<'static, u64> {
    CACHE_GENERATION
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The current generation of the cache.
pub fn cache_generation() -> u64 {
    *cache_lock()
}

/// The cache of the chat list and recent messages (`cache.json`), as JSON.
/// Sealed like the `e2ee/` files: it holds messages.
pub fn load_cache() -> Result<Option<String>> {
    read_sealed(&data_dir()?.join("cache.json"), "cache")
}

/// Write the cache, unless it was deleted since `generation`.
pub fn save_cache(generation: u64, json: &str) -> Result<()> {
    let current = cache_lock();
    if *current != generation {
        return Ok(());
    }
    write_sealed(&data_dir()?.join("cache.json"), "cache", json)
}

pub fn delete_cache() -> Result<()> {
    let mut generation = cache_lock();
    *generation += 1;
    match fs::remove_file(data_dir()?.join("cache.json")) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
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

/// This computer's encrypted-chat device (keys and sessions), as JSON.
pub fn load_e2ee_device() -> Result<Option<String>> {
    read_sealed(&e2ee_dir()?.join("device.json"), "device")
}

/// Write the device, unless the files were deleted since `generation`.
pub fn save_e2ee_device(generation: u64, json: &str) -> Result<()> {
    let current = e2ee_lock();
    if *current != generation {
        return Ok(());
    }
    write_sealed(&e2ee_dir()?.join("device.json"), "device", json)
}

/// Move a damaged device file out of the way (it goes with the others on log out).
pub fn set_aside_e2ee_device() -> Result<()> {
    let _current = e2ee_lock();
    let path = e2ee_dir()?.join("device.json");
    fs::rename(&path, path.with_extension("damaged"))
        .with_context(|| format!("moving {} aside", path.display()))
}

/// This computer's device in the encrypted chat backup (restored with the
/// Messenger PIN), as JSON.
pub fn load_e2ee_backup() -> Result<Option<String>> {
    read_sealed(&e2ee_dir()?.join("backup.json"), "backup")
}

/// Write the backup device, unless the files were deleted since `generation`.
pub fn save_e2ee_backup(generation: u64, json: &str) -> Result<()> {
    let current = e2ee_lock();
    if *current != generation {
        return Ok(());
    }
    write_sealed(&e2ee_dir()?.join("backup.json"), "backup", json)
}

/// Forget the backup device (the backup was reset or deleted).
pub fn delete_e2ee_backup() -> Result<()> {
    let _current = e2ee_lock();
    match fs::remove_file(e2ee_dir()?.join("backup.json")) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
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
        if let Some(json) = read_sealed(&path, &history_name(thread))? {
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
    write_sealed(&path, &history_name(thread), json)
}

/// Delete a chat's kept encrypted messages (the chat was deleted).
pub fn delete_e2ee_history(thread: i64) -> Result<()> {
    let _generation = e2ee_lock();
    match fs::remove_file(e2ee_dir()?.join("history").join(format!("{thread}.json"))) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_files_round_trip_and_stay_bound_to_their_name() {
        let key = [7u8; 32];
        let sealed = seal(Some(&key), "device", b"{\"a\":1}");
        assert!(sealed.starts_with(SEALED_MAGIC));
        assert!(!sealed.windows(5).any(|w| w == b"\"a\":1"));
        assert_eq!(
            unseal(Some(&key), "device", sealed.clone()).unwrap(),
            "{\"a\":1}"
        );
        // Another file's name, another key, no key, a cut: all refused, never empty.
        assert!(unseal(Some(&key), "history/5", sealed.clone()).is_err());
        assert!(unseal(Some(&[8; 32]), "device", sealed.clone()).is_err());
        assert!(unseal(None, "device", sealed.clone()).is_err());
        assert!(unseal(Some(&key), "device", sealed[..sealed.len() - 1].to_vec()).is_err());
    }

    #[test]
    fn a_sealed_file_is_never_replaced_by_a_plain_one() {
        let dir = std::env::temp_dir().join(format!("mn-sealed-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("device.json");
        // No keychain at all: plain, again and again.
        write_sealed_with(None, &path, "device", "{}").unwrap();
        write_sealed_with(None, &path, "device", "{\"a\":1}").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"{\"a\":1}");
        // Once sealed, a run without the key leaves it alone.
        let key = [7u8; 32];
        write_sealed_with(Some(&key), &path, "device", "{\"a\":2}").unwrap();
        assert!(write_sealed_with(None, &path, "device", "{\"a\":3}").is_err());
        let kept = unseal(Some(&key), "device", fs::read(&path).unwrap()).unwrap();
        assert_eq!(kept, "{\"a\":2}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn plain_files_still_open_and_no_key_writes_plain() {
        assert_eq!(
            unseal(Some(&[1; 32]), "device", b"{}".to_vec()).unwrap(),
            "{}"
        );
        assert_eq!(unseal(None, "device", b"{}".to_vec()).unwrap(), "{}");
        assert_eq!(seal(None, "device", b"{}"), b"{}");
    }
}
