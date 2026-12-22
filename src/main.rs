//! messenger-native: a native Messenger client (egui; a web view only in the login window).
//!
//! `messenger-native`          real backend
//! `messenger-native --demo`   fake data, no network (for trying out the UI)
//! `messenger-native --login-window`   the Facebook login window (started by the app)

// Release builds on Windows are GUI apps: no console window behind the main window.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod audio;
mod backend;
mod desktop;
mod e2ee;
mod login_window;
mod mentions;
mod model;
mod proto;
mod report;
mod spell;
mod ui;
mod update;

use std::path::PathBuf;

use tracing_subscriber::EnvFilter;
use tracing_subscriber::Layer as _;
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;

/// Which backend feeds the UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Real,
    /// `--demo`: fake session, already logged in.
    Demo,
    /// `--demo-login` (hidden): fake session that starts at the login screen.
    DemoLogin,
}

fn main() -> eframe::Result {
    // The login window is its own process, started by the app: no logging
    // (the log file belongs to the app) and no egui.
    if std::env::args().nth(1).as_deref() == Some(login_window::ARG) {
        std::process::exit(login_window::run());
    }
    let mut mode = Mode::Real;
    let mut background = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--demo" => mode = Mode::Demo,
            desktop::autostart::BACKGROUND_ARG => background = true,
            "--demo-login" => mode = Mode::DemoLogin,
            "-h" | "--help" => {
                println!(
                    "Usage: messenger-native [--demo] [--background]\n\n  --demo         run with fake data (no network)\n  \
                     --background   start hidden in the tray (used when starting with the computer)\n\n\
                     Logs go to stderr and to {}.\nSet MESSENGER_LOG (e.g. MESSENGER_LOG=debug) to change the log level.",
                    log_file_path()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| "(no data dir)".into())
                );
                return Ok(());
            }
            other => eprintln!("messenger-native: ignoring unknown argument {other:?}"),
        }
    }

    init_logging();
    log_panics();
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        build = update::current_build(),
        ?mode,
        "starting"
    );
    update::init();

    // One copy at a time: a second one shows the first one's window and quits.
    // The demo has no account to share, so it may run beside the real app.
    let (instance, lock) = match mode {
        Mode::Real => match desktop::instance::claim() {
            Some(claimed) => {
                update::clean_up();
                (claimed.primary, claimed.lock)
            }
            None => return Ok(()),
        },
        Mode::Demo | Mode::DemoLogin => (None, None),
    };

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(ui::desktop::TITLE)
            .with_app_id("messenger-native")
            .with_inner_size([1000.0, 700.0])
            .with_min_inner_size(ui::MIN_WINDOW),
        ..Default::default()
    };

    let result = eframe::run_native(
        "Messenger (native)",
        options,
        Box::new(move |cc| {
            let ctx = cc.egui_ctx.clone();
            let (tx, rx) = match mode {
                Mode::Real => backend::spawn(ctx),
                Mode::Demo => backend::demo::spawn(ctx),
                Mode::DemoLogin => backend::demo::spawn_logged_out(ctx),
            };
            let launch = ui::desktop::Launch {
                background,
                instance,
            };
            Ok(Box::new(ui::App::new(cc, tx, rx, launch)))
        }),
    );
    // Let the backend save the cache and kept messages before the process ends.
    backend::wait_for_shutdown(std::time::Duration::from_secs(5));
    // Everything is saved: the next copy may use the files.
    drop(lock);
    update::restart_if_asked();
    result
}

/// `<data dir>/messenger-native/messenger-native.log`
fn log_file_path() -> Option<PathBuf> {
    Some(
        dirs::data_local_dir()?
            .join("messenger-native")
            .join("messenger-native.log"),
    )
}

/// Logs go to stderr and to a file users can attach to bug reports.
/// Level from `MESSENGER_LOG` (default `info,messenger_native=debug`; never cookies, tokens or message text), e.g. `MESSENGER_LOG=debug,winit=warn`.
fn init_logging() {
    let filter = || {
        EnvFilter::try_from_env("MESSENGER_LOG")
            .unwrap_or_else(|_| EnvFilter::new("info,messenger_native=debug"))
    };

    let stderr_layer = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr)
        .with_filter(filter());

    let mut file_error = None;
    let file_layer = log_file_path().and_then(|path| match open_log_file(&path) {
        Ok(file) => Some(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(std::sync::Mutex::new(file))
                .with_filter(filter()),
        ),
        Err(err) => {
            file_error = Some(format!("{}: {err}", path.display()));
            None
        }
    });

    if tracing_subscriber::registry()
        .with(stderr_layer)
        .with(file_layer)
        .try_init()
        .is_err()
    {
        eprintln!("messenger-native: logging was already initialised");
    }
    match file_error {
        Some(err) => tracing::warn!("cannot open the log file {err}"),
        None => {
            if let Some(path) = log_file_path() {
                tracing::info!("logging to {}", path.display());
            }
        }
    }
}

/// A crash leaves a trace in the log: where it was, never the panic's text,
/// which can quote a message.
fn log_panics() {
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(at) = info.location() {
            let file = at.file().rsplit(['/', '\\']).next().unwrap_or_default();
            tracing::error!(at = file, line = at.line(), "the app panicked");
        }
        usual(info);
    }));
}

/// Opens the log file for appending; keeps one previous file when it grows past 5 MB.
fn open_log_file(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    const MAX_LEN: u64 = 5 * 1024 * 1024;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
        // The data folder holds other people's photos and the log names chats:
        // only this user may open it (0700; Windows AppData is per-user already).
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        }
    }
    if std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_LEN) {
        let _ = std::fs::rename(path, path.with_extension("log.old"));
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}
