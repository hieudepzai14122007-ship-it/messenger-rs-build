//! One copy of the app at a time. With the window closed to the tray, starting
//! the app again (Start menu, a shortcut, autostart) must show the copy that
//! runs, not start a second client on the same account.
//!
//! The first copy listens on a loopback TCP port and writes the port and a
//! random token to `instance.json` (readable only by this user). A new copy
//! that can reach it with the right token asks it to show its window and exits.
//! A stale file (the copy crashed, the port is someone else's now) gets no
//! answer, and the new copy takes over.

use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

use super::{DesktopEvent, Events};

const FILE: &str = "instance.json";
const SHOW: &str = "show";
const OK: &str = "ok";
const TIMEOUT: Duration = Duration::from_millis(800);

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Record {
    port: u16,
    token: String,
}

/// This copy is the one that runs; dropping it lets the next copy start.
pub struct Primary {
    listener: Option<TcpListener>,
    record: Record,
    path: PathBuf,
}

/// Either this copy runs (`Some`), or another copy was asked to show itself
/// (`None`: exit now). Errors (no data folder, no loopback) let this copy run
/// without the guard.
pub fn claim() -> Option<Option<Primary>> {
    let path = match crate::backend::store::data_dir() {
        Ok(dir) => dir.join(FILE),
        Err(e) => {
            tracing::warn!(error = %e, "single-instance check skipped");
            return Some(None);
        }
    };
    if let Some(record) = read(&path)
        && ask_to_show(&record)
    {
        tracing::info!("the app is already running: showed its window");
        return None;
    }
    match listen(path) {
        Ok(p) => Some(Some(p)),
        Err(e) => {
            tracing::warn!(error = %e, "single-instance check skipped");
            Some(None)
        }
    }
}

fn read(path: &PathBuf) -> Option<Record> {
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
    crate::backend::store::write_private(&path, &json).map_err(std::io::Error::other)?;
    Ok(Primary {
        listener: Some(listener),
        record,
        path,
    })
}

impl Primary {
    /// Answers other copies from now on: they make the window show.
    pub fn serve(&mut self, events: Events) {
        let Some(listener) = self.listener.take() else {
            return;
        };
        let token = self.record.token.clone();
        let spawned = std::thread::Builder::new()
            .name("single-instance".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    if handle(stream, &token) {
                        events.send(DesktopEvent::Show);
                    }
                }
            });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "single-instance listener");
        }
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
    if t.trim() != token || cmd.trim() != SHOW {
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
