//! Updates from this repository's GitHub releases.
//!
//! CI publishes a release for every build of `main`, tagged
//! `native-build-<number>`, with one binary per platform
//! (`messenger-native-<target>[.exe]`). The app asks GitHub for the latest
//! release, and when its build number is higher than its own, offers it. The
//! new binary is downloaded next to the running one, checked against the
//! size and SHA-256 that GitHub gives, and put in its place; it runs from the
//! next start ("Restart to update").
//!
//! Only GitHub is contacted, and nothing about the user is sent. Set
//! `MESSENGER_NO_UPDATES=1` to never check.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

/// This build's number (`MESSENGER_BUILD`, set by CI); 0 for a local build,
/// which any release replaces.
pub fn current_build() -> u64 {
    option_env!("MESSENGER_BUILD")
        .and_then(|b| b.parse().ok())
        .unwrap_or(0)
}

/// The release tag prefix CI uses.
const TAG_PREFIX: &str = "native-build-";

/// `owner/name` of the repository whose releases update the app.
fn repository() -> Option<&'static str> {
    let url = env!("CARGO_PKG_REPOSITORY");
    let path = url
        .strip_prefix("https://github.com/")?
        .trim_end_matches('/');
    (path.split('/').count() == 2).then_some(path)
}

/// The Rust target this binary was built for, as CI names its binaries.
/// `None` where CI builds nothing (no updates there).
pub fn target() -> Option<&'static str> {
    if cfg!(all(windows, target_arch = "x86_64")) {
        Some("x86_64-pc-windows-msvc")
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some("aarch64-apple-darwin")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("x86_64-unknown-linux-gnu")
    } else {
        None
    }
}

fn asset_name(target: &str) -> String {
    let ext = if target.contains("windows") {
        ".exe"
    } else {
        ""
    };
    format!("messenger-native-{target}{ext}")
}

/// Whether to look for updates at all.
pub fn enabled() -> bool {
    target().is_some()
        && repository().is_some()
        && std::env::var_os("MESSENGER_NO_UPDATES").is_none_or(|v| v.is_empty() || v == "0")
}

/// A newer build, ready to download.
#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub build: u64,
    /// What changed (the release notes).
    pub notes: String,
    url: String,
    size: u64,
    sha256: Option<[u8; 32]>,
}

#[derive(serde::Deserialize)]
struct ApiRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<ApiAsset>,
}

#[derive(serde::Deserialize)]
struct ApiAsset {
    name: String,
    browser_download_url: String,
    size: u64,
    /// `sha256:<hex>`.
    #[serde(default)]
    digest: Option<String>,
}

fn parse_sha256(digest: &str) -> Option<[u8; 32]> {
    let hex = digest.strip_prefix("sha256:")?;
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

/// The release in a `releases/latest` answer, if it is newer than `current`
/// and has a binary for `target`.
fn newer_release(json: &str, current: u64, target: &str) -> Result<Option<Release>> {
    let r: ApiRelease = serde_json::from_str(json).context("unexpected answer from GitHub")?;
    let Some(build) = r
        .tag_name
        .strip_prefix(TAG_PREFIX)
        .and_then(|n| n.parse::<u64>().ok())
    else {
        return Ok(None);
    };
    if build <= current {
        return Ok(None);
    }
    let name = asset_name(target);
    let Some(asset) = r.assets.into_iter().find(|a| a.name == name) else {
        return Ok(None);
    };
    Ok(Some(Release {
        build,
        notes: r.body.unwrap_or_default().trim().to_owned(),
        url: asset.browser_download_url,
        size: asset.size,
        sha256: asset.digest.as_deref().and_then(parse_sha256),
    }))
}

pub fn http_client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent(concat!("messenger-native/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(std::time::Duration::from_secs(15))
        .build()?)
}

/// Ask GitHub for the latest release; `Some` when it is newer than this build.
pub async fn check(http: &reqwest::Client) -> Result<Option<Release>> {
    let (Some(repo), Some(target)) = (repository(), target()) else {
        return Ok(None);
    };
    let resp = http
        .get(format!(
            "https://api.github.com/repos/{repo}/releases/latest"
        ))
        .header("Accept", "application/vnd.github+json")
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        .context("could not reach GitHub")?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        // No release published yet.
        return Ok(None);
    }
    if !resp.status().is_success() {
        bail!("GitHub answered {}", resp.status());
    }
    newer_release(&resp.text().await?, current_build(), target)
}

/// The running binary, as it was at start (on Linux the path of a replaced
/// binary reads "(deleted)" afterwards).
pub(crate) fn exe() -> Result<&'static Path> {
    static EXE: OnceLock<Option<PathBuf>> = OnceLock::new();
    EXE.get_or_init(|| std::env::current_exe().ok())
        .as_deref()
        .context("the app's own file is unknown")
}

/// Where the download goes: next to the binary, so it can be renamed over it.
fn download_path(exe: &Path) -> PathBuf {
    exe.with_file_name(".messenger-native.update")
}

/// The previous binary on Windows, which cannot be deleted while it runs.
fn old_path(exe: &Path) -> PathBuf {
    exe.with_extension("old")
}

/// Call once at start: remembers the binary's path.
pub fn init() {
    let _ = exe();
}

/// Removes what an earlier update left behind. Only for the one copy that
/// runs: another one may be downloading an update right now.
pub fn clean_up() {
    let Ok(exe) = exe() else {
        return;
    };
    let _ = std::fs::remove_file(old_path(exe));
    let _ = std::fs::remove_file(download_path(exe));
}

/// Download `release`, check it, and put it in place of the running binary.
/// `progress` gets (bytes so far, total).
pub async fn install(
    http: &reqwest::Client,
    release: &Release,
    mut progress: impl FnMut(u64, u64),
) -> Result<()> {
    let exe = exe()?;
    let tmp = download_path(exe);
    let result = async {
        let mut resp = http
            .get(&release.url)
            .send()
            .await
            .context("could not download the update")?;
        if !resp.status().is_success() {
            bail!("the download failed ({})", resp.status());
        }
        let mut file = std::fs::File::create(&tmp).with_context(|| {
            format!(
                "cannot write next to the app ({}); download it from GitHub instead",
                exe.display()
            )
        })?;
        let mut hasher = Sha256::new();
        let mut done = 0u64;
        progress(0, release.size);
        while let Some(chunk) = resp.chunk().await.context("the download stopped")? {
            done += chunk.len() as u64;
            if done > release.size {
                bail!("the download is larger than GitHub said");
            }
            hasher.update(&chunk);
            file.write_all(&chunk)?;
            progress(done, release.size);
        }
        file.sync_all()?;
        drop(file);
        if done != release.size {
            bail!("the download is incomplete");
        }
        if let Some(expected) = release.sha256
            && hasher.finalize().as_slice() != expected
        {
            bail!("the download is damaged (wrong checksum)");
        }
        replace(exe, &tmp)
    }
    .await;
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Put `new` in place of `exe`. The running app keeps its own copy open.
fn replace(exe: &Path, new: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(new, std::fs::Permissions::from_mode(0o755))?;
        std::fs::rename(new, exe).context("could not replace the app")?;
        #[cfg(target_os = "macos")]
        reseal_bundle(exe);
    }
    #[cfg(windows)]
    replace_moving_aside(exe, new)?;
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (exe, new);
        bail!("updating is not supported here");
    }
    Ok(())
}

/// Windows: a running .exe cannot be overwritten or deleted, but it can be
/// renamed.
#[cfg(any(windows, test))]
fn replace_moving_aside(exe: &Path, new: &Path) -> Result<()> {
    let old = old_path(exe);
    let _ = std::fs::remove_file(&old);
    // Still there: it is the program that runs, moved aside by an update that
    // was not restarted into. What is at `exe` does not run then, and can be
    // replaced as it is.
    let move_aside = !old.exists();
    if move_aside {
        std::fs::rename(exe, &old).context("could not move the running app aside")?;
    }
    if let Err(e) = std::fs::rename(new, exe) {
        if move_aside {
            let _ = std::fs::rename(&old, exe);
        }
        return Err(anyhow::Error::new(e).context("could not replace the app"));
    }
    Ok(())
}

/// Inside "Messenger Native.app" (the macOS installer), sign the bundle ad
/// hoc again: its seal still names the old binary.
#[cfg(target_os = "macos")]
fn reseal_bundle(exe: &Path) {
    let Some(bundle) = exe
        .ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
    else {
        return;
    };
    match std::process::Command::new("codesign")
        .args(["--force", "--deep", "--sign", "-"])
        .arg(bundle)
        .output()
    {
        Ok(out) if out.status.success() => {}
        Ok(out) => tracing::warn!(
            error = %String::from_utf8_lossy(&out.stderr),
            "could not sign the updated app"
        ),
        Err(e) => tracing::warn!(error = %e, "could not sign the updated app"),
    }
}

/// Set by "Restart to update": start the new binary once the app has closed.
static RESTART: AtomicBool = AtomicBool::new(false);

pub fn restart_on_exit() {
    RESTART.store(true, Ordering::Relaxed);
}

/// Called by `main` after the window closed and the backend stopped.
pub fn restart_if_asked() {
    if !RESTART.load(Ordering::Relaxed) {
        return;
    }
    let Ok(exe) = exe() else {
        return;
    };
    // The user clicked Restart in the open window: the new copy shows its
    // window even when this one was started hidden with the computer.
    let args: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| a != crate::desktop::autostart::BACKGROUND_ARG)
        .collect();
    if let Err(e) = std::process::Command::new(exe).args(args).spawn() {
        tracing::warn!(error = %e, "could not start the updated app");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINUX: &str = "x86_64-unknown-linux-gnu";

    fn answer(tag: &str, asset: &str) -> String {
        serde_json::json!({
            "tag_name": tag,
            "body": "Merge pull request #5\n",
            "assets": [{
                "name": asset,
                "browser_download_url": "https://github.com/o/r/releases/download/x/bin",
                "size": 1234,
                "digest": format!("sha256:{}", "ab".repeat(32)),
            }]
        })
        .to_string()
    }

    #[test]
    fn a_newer_build_with_our_binary_is_offered() {
        let json = answer(
            "native-build-42",
            "messenger-native-x86_64-unknown-linux-gnu",
        );
        let r = newer_release(&json, 41, LINUX).unwrap().unwrap();
        assert_eq!(r.build, 42);
        assert_eq!(r.notes, "Merge pull request #5");
        assert_eq!(r.size, 1234);
        assert_eq!(r.sha256, Some([0xab; 32]));

        // Local builds (0) take any release.
        assert!(newer_release(&json, 0, LINUX).unwrap().is_some());
    }

    #[test]
    fn same_or_older_builds_other_tags_and_missing_binaries_are_not() {
        let json = answer(
            "native-build-42",
            "messenger-native-x86_64-unknown-linux-gnu",
        );
        assert_eq!(newer_release(&json, 42, LINUX).unwrap(), None);
        assert_eq!(newer_release(&json, 50, LINUX).unwrap(), None);
        assert_eq!(
            newer_release(&json, 1, "x86_64-pc-windows-msvc").unwrap(),
            None
        );
        let tag = answer("native-v1.0", "messenger-native-x86_64-unknown-linux-gnu");
        assert_eq!(newer_release(&tag, 1, LINUX).unwrap(), None);
        assert!(newer_release("not json", 1, LINUX).is_err());
    }

    #[test]
    fn asset_names_and_digests() {
        assert_eq!(
            asset_name("x86_64-pc-windows-msvc"),
            "messenger-native-x86_64-pc-windows-msvc.exe"
        );
        assert_eq!(
            asset_name("aarch64-apple-darwin"),
            "messenger-native-aarch64-apple-darwin"
        );
        assert_eq!(parse_sha256("sha256:zz"), None);
        assert_eq!(parse_sha256(&format!("md5:{}", "00".repeat(32))), None);
        assert_eq!(
            repository(),
            Some("hieudepzai14122007-ship-it/messenger-rs-build")
        );
    }

    #[cfg(unix)]
    #[test]
    fn replacing_the_binary_keeps_it_runnable() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("mn-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("messenger-native");
        std::fs::write(&exe, b"old").unwrap();
        let new = download_path(&exe);
        std::fs::write(&new, b"new").unwrap();
        replace(&exe, &new).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        assert!(!new.exists());
        let mode = std::fs::metadata(&exe).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_second_update_before_restarting_works_too() {
        let dir = std::env::temp_dir().join(format!("mn-update-twice-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("messenger-native.exe");
        let new = download_path(&exe);
        std::fs::write(&exe, b"1").unwrap();
        std::fs::write(&new, b"2").unwrap();
        replace_moving_aside(&exe, &new).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"2");
        assert_eq!(std::fs::read(old_path(&exe)).unwrap(), b"1");

        // Windows will not delete or overwrite the program that runs, now the
        // `.old` file. A folder with something in it stands in for it here.
        std::fs::remove_file(old_path(&exe)).unwrap();
        std::fs::create_dir_all(old_path(&exe).join("in use")).unwrap();
        std::fs::write(&new, b"3").unwrap();
        replace_moving_aside(&exe, &new).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"3");

        // Nothing to put in place: the app stays.
        assert!(replace_moving_aside(&exe, &new).is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"3");
        std::fs::remove_dir_all(old_path(&exe)).unwrap();
        assert!(replace_moving_aside(&exe, &new).is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"3");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
