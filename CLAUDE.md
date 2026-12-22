# messenger-native: notes for coding agents

A native Messenger client in Rust: an egui UI and a tokio backend, with no webview.
The one exception is the optional login window (`src/login_window.rs`), which shows
facebook.com's login page in the system web view (wry), in a child process, only
while logging in.

People use this app for their real conversations, and installed copies update
themselves from `main`. A bug here can lose someone's messages or encryption keys,
or send something they did not mean to send, and it reaches them within a day of a
merge. Weigh changes to sending, saving and encryption with that in mind.

## Where the protocol comes from

- The Messenger web protocol (`src/proto/`) is ported from mautrix-meta's
  `pkg/messagix` (Go).
- End-to-end encryption (`src/e2ee/`) is ported from whatsmeow and libsignal.

Port the original faithfully: field names, JSON shapes, tags and magic numbers
matter, because the servers are strict and often fail without saying why. Do not
invent protocol details. When the behaviour is in question, read the Go source
(github.com/mautrix/meta, github.com/tulir/whatsmeow) and name the Go function in a
comment, as the existing code does. If the source does not settle it, say so instead
of guessing.

Nobody can test against Messenger's servers from a development machine without a
real account. When a change depends on how the servers answer, say in your report
that this part is covered by unit tests only.

## How the code fits together

The UI and the backend share no state. They talk over channels, with the types in
`src/model.rs`:

    click in src/ui/ -> UiCommand -> src/backend/mod.rs -> src/proto/ or src/e2ee/
    server -> src/proto/ or src/e2ee/ -> src/backend/ -> UiEvent -> src/ui/mod.rs

A new user action usually touches `model.rs`, `backend/mod.rs`, a file in `ui/`, and
`backend/demo.rs`, which answers the same commands with fake data so that the
feature can be tried in the demo.

Most files open with a `//!` comment that says what they do, so
`grep -rm1 '^//!' src` prints a current map. The places that are hard to guess:

- `src/backend/mapper.rs`: turns Lightspeed (LS) tables into `UiEvent`s. It holds the
  chat state, the map from Facebook threads to encrypted (WA) threads, and the cache
  `Snapshot`.
- `src/backend/encrypted.rs`: encrypted chats in the UI's terms (sending, media, device
  keys). `src/backend/history.rs` restores their older messages.
- `src/backend/store.rs`: every file the app keeps, sealed with a key from the system
  keychain.
- `src/proto/table/`: LS row types (the `ls_table!` macro). `lightspeed.rs` decodes the
  steps that fill them, and `dgw/` is the realtime socket.
- `src/e2ee/client.rs`: sending, receiving, group sends and retry receipts.
  `signal/` holds the ratchet and sender keys, `binary/` the node codec and `Jid`.
- `src/report.rs`: the text of "Report a problem". It keeps only what it knows to be
  harmless: a new log field shows as `<…>` there until it is added to `FIELDS`. Add one
  only if it can never hold a name, a message, an id, a link or a path.
- `src/ui/desktop.rs`: notifications, tray and badge, run from `App::logic`, which eframe
  calls even while the window is hidden. The platform code is in `src/desktop/`.
- `docs/DGW.md` and `docs/HTTP.md`: protocol notes. `docs/INTERFACES.md` is the plan for
  the first port. Where it and the code differ, the code is right.

For questions about what calls what, a code graph can be quicker than searching. It
is built on this machine in a few seconds, with no API key:

    pip install graphifyy          # once per machine
    graphify update .              # writes graphify-out/ (git-ignored); run again after changes
    graphify explain "Mapper"      # a symbol, where it is, and what it connects to
    graphify path "A" "B"          # how two symbols connect

## Build and check

On Linux, first install
`libxkbcommon-dev libxkbcommon-x11-0 libgl1-mesa-dev libwayland-dev libasound2-dev`.

    cargo test                     # needs no sound hardware or network
    cargo clippy --all-targets     # keep it free of warnings
    cargo fmt --check
    cargo run -- --demo            # the UI with fake data and no network

CI runs the tests and the release builds, but not clippy or fmt, so run those here.

- **Windows code** (`cfg(windows)`: notifications, registry, login window) is not
  compiled by a Linux build. With the mingw-w64 compiler and the rustup target
  `x86_64-pc-windows-gnu` installed, check it from Linux with
  `cargo clippy --all-targets --target x86_64-pc-windows-gnu`. Give that run its own
  `CARGO_TARGET_DIR` if it runs beside another cargo command, since they lock the
  target folder. macOS code is only compiled by CI.
- **UI changes** need a look in the demo as well as tests. Focus, keyboard and layout
  bugs pass the unit tests: for example, a list that stays open and takes the Enter key
  meant to send a message. Without a screen, run it under Xvfb and take screenshots.
- Tests live next to the code, in `#[cfg(test)]` modules or a `tests.rs`. A bug fix
  comes with a test that fails without it.
- `README.md` is the user's manual. When something the user sees changes, update it in
  the same commit.

## Rules

Privacy:

- Never log cookies or tokens, and never log message text at the default level.
  Protocol payloads go at trace level only (`MESSENGER_LOG=trace`, for debugging).
- Media links are secrets too: they are signed, and for encrypted chats they can carry
  the file's key. Keep them out of logs and error messages. reqwest puts the URL in its
  errors, so pass those through `describe_reqwest_error` or `without_url()`.
- Secrets live only on the user's computer. Keychain keys seal the session, the
  cache and the E2EE stores. Nothing goes to any server except Meta's and GitHub's
  (the update check).
- Links in messages come from other people. Open them only through
  `ui::text::web_url`, which lets through http and https and nothing else.

Data that must survive:

- `Event::Save` in `src/e2ee/client.rs` asks for a save and waits for the answer. Chats
  are written before the device store, and nothing is sent or acknowledged until the
  save succeeds. Otherwise a crash loses a message the server thinks was delivered, or
  reuses a key.
- An encrypted message is sent with its `otid` as the message id, and a retry keeps the
  same one, so that a message that did arrive is not shown twice.
- When the shape of the cache `Snapshot` changes, bump `CACHE_VERSION`
  (`src/backend/mapper.rs`). Old caches are then skipped, not misread. A new field with
  a serde default needs no bump.

Protocol facts that are easy to get wrong:

- Encrypted thread types are 7, 8, 13, 15 and 16. In a hybrid thread the FB thread
  key maps to a WA key. Follow whatsmeow for retries, sender keys and device lists.
- Mention ranges are UTF-16 code units on the wire and characters in the app.
  `src/mentions.rs` converts between them.

## Git and releases

Work on the branch you were given and push to it with normal pushes: never
force-push. Open a pull request or merge only when the user asks, because a merge is
a release: each push to `main` publishes `native-build-N` for Windows, macOS and Linux
(`.github/workflows/build-native.yml`), and installed apps update themselves to it.

`N` is the workflow's run number, passed to the build as `MESSENGER_BUILD`. The updater
finds its file by name, so the asset names in `src/update.rs`
(`messenger-native-<target>[.exe]`) and in the workflow must stay the same, or
installed copies stop updating. `MESSENGER_NO_UPDATES=1` turns the update check off.
