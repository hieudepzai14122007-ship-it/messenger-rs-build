//! messenger-rs: a lightweight desktop Messenger client written in Rust.
//!
//! A native window (tao) hosts the system webview (wry) on messenger.com.
//! You sign in on Facebook's own login page; the session cookie lives in the
//! webview profile, so the app never sees your password.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod config;
mod icon;
mod inject;
mod links;
mod notify;
mod single_instance;
mod tray;

use config::{Config, MAX_ZOOM, MIN_ZOOM};
use inject::{PageMessage, Shortcut};
use links::Route;
use std::path::PathBuf;
use tao::dpi::{LogicalSize, PhysicalPosition};
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop, EventLoopBuilder, EventLoopProxy};
use tao::window::{Icon as WindowIcon, UserAttentionType, Window, WindowBuilder};
use tray::{Tray, TrayAction};
use tray_icon::menu::MenuEvent;
use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};
use wry::{
    NewWindowResponse, PermissionKind, PermissionResponse, WebContext, WebView, WebViewBuilder,
};

const APP_NAME: &str = "Messenger";
const ZOOM_STEP: f64 = 0.1;
const WINDOW_ICON_SIZE: u32 = 256;

/// Facebook fully supports Safari; WebKit-based webviews identify as such so
/// the site doesn't show its "browser not supported" page. WebView2 (Windows)
/// already sends a normal Edge user agent.
#[cfg(not(windows))]
const WEBKIT_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 \
     (KHTML, like Gecko) Version/18.3 Safari/605.1.15";

const USAGE: &str = "messenger-rs - desktop Messenger client written in Rust

USAGE:
    messenger-rs [OPTIONS]

OPTIONS:
    --hidden       Start hidden in the system tray (for autostart)
    --url <URL>    Open this URL instead of the configured start page (this run only)
    -h, --help     Print this help
    -V, --version  Print the version
";

#[derive(Debug)]
enum UserEvent {
    /// JSON message from the injected script, with the URL of the page that sent it.
    Page {
        body: String,
        origin: String,
    },
    TitleChanged(String),
    NotificationClicked(u64),
    OpenExternal(String),
    Tray(TrayIconEvent),
    Menu(MenuEvent),
    ShowWindow,
    DownloadFinished {
        path: Option<PathBuf>,
        ok: bool,
    },
}

#[derive(Debug, Default)]
struct Args {
    hidden: bool,
    url: Option<String>,
}

fn parse_args() -> Args {
    let mut args = Args::default();
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--hidden" | "--minimized" => args.hidden = true,
            "--url" => match it.next() {
                Some(url) if links::is_web_url(&url) => args.url = Some(url),
                _ => fail("--url needs an http(s) URL"),
            },
            "-h" | "--help" => {
                print!("{USAGE}");
                std::process::exit(0);
            }
            "-V" | "--version" => {
                println!("messenger-rs {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            other => {
                if let Some(url) = other.strip_prefix("--url=")
                    && links::is_web_url(url)
                {
                    args.url = Some(url.to_string());
                    continue;
                }
                fail(&format!("unknown option '{other}'"));
            }
        }
    }
    args
}

fn fail(msg: &str) -> ! {
    eprintln!("messenger-rs: {msg}\n\n{USAGE}");
    std::process::exit(2);
}

/// Reads the unread-chat count from the page title, e.g. "(3) Messenger".
/// Titles like "Ann messaged you" (flashing alerts) keep the previous count.
fn unread_from_title(title: &str, previous: u32) -> u32 {
    let title = title.trim();
    if let Some(rest) = title.strip_prefix('(')
        && let Some(end) = rest.find(')')
    {
        let digits: String = rest[..end].chars().filter(char::is_ascii_digit).collect();
        if let Ok(n) = digits.parse::<u32>() {
            return n;
        }
    }
    let lower = title.to_lowercase();
    if lower.contains("messenger") || lower.contains("facebook") {
        0
    } else {
        previous
    }
}

fn window_title(unread: u32) -> String {
    if unread > 0 {
        format!("({unread}) {APP_NAME}")
    } else {
        APP_NAME.to_string()
    }
}

/// Only pages from Messenger/Facebook (or the page given with `--url`) may talk to the app.
fn trusted_origin(origin: &str, start_url: &str) -> bool {
    if links::is_internal(origin) && !origin.starts_with("about:") && !origin.starts_with("data:") {
        return true;
    }
    let host = |u: &str| {
        url::Url::parse(u)
            .ok()
            .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
    };
    matches!((host(origin), host(start_url)), (Some(a), Some(b)) if a == b)
}

fn window_icon(badge: bool) -> Option<WindowIcon> {
    WindowIcon::from_rgba(
        icon::render(WINDOW_ICON_SIZE, badge),
        WINDOW_ICON_SIZE,
        WINDOW_ICON_SIZE,
    )
    .ok()
}

fn permission(kind: PermissionKind) -> PermissionResponse {
    match kind {
        // Notifications are bridged to native ones by the injected script anyway.
        PermissionKind::Notifications => PermissionResponse::Allow,
        // WebKitGTK has no permission prompt of its own: allow the camera and
        // microphone so voice and video calls work. Windows and macOS ask the user.
        #[cfg(not(any(windows, target_os = "macos")))]
        PermissionKind::Microphone | PermissionKind::Camera => PermissionResponse::Allow,
        _ => PermissionResponse::Default,
    }
}

/// True when the saved position would put the window on a connected monitor.
fn position_is_visible(event_loop: &EventLoop<UserEvent>, x: i32, y: i32) -> bool {
    event_loop.available_monitors().any(|m| {
        let (pos, size) = (m.position(), m.size());
        let (px, py) = (x + 60, y + 30);
        px >= pos.x
            && py >= pos.y
            && px < pos.x + size.width as i32
            && py < pos.y + size.height as i32
    })
}

fn open_external(url: &str) {
    let target = links::unwrap_redirect(url).unwrap_or_else(|| url.to_string());
    if links::is_web_url(&target)
        && let Err(err) = webbrowser::open(&target)
    {
        eprintln!("messenger-rs: could not open {target}: {err}");
    }
}

struct App {
    window: Window,
    webview: WebView,
    tray: Option<Tray>,
    #[cfg(target_os = "macos")]
    _app_menu: Option<tray_icon::menu::Menu>,
    cfg: Config,
    start_url: String,
    start_hidden: bool,
    unread: u32,
    proxy: EventLoopProxy<UserEvent>,
    /// `MESSENGER_RS_DEBUG=1` prints every app event to stderr.
    debug: bool,
}

impl App {
    fn show(&self) {
        self.window.set_visible(true);
        if self.window.is_minimized() {
            self.window.set_minimized(false);
        }
        self.window.set_focus();
        let _ = self.webview.focus();
    }

    fn hide(&mut self) {
        if self.tray.is_some() {
            self.window.set_visible(false);
        } else {
            // Without a tray icon there would be no way back: minimize instead.
            self.window.set_minimized(true);
        }
        self.cfg.save();
    }

    fn set_zoom(&mut self, zoom: f64) {
        let zoom = (zoom * 100.0).round() / 100.0;
        self.cfg.zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let _ = self.webview.zoom(self.cfg.zoom);
        self.cfg.save();
    }

    fn set_unread(&mut self, unread: u32) {
        if unread == self.unread {
            return;
        }
        let badge_changed = (unread > 0) != (self.unread > 0);
        self.unread = unread;
        self.window.set_title(&window_title(unread));
        if badge_changed {
            self.window.set_window_icon(window_icon(unread > 0));
        }
        if let Some(tray) = self.tray.as_mut() {
            tray.set_unread(unread);
        }
        #[cfg(target_os = "macos")]
        {
            use tao::platform::macos::WindowExtMacOS;
            self.window
                .set_badge_label((unread > 0).then(|| unread.to_string()));
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            use tao::platform::unix::WindowExtUnix;
            self.window
                .set_badge_count((unread > 0).then_some(i64::from(unread)), None);
        }
    }

    fn remember_geometry(&mut self) {
        if !self.window.is_visible() || self.window.is_minimized() {
            return;
        }
        self.cfg.window.maximized = self.window.is_maximized();
        if self.cfg.window.maximized {
            return;
        }
        let size: LogicalSize<f64> = self
            .window
            .inner_size()
            .to_logical(self.window.scale_factor());
        if size.width >= 200.0 && size.height >= 200.0 {
            self.cfg.window.width = size.width.round();
            self.cfg.window.height = size.height.round();
        }
        if let Ok(pos) = self.window.outer_position() {
            self.cfg.window.x = Some(pos.x);
            self.cfg.window.y = Some(pos.y);
        }
    }

    fn handle_page_message(&mut self, msg: PageMessage, control_flow: &mut ControlFlow) {
        match msg {
            PageMessage::Notification {
                id,
                title,
                body,
                silent,
                focused,
            } => {
                let looking_at_it =
                    focused && self.window.is_visible() && !self.window.is_minimized();
                if !self.cfg.notifications || looking_at_it {
                    return;
                }
                let (title, body) = if self.cfg.notification_preview {
                    (title, body)
                } else {
                    (APP_NAME.to_string(), "You have a new message".to_string())
                };
                let proxy = self.proxy.clone();
                notify::show(&title, &body, silent, move || {
                    let _ = proxy.send_event(UserEvent::NotificationClicked(id));
                });
                if !self.window.is_focused() {
                    self.window
                        .request_user_attention(Some(UserAttentionType::Informational));
                }
            }
            PageMessage::OpenExternal { url } => open_external(&url),
            PageMessage::Shortcut { action } => match action {
                Shortcut::Reload => {
                    let _ = self.webview.reload();
                }
                Shortcut::ZoomIn => self.set_zoom(self.cfg.zoom + ZOOM_STEP),
                Shortcut::ZoomOut => self.set_zoom(self.cfg.zoom - ZOOM_STEP),
                Shortcut::ZoomReset => self.set_zoom(1.0),
                Shortcut::Hide => self.hide(),
                Shortcut::Quit => self.quit(control_flow),
                Shortcut::Back => {
                    let _ = self.webview.go_back();
                }
                Shortcut::Forward => {
                    let _ = self.webview.go_forward();
                }
            },
        }
    }

    fn handle_tray_action(&mut self, action: TrayAction, control_flow: &mut ControlFlow) {
        match action {
            TrayAction::Show => self.show(),
            TrayAction::Reload => {
                let _ = self.webview.reload();
            }
            TrayAction::ToggleNotifications(on) => {
                self.cfg.notifications = on;
                self.cfg.save();
            }
            TrayAction::TogglePreview(on) => {
                self.cfg.notification_preview = on;
                self.cfg.save();
            }
            TrayAction::ToggleCloseToTray(on) => {
                self.cfg.close_to_tray = on;
                self.cfg.save();
            }
            TrayAction::SignOut => {
                if let Err(err) = self.webview.clear_all_browsing_data() {
                    eprintln!("messenger-rs: could not clear browsing data: {err}");
                }
                self.set_unread(0);
                let _ = self.webview.load_url(&self.start_url);
                self.show();
            }
            TrayAction::Quit => self.quit(control_flow),
        }
    }

    fn quit(&mut self, control_flow: &mut ControlFlow) {
        self.remember_geometry();
        self.cfg.save();
        *control_flow = ControlFlow::Exit;
    }

    fn handle(&mut self, event: Event<'_, UserEvent>, control_flow: &mut ControlFlow) {
        if self.debug
            && let Event::UserEvent(ev) = &event
        {
            eprintln!("[messenger-rs] {ev:?}");
        }
        match event {
            Event::NewEvents(StartCause::Init) => {
                // The tray must be created once the event loop runs (required on macOS).
                self.tray = Tray::create(&self.cfg);
                #[cfg(target_os = "macos")]
                {
                    self._app_menu = macos_menu();
                }
                if !(self.start_hidden && self.tray.is_some()) {
                    self.show();
                }
            }
            Event::WindowEvent { event, .. } => match event {
                WindowEvent::CloseRequested => {
                    self.remember_geometry();
                    if self.cfg.close_to_tray && self.tray.is_some() {
                        self.hide();
                    } else {
                        self.quit(control_flow);
                    }
                }
                WindowEvent::Moved(_) | WindowEvent::Resized(_) => self.remember_geometry(),
                _ => {}
            },
            Event::UserEvent(event) => match event {
                UserEvent::Page { body, origin } => {
                    if !trusted_origin(&origin, &self.start_url) {
                        if self.debug {
                            eprintln!("[messenger-rs] ignored message from untrusted page {origin}");
                        }
                        return;
                    }
                    if let Some(msg) = inject::parse(&body) {
                        self.handle_page_message(msg, control_flow);
                    }
                }
                UserEvent::TitleChanged(title) => {
                    self.set_unread(unread_from_title(&title, self.unread))
                }
                UserEvent::NotificationClicked(id) => {
                    self.show();
                    let _ = self
                        .webview
                        .evaluate_script(&inject::notification_clicked_js(id));
                }
                UserEvent::OpenExternal(url) => open_external(&url),
                UserEvent::ShowWindow => self.show(),
                UserEvent::Tray(event) => match event {
                    TrayIconEvent::Click {
                        id,
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    }
                    | TrayIconEvent::DoubleClick {
                        id,
                        button: MouseButton::Left,
                        ..
                    } if self.tray.as_ref().is_some_and(|t| t.is_tray_icon(&id)) => {
                        self.show();
                    }
                    _ => {}
                },
                UserEvent::Menu(event) => {
                    if let Some(action) = self.tray.as_ref().and_then(|t| t.action_for(event.id()))
                    {
                        self.handle_tray_action(action, control_flow);
                    }
                }
                UserEvent::DownloadFinished { path, ok } => {
                    if !self.cfg.notifications {
                        return;
                    }
                    let name = path
                        .as_ref()
                        .and_then(|p| p.file_name())
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "file".to_string());
                    let (title, body) = if ok {
                        (
                            "Download complete",
                            format!("{name} was saved to your Downloads folder"),
                        )
                    } else {
                        ("Download failed", format!("{name} could not be downloaded"))
                    };
                    notify::show(title, &body, true, move || {
                        if let Some(dir) = path.as_ref().and_then(|p| p.parent()) {
                            let _ = webbrowser::open(&dir.to_string_lossy());
                        }
                    });
                }
            },
            #[cfg(target_os = "macos")]
            Event::Reopen { .. } => self.show(),
            Event::LoopDestroyed => {
                self.remember_geometry();
                self.cfg.save();
            }
            _ => {}
        }
    }
}

#[cfg(target_os = "macos")]
fn macos_menu() -> Option<tray_icon::menu::Menu> {
    use tray_icon::menu::{AboutMetadata, Menu, PredefinedMenuItem, Submenu};
    let about = AboutMetadata {
        name: Some(APP_NAME.into()),
        version: Some(env!("CARGO_PKG_VERSION").into()),
        ..Default::default()
    };
    let app = Submenu::with_items(
        APP_NAME,
        true,
        &[
            &PredefinedMenuItem::about(None, Some(about)),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::hide(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::quit(None),
        ],
    )
    .ok()?;
    let edit = Submenu::with_items(
        "Edit",
        true,
        &[
            &PredefinedMenuItem::undo(None),
            &PredefinedMenuItem::redo(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::cut(None),
            &PredefinedMenuItem::copy(None),
            &PredefinedMenuItem::paste(None),
            &PredefinedMenuItem::select_all(None),
        ],
    )
    .ok()?;
    let window = Submenu::with_items(
        "Window",
        true,
        &[
            &PredefinedMenuItem::minimize(None),
            &PredefinedMenuItem::close_window(None),
        ],
    )
    .ok()?;
    let menu = Menu::with_items(&[&app, &edit, &window]).ok()?;
    menu.init_for_nsapp();
    Some(menu)
}

fn build_webview(
    window: &Window,
    web_context: &mut WebContext,
    cfg: &Config,
    start_url: &str,
    proxy: &EventLoopProxy<UserEvent>,
) -> wry::Result<WebView> {
    let ipc_proxy = proxy.clone();
    let title_proxy = proxy.clone();
    let nav_proxy = proxy.clone();
    let popup_proxy = proxy.clone();
    let download_proxy = proxy.clone();

    let mut builder = WebViewBuilder::new_with_web_context(web_context)
        .with_url(start_url)
        .with_initialization_script(inject::script())
        .with_clipboard(true)
        .with_autoplay(true)
        .with_hotkeys_zoom(false)
        .with_focused(true)
        .with_ipc_handler(move |req| {
            let _ = ipc_proxy.send_event(UserEvent::Page {
                body: req.body().clone(),
                origin: req.uri().to_string(),
            });
        })
        .with_document_title_changed_handler(move |title| {
            let _ = title_proxy.send_event(UserEvent::TitleChanged(title));
        })
        .with_navigation_handler(move |url| match links::route_navigation(&url) {
            Route::InApp => true,
            Route::External(target) => {
                let _ = nav_proxy.send_event(UserEvent::OpenExternal(target));
                false
            }
            Route::Block => false,
        })
        .with_new_window_req_handler(move |url, _features| match links::route_new_window(&url) {
            Route::InApp => NewWindowResponse::Allow,
            Route::External(target) => {
                let _ = popup_proxy.send_event(UserEvent::OpenExternal(target));
                NewWindowResponse::Deny
            }
            Route::Block => NewWindowResponse::Deny,
        })
        .with_permission_handler(permission)
        .with_download_started_handler(|_url, path| {
            if !path.is_absolute()
                && let Some(dir) = dirs::download_dir()
            {
                let name = path
                    .file_name()
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from("download"));
                *path = dir.join(name);
            }
            true
        })
        .with_download_completed_handler(move |_url, path, ok| {
            let _ = download_proxy.send_event(UserEvent::DownloadFinished { path, ok });
        });

    let user_agent = cfg.user_agent.clone().filter(|ua| !ua.trim().is_empty());
    #[cfg(not(windows))]
    let user_agent = user_agent.or_else(|| Some(WEBKIT_USER_AGENT.to_string()));
    if let Some(ua) = user_agent {
        builder = builder.with_user_agent(ua);
    }

    #[cfg(any(windows, target_os = "macos"))]
    let webview = builder.build(window)?;
    #[cfg(not(any(windows, target_os = "macos")))]
    let webview = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        let vbox = window
            .default_vbox()
            .ok_or(wry::Error::UnsupportedWindowHandle)?;
        builder.build_gtk(vbox)?
    };
    Ok(webview)
}

fn main() {
    let args = parse_args();
    let cfg = Config::load();
    let start_url = args.url.clone().unwrap_or_else(|| cfg.start_url.clone());

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    // A second launch just brings the running window to the front.
    let show_proxy = proxy.clone();
    if let single_instance::Instance::Secondary = single_instance::acquire(move || {
        let _ = show_proxy.send_event(UserEvent::ShowWindow);
    }) {
        return;
    }

    let tray_proxy = proxy.clone();
    TrayIconEvent::set_event_handler(Some(move |event| {
        let _ = tray_proxy.send_event(UserEvent::Tray(event));
    }));
    let menu_proxy = proxy.clone();
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event| {
        let _ = menu_proxy.send_event(UserEvent::Menu(event));
    })));

    let geometry = &cfg.window;
    let mut builder = WindowBuilder::new()
        .with_title(APP_NAME)
        .with_inner_size(LogicalSize::new(geometry.width, geometry.height))
        .with_min_inner_size(LogicalSize::new(380.0, 420.0))
        .with_window_icon(window_icon(false))
        .with_maximized(geometry.maximized)
        .with_visible(false);
    if let (Some(x), Some(y)) = (geometry.x, geometry.y)
        && position_is_visible(&event_loop, x, y)
    {
        builder = builder.with_position(PhysicalPosition::new(x, y));
    }
    let window = match builder.build(&event_loop) {
        Ok(window) => window,
        Err(err) => {
            eprintln!("messenger-rs: could not create the window: {err}");
            std::process::exit(1);
        }
    };

    let mut web_context = WebContext::new(config::webview_data_dir());
    let webview = match build_webview(&window, &mut web_context, &cfg, &start_url, &proxy) {
        Ok(webview) => webview,
        Err(err) => {
            eprintln!("messenger-rs: could not start the web view: {err}");
            #[cfg(windows)]
            eprintln!(
                "Is the Microsoft Edge WebView2 Runtime installed? https://go.microsoft.com/fwlink/p/?LinkId=2124703"
            );
            std::process::exit(1);
        }
    };
    if (cfg.zoom - 1.0).abs() > f64::EPSILON {
        let _ = webview.zoom(cfg.zoom);
    }

    let mut app = App {
        window,
        webview,
        tray: None,
        #[cfg(target_os = "macos")]
        _app_menu: None,
        cfg,
        start_url,
        start_hidden: args.hidden,
        unread: 0,
        proxy,
        debug: std::env::var_os("MESSENGER_RS_DEBUG").is_some_and(|v| !v.is_empty() && v != "0"),
    };

    event_loop.run(move |event, _target, control_flow| {
        // Keep the web context alive for as long as the webview.
        let _ = &web_context;
        *control_flow = ControlFlow::Wait;
        app.handle(event, control_flow);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unread_count_from_title() {
        assert_eq!(unread_from_title("(3) Messenger", 0), 3);
        assert_eq!(unread_from_title("(12) Messenger | Facebook", 0), 12);
        assert_eq!(unread_from_title("(1.234) Facebook", 0), 1234);
        assert_eq!(unread_from_title("Messenger", 5), 0);
        assert_eq!(unread_from_title("Messenger | Facebook", 5), 0);
        assert_eq!(unread_from_title("Ann messaged you", 2), 2);
        assert_eq!(unread_from_title("An đã nhắn tin cho bạn", 4), 4);
    }

    #[test]
    fn titles() {
        assert_eq!(window_title(0), "Messenger");
        assert_eq!(window_title(7), "(7) Messenger");
    }

    #[test]
    fn origins() {
        let start = "https://www.messenger.com/";
        assert!(trusted_origin("https://www.messenger.com/t/123", start));
        assert!(trusted_origin("https://www.facebook.com/messages/", start));
        assert!(!trusted_origin("https://evil.example/", start));
        assert!(!trusted_origin("about:blank", start));
        assert!(trusted_origin(
            "http://127.0.0.1:8000/test.html",
            "http://127.0.0.1:8000/test.html"
        ));
    }
}
