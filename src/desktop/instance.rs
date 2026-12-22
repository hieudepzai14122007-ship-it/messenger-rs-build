//! One copy of the app at a time. With the window closed to the tray, starting
//! the app again (Start menu, a shortcut, autostart) must show the copy that
//! runs, not start a second client on the same account.
//!
//! The first copy listens on a loopback TCP port and writes the port and a
//! random token to `instance.json` (readable only by this user). A new copy
//! that can reach it with the right token asks it to show its window and exits.
//! A stale file (the copy crashed, the port is someone else's now) gets no
//! answer, and the new copy takes over.
//!
//! The copy that runs also holds a lock on `instance.lock` until everything is
//! saved, so two copies started at the same moment, or one started while the
//! last one still saves, never use the account's files together.

use std::fs::{File, TryLockError};
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::{DesktopEvent, Events};

const FILE: &str = "instance.json";
const LOCK_FILE: &str = "instance.lock";
const SHOW: &str = "show";
const OK: &str = "ok";
const TIMEOUT: Duration = Duration::from_millis(800);
/// How long to wait for a copy that holds the lock but does not answer: it is
/// closing, and saves for at most 5 seconds.
const PATIENCE: Duration = Duration::from_secs(8);

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Record {
    port: u16,
    token: String,
}

/// This copy is the one that runs, and answers the others.
pub struct Primary {
    window: Arc<Mutex<Window>>,
    record: Record,
    path: PathBuf,
}

/// The window other copies ask for.
#[derive(Default)]
struct Window {
    /// `None` until the window is there.
    events: Option<Events>,
    /// Asked for before it was there.
    asked: bool,
}

/// What the copy that runs holds.
#[derive(Default)]
pub struct Claimed {
    pub primary: Option<Primary>,
    /// Keep it until everything is saved; dropping it lets the next copy run.
    pub lock: Option<File>,
}

/// Set once the app is closing (see [`stop_answering`]).
static CLOSING: AtomicBool = AtomicBool::new(false);

/// The app is closing: other copies get no answer any more. They wait for the
/// lock and then run themselves, rather than ask for a window about to go.
pub fn stop_answering() {
    CLOSING.store(true, Ordering::SeqCst);
}

/// Either this copy runs (`Some`), or another copy was asked to show itself
/// (`None`: exit now). Errors (no data folder, no loopback, no file locks) let
/// this copy run without the guard.
pub fn claim() -> Option<Claimed> {
    match crate::backend::store::data_dir() {
        Ok(dir) => claim_in(&dir, PATIENCE),
        Err(e) => {
            tracing::warn!(error = %e, "single-instance check skipped");
            Some(Claimed::default())
        }
    }
}

fn claim_in(dir: &Path, patience: Duration) -> Option<Claimed> {
    let path = dir.join(FILE);
    let give_up = Instant::now() + patience;
    let lock = loop {
        if let Some(record) = read(&path)
            && ask_to_show(&record)
        {
            tracing::info!("the app is already running: showed its window");
            return None;
        }
        match lock(&dir.join(LOCK_FILE)) {
            Ok(file) => break Some(file),
            Err(TryLockError::WouldBlock) if Instant::now() < give_up => {
                std::thread::sleep(Duration::from_millis(200));
            }
            Err(TryLockError::WouldBlock) => {
                tracing::warn!("another copy runs but does not answer: not starting a second one");
                return None;
            }
            Err(TryLockError::Error(e)) => {
                tracing::warn!(error = %e, "single-instance lock skipped");
                break None;
            }
        }
    };
    let primary = listen(path)
        .inspect_err(|e| tracing::warn!(error = %e, "single-instance check skipped"))
        .ok();
    Some(Claimed { primary, lock })
}

/// Locks `path` for as long as the file stays open (also freed when the
/// process ends, however it ends).
fn lock(path: &Path) -> Result<File, TryLockError> {
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .map_err(TryLockError::Error)?;
    file.try_lock()?;
    Ok(file)
}

fn read(path: &Path) -> Option<Record> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// Asks the copy described by `record` to show itself; true when it answered.
fn ask_to_show(record: &Record) -> bool {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, record.port));
    let talk = || -> std::io::Result<bool> {
        let mut stream = TcpStream::connect_timeout(&addr, TIMEOUT)?;
        stream.set_read_timeout(Some(TIMEOUT))?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        writeln!(stream, "{}", record.token)?;
        writeln!(stream, "{SHOW}")?;
        let mut answer = String::new();
        BufReader::new(stream).read_line(&mut answer)?;
        Ok(answer.trim() == OK)
    };
    talk().unwrap_or(false)
}

fn listen(path: PathBuf) -> std::io::Result<Primary> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let record = Record {
        port: listener.local_addr()?.port(),
        token: uuid::Uuid::new_v4().simple().to_string(),
    };
    let json = serde_json::to_vec(&record)?;
    // Answer from now on: the window can take seconds to come up, and a copy
    // that gets no answer would take this one for dead.
    let window = Arc::new(Mutex::new(Window::default()));
    let (token, asked) = (record.token.clone(), window.clone());
    std::thread::Builder::new()
        .name("single-instance".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                if handle(stream, &token) {
                    let mut window = asked.lock().unwrap_or_else(PoisonError::into_inner);
                    match &window.events {
                        Some(events) => events.send(DesktopEvent::Show),
                        None => window.asked = true,
                    }
                }
            }
        })?;
    crate::backend::store::write_private(&path, &json).map_err(std::io::Error::other)?;
    Ok(Primary {
        window,
        record,
        path,
    })
}

impl Primary {
    /// The window is there: other copies make it show from now on, and one that
    /// asked before does so now.
    pub fn serve(&mut self, events: Events) {
        let mut window = self.window.lock().unwrap_or_else(PoisonError::into_inner);
        if std::mem::take(&mut window.asked) {
            events.send(DesktopEvent::Show);
        }
        window.events = Some(events);
    }
}

/// One request from another copy; true when it asked to show the window.
fn handle(stream: TcpStream, token: &str) -> bool {
    let _ = stream.set_read_timeout(Some(TIMEOUT));
    let _ = stream.set_write_timeout(Some(TIMEOUT));
    let Ok(mut writer) = stream.try_clone() else {
        return false;
    };
    let mut lines = BufReader::new(stream).lines();
    let (Some(Ok(t)), Some(Ok(cmd))) = (lines.next(), lines.next()) else {
        return false;
    };
    if t.trim() != token || cmd.trim() != SHOW || CLOSING.load(Ordering::SeqCst) {
        return false;
    }
    let _ = writeln!(writer, "{OK}");
    true
}

impl Drop for Primary {
    fn drop(&mut self) {
        // Only our own file: a newer copy may have taken over already.
        if read(&self.path).as_ref() == Some(&self.record) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "messenger-native-test-{name}-{}.json",
            uuid::Uuid::new_v4().simple()
        ))
    }

    #[test]
    fn a_second_copy_reaches_the_first_with_the_right_token_only() {
        let path = temp_path("instance");
        let mut first = listen(path.clone()).unwrap();
        let record = read(&path).unwrap();
        let ctx = egui::Context::default();
        let (events, rx) = Events::new(ctx);
        first.serve(events);

        let wrong = Record {
            token: "not it".into(),
            ..record.clone()
        };
        assert!(!ask_to_show(&wrong));
        assert!(ask_to_show(&record));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)),
            Ok(DesktopEvent::Show)
        );
        assert!(rx.try_recv().is_err(), "the wrong token showed nothing");

        drop(first);
        assert!(!path.exists(), "the file goes with the copy that wrote it");
    }

    #[test]
    fn a_copy_started_before_the_window_is_up_does_not_run_too() {
        let dir = temp_path("claim");
        std::fs::create_dir_all(&dir).unwrap();
        let wait = Duration::from_millis(300);
        let mut first = claim_in(&dir, wait).expect("the first copy runs");
        assert!(first.primary.is_some() && first.lock.is_some());
        // The first copy has no window yet.
        assert!(claim_in(&dir, wait).is_none());
        let (events, rx) = Events::new(egui::Context::default());
        first.primary.as_mut().unwrap().serve(events);
        assert_eq!(rx.try_recv(), Ok(DesktopEvent::Show));

        // Its window is gone, but it still saves: nothing answers, and no other
        // copy runs until it lets go.
        first.primary = None;
        assert!(claim_in(&dir, wait).is_none());
        let saving = first.lock.take();
        let done = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(saving);
        });
        let next = claim_in(&dir, Duration::from_secs(10)).expect("the next copy runs");
        assert!(next.primary.is_some() && next.lock.is_some());
        done.join().unwrap();
        drop(next);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn without_a_lock_file_the_app_still_runs() {
        // Neither the lock nor the record can be made in a folder that is not there.
        let claimed = claim_in(&temp_path("missing"), Duration::ZERO).expect("runs");
        assert!(claimed.primary.is_none() && claimed.lock.is_none());
    }

    #[test]
    fn a_stale_record_gets_no_answer() {
        // A port nobody listens on (bound, then closed).
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let stale = Record {
            port,
            token: "x".into(),
        };
        assert!(!ask_to_show(&stale));
    }
}
