# messenger-native

A native desktop Messenger client written in Rust. No browser and no webview:
the UI is drawn with [egui](https://github.com/emilk/egui) and the app talks to
Facebook's Messenger servers directly over the same realtime gateway the web
client uses.

![Chat view (demo data)](docs/screenshots/chat.png)

> Unofficial. Not made or endorsed by Meta. Using an unofficial client can make
> Facebook ask you to confirm your identity (a "checkpoint"), and in rare cases
> lock the account for review. Use it at your own risk.

## Status

| Stage | What | State |
|------|------|-------|
| 1 | Log in with cookies, chat list, read and send text in normal chats | built, not yet tried with a real account |
| 2 | Send and view photos and videos | planned |
| 3 | End-to-end encrypted 1:1 chats | planned |

Most 1:1 chats on Messenger have been end-to-end encrypted since late 2023. Until
stage 3, those chats show in the list with a lock and a notice, and cannot be read
or answered here. Group chats (unless you turned encryption on for them) work.

## Download

Every push is built by GitHub Actions. Open the repository's *Actions* tab, pick
the latest *build-native* run, and download the artifact for your system from the
bottom of the page:

- `messenger-native-x86_64-pc-windows-msvc`: Windows 10/11 (`messenger-native.exe`)
- `messenger-native-aarch64-apple-darwin`: Apple silicon Macs
- `messenger-native-x86_64-unknown-linux-gnu`: Linux

The builds are not signed: Windows SmartScreen may warn the first time (*More info*,
then *Run anyway*), and on macOS you need to right-click the app and choose *Open*.

## Logging in

The app does not ask for your password. You give it the cookies of a browser
session that is already logged in to facebook.com:

1. On a computer, log in to <https://www.facebook.com> in Chrome, Edge or Firefox.
2. Open the developer tools (F12), then *Application* (Chrome/Edge) or *Storage*
   (Firefox), then *Cookies*, then `https://www.facebook.com`.
3. Copy the values of `c_user`, `xs`, `datr`, `fr` and `sb` and paste them in the
   app as one line: `c_user=...; xs=...; datr=...; fr=...; sb=...`.
   A JSON export from a cookie editor extension, or a `cookies.txt` file, also works.

Treat these cookies like your password: anyone who has them can use your account.
Never send them to anyone. The app stores them only on your computer, in a file
that only your user account can read:

- Windows: `%LOCALAPPDATA%\messenger-native\session.json`
- macOS: `~/Library/Application Support/messenger-native/session.json`
- Linux: `~/.local/share/messenger-native/session.json`

*Log out* in the app deletes that file. Logging out of Facebook in the browser
also ends the session.

## Logs

`messenger-native.log` is in the same folder. It never contains cookies, tokens
or message text at the default level. Set `MESSENGER_LOG=trace` to log protocol
payloads when debugging (these do include message text, so do not share such a
log publicly).

## Building

Rust 1.88 or newer.

```
cargo build --release
```

Linux needs the usual X11/Wayland development packages for egui
(`libxkbcommon-dev`, `libgl1-mesa-dev`, `libwayland-dev`).

Run `cargo run -- --demo` to try the UI with fake data and no network.

## License

AGPL-3.0-or-later. The protocol code is a port of
[mautrix-meta](https://github.com/mautrix/meta)'s `messagix` package (AGPL-3.0);
see `NOTICE`.
