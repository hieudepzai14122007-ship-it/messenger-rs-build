# messenger-rs

A lightweight desktop Messenger client, written 100% in Rust. (^_^)

No Electron, no Node, no JavaScript framework. messenger-rs opens a native window
([tao](https://github.com/tauri-apps/tao)) with your operating system's own webview
([wry](https://github.com/tauri-apps/wry)) pointed at <https://www.messenger.com>:

| OS      | Webview engine |
|---------|----------------|
| Windows | WebView2 (Edge) |
| macOS   | WKWebView (Safari) |
| Linux   | WebKitGTK |

You sign in on Facebook's real login page. The app never sees or stores your
password, and your session is kept in the webview's own profile folder, so you
stay logged in between launches.

> Unofficial client. Not affiliated with, endorsed by or sponsored by Meta.
> See [Disclaimer](#disclaimer).

---

## Features

- **Stays logged in.** The webview keeps a persistent profile on disk
  (see [Where your data lives](#where-your-data-lives)).
- **Native notifications.** The web Notification API is bridged to real OS
  notifications (via [notify-rust](https://github.com/hoodie/notify-rust)).
  Clicking one brings the window back and opens that chat. Notifications can be
  turned off from the tray menu, and message previews can be hidden for privacy.
- **Unread count everywhere.**
  - in the window title: `(3) Messenger`
  - as a red badge on the tray icon
  - on the window / taskbar icon (the icon gets a red dot), plus the macOS
    Dock badge and the Linux launcher badge where the desktop supports it
- **System tray icon** with a menu (see [Tray menu](#tray-menu)). Closing the
  window hides it to the tray by default.
- **Single instance.** Launching it again just focuses the window that is
  already open.
- **External links open in your default browser.** Facebook's
  `l.facebook.com` / `l.messenger.com` redirect wrappers are unwrapped first,
  so you go straight to the real page.
- **Video and voice calls** open their popup windows inside the app.
- **Downloads** go to your system Downloads folder, with a notification when
  each one is done.
- **Remembers** window size, position, maximized state and zoom level.
- **Keyboard shortcuts** for reload, zoom, back/forward, hide and quit.
- **No telemetry.** The app itself talks to nobody; the only network traffic
  is Facebook/Messenger inside the webview.

---

## Quick start

### Option 1: download a release

Grab the binary for your platform from the [Releases page](../../releases/latest):

| Platform | File |
|----------|------|
| Windows 10/11 (x64) | `messenger-rs-x86_64-pc-windows-msvc.exe` |
| macOS, Apple Silicon (M1 and later) | `messenger-rs-aarch64-apple-darwin` |
| macOS, Intel | `messenger-rs-x86_64-apple-darwin` |
| Linux (x64, glibc) | `messenger-rs-x86_64-unknown-linux-gnu` |

`SHA256SUMS.txt` on the same page lists the checksums.

- **Windows:** double-click the `.exe`. You may need to click
  "More info" then "Run anyway" in SmartScreen, since the binary is not signed.
- **macOS:** the binary is not signed or notarized. In a terminal:
  ```sh
  chmod +x messenger-rs-aarch64-apple-darwin
  xattr -d com.apple.quarantine messenger-rs-aarch64-apple-darwin
  ./messenger-rs-aarch64-apple-darwin
  ```
- **Linux:** install the runtime libraries (on Debian/Ubuntu:
  `sudo apt install libwebkit2gtk-4.1-0 libayatana-appindicator3-1 libxdo3`), then:
  ```sh
  chmod +x messenger-rs-x86_64-unknown-linux-gnu
  ./messenger-rs-x86_64-unknown-linux-gnu
  ```

### Option 2: build from source

```sh
git clone <this repository>
cd messenger-rs-build
cargo build --release
```

The binary ends up at `target/release/messenger-rs` (`messenger-rs.exe` on Windows).
See [Build from source](#build-from-source) for what each OS needs first.

---

## Build from source

### All platforms

- Rust **stable, 1.88 or newer** (the crate uses edition 2024 and let-chains).
  Install or update with [rustup](https://rustup.rs): `rustup update stable`.
- Build: `cargo build --release`
  - output: `target/release/messenger-rs` or `target/release/messenger-rs.exe`
- Run the tests: `cargo test`

### Windows 10 / 11

- The **WebView2 Runtime**. It is preinstalled on Windows 11 and on most
  up-to-date Windows 10 machines. If not, see
  [Troubleshooting](#troubleshooting).
- Nothing else beyond Rust with the MSVC toolchain (the rustup default).

### macOS 11+

- Nothing extra. WKWebView ships with the OS. (Xcode Command Line Tools are
  needed for Rust itself: `xcode-select --install`.)

### Linux

WebKitGTK 4.1, GTK 3, an AppIndicator library for the tray, and libxdo.

Debian / Ubuntu (22.04 or newer):

```sh
sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev libxdo-dev
```

Fedora:

```sh
sudo dnf install webkit2gtk4.1-devel gtk3-devel libayatana-appindicator-gtk3-devel libxdo-devel
```

Arch Linux:

```sh
sudo pacman -S webkit2gtk-4.1 gtk3 libayatana-appindicator xdotool
```

### Cross-compiling a Windows `.exe` from Linux

```sh
rustup target add x86_64-pc-windows-gnu
sudo apt install mingw-w64
cargo build --release --target x86_64-pc-windows-gnu
```

Output: `target/x86_64-pc-windows-gnu/release/messenger-rs.exe`. The target
machine still needs the WebView2 Runtime.

With the GNU toolchain the WebView2 loader is linked dynamically, so put
`WebView2Loader.dll` (Microsoft's redistributable loader, copied by the build to
`target/x86_64-pc-windows-gnu/release/build/webview2-com-sys-*/out/x64/`) in the
same folder as the `.exe`. The MSVC build (`x86_64-pc-windows-msvc`, what the
release workflow uses) links it statically and is a single file.

---

## Usage

### Command-line flags

```
messenger-rs [--hidden] [--url <URL>]
```

| Flag | What it does |
|------|--------------|
| `--hidden` | Start minimized to the tray. Handy for starting with your session. |
| `--url <URL>` | Open this URL instead of `start_url`, for this run only. |
| `--help` | Print usage and exit. |
| `--version` | Print the version and exit. |

Example: `messenger-rs --url https://www.facebook.com/messages/`

**Start with your session** (optional):

- Windows: press `Win+R`, type `shell:startup`, and put a shortcut to
  `messenger-rs.exe` there with `--hidden` added to its target.
- Linux: create `~/.config/autostart/messenger-rs.desktop`:
  ```ini
  [Desktop Entry]
  Type=Application
  Name=Messenger
  Exec=/path/to/messenger-rs --hidden
  ```

### Keyboard shortcuts

Use `Ctrl` on Windows and Linux, `Cmd` on macOS.

| Shortcut | Action |
|----------|--------|
| `Ctrl+R` or `F5` | Reload |
| `Ctrl+=` | Zoom in |
| `Ctrl+-` | Zoom out |
| `Ctrl+0` | Reset zoom |
| `Ctrl+W` | Hide the window to the tray |
| `Ctrl+Q` | Quit |
| `Alt+Left` (`Option+Left` on macOS) | Back |
| `Alt+Right` (`Option+Right` on macOS) | Forward |

### Tray menu

| Item | What it does |
|------|--------------|
| Show Messenger | Bring the window back to the front |
| Reload | Reload the page |
| Notifications | Turn desktop notifications on or off |
| Message previews | Show or hide the message text in notifications |
| Close to tray | When on, closing the window hides it; when off, closing quits |
| Sign out & clear data | Wipe the session and all webview data, back to the login page |
| Quit | Exit the app |

---

## Configuration

Settings live in a JSON file in your OS config folder:

| OS | Path |
|----|------|
| Windows | `%APPDATA%\messenger-rs\config.json` |
| macOS | `~/Library/Application Support/messenger-rs/config.json` |
| Linux | `~/.config/messenger-rs/config.json` |

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `start_url` | string | `"https://www.messenger.com/"` | Page opened at startup. Set it to `"https://www.facebook.com/messages/"` to use Facebook's messages page instead. |
| `close_to_tray` | bool | `true` | Closing the window hides it to the tray instead of quitting. |
| `notifications` | bool | `true` | Show desktop notifications for new messages. |
| `notification_preview` | bool | `true` | Include the message text in notifications. Set to `false` for privacy. |
| `zoom` | number | `1.0` | Page zoom factor (`1.25` = 125 %). Changed by the zoom shortcuts. |
| `user_agent` | string or `null` | `null` | Custom User-Agent. `null` uses a sensible default for your OS. |
| `window` | object | (saved automatically) | `width`, `height`, `x`, `y`, `maximized`. Remembered between launches. |

Example:

```json
{
  "start_url": "https://www.messenger.com/",
  "close_to_tray": true,
  "notifications": true,
  "notification_preview": true,
  "zoom": 1.0,
  "user_agent": null,
  "window": {
    "width": 1100,
    "height": 760,
    "x": 120,
    "y": 80,
    "maximized": false
  }
}
```

Tip: the app saves window state and zoom when it runs, so edit this file while
messenger-rs is closed.

### Where your data lives

The webview profile (cookies, cache, local storage) is kept in your OS
local-data folder:

| OS | Path |
|----|------|
| Windows | `%LOCALAPPDATA%\messenger-rs\webview` |
| macOS | `~/Library/Application Support/messenger-rs/webview` |
| Linux | `~/.local/share/messenger-rs/webview` |

---

## How login works / privacy

- **You log in on Facebook's own page.** The login form you see is
  Facebook's, loaded inside the system webview, exactly as in a browser.
  Two-factor authentication and security checks work the same way.
- **The app never handles your credentials.** messenger-rs has no login form
  of its own and never reads, sends or stores your password.
- **Your session stays on your machine.** The session cookie lives in the
  webview profile folder listed above, like a browser profile. Anyone with
  access to your user account on this computer could use it, so treat it the
  same way.
- **Signing out.** Use **Sign out & clear data** in the tray menu. It wipes the
  webview data (cookies, cache, storage) and reloads the login page. You can
  also delete the `webview` folder by hand while the app is closed.
- **Calls.** On Windows and macOS the system asks before Messenger can use your
  camera or microphone. WebKitGTK on Linux has no such prompt, so the app allows
  camera and microphone for calls there.
- **No telemetry.** No analytics, no crash reporting, no phoning home. The
  only network traffic is Facebook/Messenger inside the webview, and links you
  click open in your own browser.

---

## Troubleshooting

**Windows: the app won't start, or complains about WebView2.**
Install the **Evergreen WebView2 Runtime** from Microsoft:
<https://developer.microsoft.com/microsoft-edge/webview2/> (the
"Evergreen Bootstrapper" is enough), then start messenger-rs again.

**Linux (GNOME): no tray icon.**
Stock GNOME has no tray. Install the *AppIndicator and KStatusNotifierItem
Support* extension (`gnome-shell-extension-appindicator` on Fedora, Debian and
Arch; Ubuntu ships it enabled), enable it in the Extensions app, then log out
and back in.

**Facebook says "browser not supported" (or the page looks wrong).**
Set `user_agent` in [config.json](#configuration) to the User-Agent of an
up-to-date desktop browser, for example:

```json
"user_agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36"
```

Copy the exact string from your own browser if you can, and restart the app.

**No notifications.**
Notifications only appear while the window is in the background (hidden,
minimized or not focused). Check that **Notifications** is ticked in the tray
menu, that desktop notifications are on in Messenger's own settings, and that
your OS isn't in Do Not Disturb / Focus mode. On Linux, a notification daemon
must be running (every mainstream desktop has one). On Windows the toasts are
labelled "Windows PowerShell": that's the standard app ID Windows lends to
programs without an installer.

**Seeing what the app does.**
Start it from a terminal with `MESSENGER_RS_DEBUG=1` to print every event
(page messages, title changes, tray clicks) to stderr.

**Linux: blank or white window.**
Some GPU driver and Wayland combinations trip up WebKitGTK. Try:
`WEBKIT_DISABLE_DMABUF_RENDERER=1 messenger-rs`

**Logged out, stuck on a weird page, or something just broke.**
Try **Reload** first (`Ctrl+R`). If that doesn't help, use
**Sign out & clear data** and log in again. (-_-;)

---

## Disclaimer

messenger-rs is an **unofficial** client. It is not affiliated with, endorsed
by or sponsored by Meta Platforms, Inc. "Messenger" and "Facebook" are
trademarks of Meta Platforms, Inc. The app simply displays the Messenger
website in your system's webview; your use of Messenger is subject to Meta's
own terms.

## License

[MIT](LICENSE). Have fun chatting. (^o^)/
