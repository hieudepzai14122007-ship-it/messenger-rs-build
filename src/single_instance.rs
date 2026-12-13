//! Keeps one running copy of the app: a second launch asks the first one to
//! show its window and then exits.
//!
//! Uses a loopback TCP socket with a small handshake, so it needs no extra
//! dependencies and never conflicts with an unrelated program on the port.

use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::time::Duration;

const PORT: u16 = 47_913;
const HELLO: &str = "messenger-rs/1";
const SHOW: &str = "show";

pub enum Instance {
    /// We are the first instance. `on_show` is called when another launch asks for the window.
    Primary,
    /// Another instance is running and was asked to show its window.
    Secondary,
}

fn addr() -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, PORT))
}

/// Tries to become the primary instance. `on_show` runs on a background thread.
pub fn acquire(on_show: impl Fn() + Send + 'static) -> Instance {
    match TcpListener::bind(addr()) {
        Ok(listener) => {
            let _ = std::thread::Builder::new()
                .name("single-instance".into())
                .spawn(move || {
                    for stream in listener.incoming().flatten() {
                        if handle_client(stream) {
                            on_show();
                        }
                    }
                });
            Instance::Primary
        }
        Err(_) => {
            if notify_primary() {
                Instance::Secondary
            } else {
                // The port belongs to something else: run normally, just without the guard.
                Instance::Primary
            }
        }
    }
}

fn handle_client(stream: TcpStream) -> bool {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
    let mut writer = match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return false,
    };
    if writeln!(writer, "{HELLO}").is_err() {
        return false;
    }
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).is_ok() && line.trim() == SHOW
}

fn notify_primary() -> bool {
    let Ok(stream) = TcpStream::connect_timeout(&addr(), Duration::from_millis(500)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(800)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(800)));
    let Ok(mut writer) = stream.try_clone() else {
        return false;
    };
    let mut line = String::new();
    if BufReader::new(stream).read_line(&mut line).is_err() || line.trim() != HELLO {
        return false;
    }
    writeln!(writer, "{SHOW}").is_ok()
}
