//! "Log in with Facebook": facebook.com's own login page in the system web view
//! (Edge WebView2 on Windows, WebKit on macOS), shown only while logging in.
//!
//! The window runs in a child process (`messenger-native --login-window`),
//! because a process gets one window event loop and the app's is egui's. The
//! web view is private (nothing is kept on disk). Facebook's page asks for the
//! password and handles two-factor codes, approvals and captchas itself; once
//! the browser is logged in, the child prints the session cookies on stdout and
//! exits. The app then logs in with them like pasted cookies. The password never
//! reaches this app.

/// The argument that makes the process the login window.
pub const ARG: &str = "--login-window";

/// What the child prints before the cookie header, so other output is ignored.
const PREFIX: &str = "SESSION-COOKIES ";

/// Where the window starts.
#[cfg(any(windows, target_os = "macos"))]
const LOGIN_URL: &str = "https://www.facebook.com/login/";

/// Whether this platform has the login window.
pub fn available() -> bool {
    cfg!(any(windows, target_os = "macos"))
}

/// In the app: open the login window and wait until it closes. `Ok(Some(cookies))`
/// once logged in (a Cookie header), `Ok(None)` if the user closed the window.
/// Blocks: call it off the async runtime.
pub fn ask() -> anyhow::Result<Option<String>> {
    use anyhow::Context as _;
    use std::io::{BufRead as _, Read as _};
    use std::process::{Command, Stdio};

    let exe = std::env::current_exe().context("the app's own file is unknown")?;
    let mut child = Command::new(exe)
        .arg(ARG)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("could not open the login window")?;
    // Line by line, not to the end: the web view's helper processes may hold
    // the pipe open a little after the window is gone.
    let stdout = child
        .stdout
        .take()
        .context("no output from the login window")?;
    let mut cookies = None;
    for line in std::io::BufReader::new(stdout).lines() {
        let Ok(line) = line else { break };
        if let Some(found) = line.strip_prefix(PREFIX) {
            cookies = Some(found.trim().to_owned());
            break;
        }
    }
    let status = child.wait().context("the login window was lost")?;
    if cookies.is_some() || status.success() {
        return Ok(cookies);
    }
    let mut stderr = String::new();
    if let Some(mut pipe) = child.stderr.take() {
        let _ = pipe.read_to_string(&mut stderr);
    }
    let reason = stderr
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("it closed unexpectedly");
    anyhow::bail!("the login window failed: {}", reason.trim())
}

/// The cookie header for the app, once the browser is logged in: both `c_user`
/// and `xs` are set and the page is past the login, checkpoint and two-factor
/// pages (Facebook can set them before those are done).
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub fn session_cookies<'a>(
    cookies: impl IntoIterator<Item = (&'a str, &'a str)>,
    page: &str,
) -> Option<String> {
    let cookies: Vec<(&str, &str)> = cookies
        .into_iter()
        .filter(|(name, value)| !name.is_empty() && !value.is_empty())
        .collect();
    let has = |wanted: &str| cookies.iter().any(|(name, _)| *name == wanted);
    let c_user_ok = cookies
        .iter()
        .any(|(name, value)| *name == "c_user" && value.bytes().all(|b| b.is_ascii_digit()));
    if !c_user_ok || !has("xs") || still_logging_in(page) {
        return None;
    }
    Some(
        cookies
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("; "),
    )
}

/// Pages that are part of logging in, not the logged-in site.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
fn still_logging_in(page: &str) -> bool {
    let Ok(url) = url::Url::parse(page) else {
        return true;
    };
    let host = url.host_str().unwrap_or("");
    if host != "facebook.com" && !host.ends_with(".facebook.com") {
        return true;
    }
    const LOGIN_PAGES: [&str; 9] = [
        "/login",
        "/checkpoint",
        "/two_step_verification",
        "/two_factor",
        "/auth_platform",
        "/recover",
        "/confirmemail",
        "/r.php",
        "/reg",
    ];
    let path = url.path();
    LOGIN_PAGES.iter().any(|p| path.starts_with(p))
}

/// In the child: show the window. Returns the process exit code.
#[cfg(any(windows, target_os = "macos"))]
pub fn run() -> i32 {
    match window::run() {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e:#}");
            1
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn run() -> i32 {
    eprintln!("the login window is not available on this platform yet");
    1
}

#[cfg(any(windows, target_os = "macos"))]
mod window {
    use std::io::Write as _;
    use std::time::{Duration, Instant};

    use winit::application::ApplicationHandler;
    use winit::dpi::LogicalSize;
    use winit::event::{StartCause, WindowEvent};
    use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
    use winit::window::{Window, WindowId};
    use wry::{WebView, WebViewBuilder};

    use super::{LOGIN_URL, PREFIX, session_cookies};

    /// How often to look whether the browser is logged in.
    const POLL: Duration = Duration::from_millis(700);

    #[derive(Default)]
    struct Login {
        window: Option<Window>,
        webview: Option<WebView>,
        error: Option<anyhow::Error>,
    }

    impl Login {
        fn open(&mut self, event_loop: &ActiveEventLoop) -> anyhow::Result<()> {
            let attrs = Window::default_attributes()
                .with_title("Log in to Facebook")
                .with_inner_size(LogicalSize::new(520.0, 760.0));
            let window = event_loop.create_window(attrs)?;
            // `build` fills the window and follows its size on Windows and macOS.
            let webview = WebViewBuilder::new()
                .with_url(LOGIN_URL)
                .with_incognito(true)
                .build(&window)?;
            self.window = Some(window);
            self.webview = Some(webview);
            Ok(())
        }

        /// The cookie header, once logged in.
        fn logged_in(&self) -> Option<String> {
            let webview = self.webview.as_ref()?;
            let page = webview.url().ok()?;
            let cookies = webview.cookies_for_url("https://www.facebook.com/").ok()?;
            session_cookies(cookies.iter().map(|c| (c.name(), c.value())), &page)
        }
    }

    impl ApplicationHandler for Login {
        fn resumed(&mut self, event_loop: &ActiveEventLoop) {
            if self.window.is_some() {
                return;
            }
            if let Err(e) = self.open(event_loop) {
                self.error = Some(e);
                event_loop.exit();
                return;
            }
            event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + POLL));
        }

        fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
            if !matches!(cause, StartCause::ResumeTimeReached { .. }) {
                return;
            }
            if let Some(cookies) = self.logged_in() {
                let mut out = std::io::stdout().lock();
                let _ = writeln!(out, "{PREFIX}{cookies}");
                let _ = out.flush();
                event_loop.exit();
                return;
            }
            event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + POLL));
        }

        fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
            if let WindowEvent::CloseRequested = event {
                event_loop.exit();
            }
        }
    }

    pub fn run() -> anyhow::Result<()> {
        let event_loop = EventLoop::new()?;
        let mut login = Login::default();
        event_loop.run_app(&mut login)?;
        // The web view goes before its window.
        drop(login.webview.take());
        match login.error.take() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = "https://www.facebook.com/";

    #[test]
    fn logged_in_once_both_cookies_are_set_past_the_login_pages() {
        let cookies = [
            ("datr", "d1"),
            ("c_user", "1000123"),
            ("xs", "12%3Aab"),
            ("fr", "f"),
        ];
        assert_eq!(
            session_cookies(cookies, HOME).as_deref(),
            Some("datr=d1; c_user=1000123; xs=12%3Aab; fr=f")
        );
        assert!(session_cookies(cookies, "https://web.facebook.com/?sk=h_chr").is_some());
    }

    #[test]
    fn not_logged_in_without_both_cookies() {
        assert_eq!(
            session_cookies([("datr", "d"), ("c_user", "1")], HOME),
            None
        );
        assert_eq!(session_cookies([("datr", "d"), ("xs", "x")], HOME), None);
        assert_eq!(session_cookies([("c_user", ""), ("xs", "x")], HOME), None);
        assert_eq!(
            session_cookies([("c_user", "abc"), ("xs", "x")], HOME),
            None
        );
    }

    #[test]
    fn not_logged_in_while_facebook_still_asks_something() {
        let cookies = [("c_user", "1"), ("xs", "x")];
        for page in [
            "https://www.facebook.com/login/",
            "https://www.facebook.com/login/device-based/regular/login/",
            "https://www.facebook.com/checkpoint/?next",
            "https://www.facebook.com/two_step_verification/two_factor/",
            "https://www.facebook.com/auth_platform/codesubmit/",
            "https://www.facebook.com/recover/initiate/",
            "https://www.evil.example/",
            "about:blank",
            "not a url",
        ] {
            assert_eq!(session_cookies(cookies, page), None, "{page}");
        }
    }

    #[test]
    fn the_window_is_only_where_there_is_a_web_view() {
        assert_eq!(available(), cfg!(any(windows, target_os = "macos")));
    }
}
