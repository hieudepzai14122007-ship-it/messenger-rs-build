# messenger-native: notes for AI coding agents

A native Messenger client in Rust: an egui UI and a tokio backend, with no webview.
The one exception is the optional login window (`src/login_window.rs`): facebook.com's
login page in the system web view (wry), in a child process, only while logging in.
The Messenger protocol is ported from mautrix-meta's `pkg/messagix` (Go). The
end-to-end encryption (E2EE) code is ported from whatsmeow and libsignal. Port
the original faithfully: field names, JSON shapes, tags and magic numbers matter,
because the servers are strict. Do not invent protocol details.

## Find your way with graphify

Build a fresh code map before exploring. It runs on this machine with tree-sitter,
needs no API key, and sends nothing anywhere:

```
pip install graphifyy          # once per machine
graphify update .              # writes graphify-out/ (git-ignored, never commit it)
graphify explain "Mapper"      # a symbol, its file and line, and what it connects to
graphify path "A" "B"          # how two symbols connect; use path::symbol if a name is ambiguous
```

`graphify-out/GRAPH_REPORT.md` lists the most connected types and the clusters.
Rebuild the map after changing code; an old map can point to code that moved.

## Layout

- `src/main.rs`: startup, the updater hooks, a clean shutdown.
- `src/model.rs`: types shared by the UI and the backend (`UiCommand`, `UiEvent`, `ThreadKey`, `ChatMessage`).
- `src/ui/`: the egui UI (chat list, conversation, media, voice, search, status bar).
- `src/backend/`: runs the protocols and talks to the UI over channels.
  - `mapper.rs`: turns Lightspeed (LS) tables into `UiEvent`s. It holds the chat state, the hybrid FB-to-WA thread map and the cache `Snapshot`.
  - `encrypted.rs`: encrypted chats in the UI's terms (send, media, history restore).
  - `store.rs`: session, cache and media files, sealed with a key kept in the system keychain.
  - `demo.rs`: fake data for `cargo run -- --demo`.
- `src/proto/`: Messenger web protocol (messagix port).
  - `http/`: cookies, page config, GraphQL.
  - `dgw/`: realtime socket.
  - `socket/`: LS requests.
  - `table/`: LS row types (the `ls_table!` macro).
  - `lightspeed.rs`: decodes LS steps.
  - `sync.rs`: the sync manager.
- `src/e2ee/`: WhatsApp-protocol E2EE.
  - `binary/`: the node codec and `Jid`.
  - `signal/`: X3DH, the ratchet, sender keys.
  - `client.rs`: sending and receiving, group send, retry receipts.
  - `stanza.rs`: builds and parses nodes.
  - `convert.rs`: message protobufs to and from the app's types.
  - `history/`: PIN restore of encrypted history.
- `src/desktop/`: notifications, the tray icon, the unread badge, start with the computer, one copy at a time. Driven from `App::logic` (`src/ui/desktop.rs`), which eframe runs even while the window is hidden.
- `src/audio/`: voice messages (Opus encoding and decoding, mic recording, playback).
- `src/update.rs`: the in-app updater, which uses GitHub releases.
- `src/login_window.rs`: "Log in with Facebook" (`--login-window` child process; Windows and macOS).
- `installer/`: setup for Windows (Inno Setup), macOS (.app) and Linux (`install.sh`).
- `docs/`: `DGW.md`, `HTTP.md` and `INTERFACES.md`, the module contracts from the first port.

## Build and check

```
cargo build
cargo test                          # needs no sound hardware or network
cargo clippy --all-targets          # keep it free of warnings
cargo run -- --demo                 # the UI with fake data
```

On Linux, install `libxkbcommon-dev libgl1-mesa-dev libwayland-dev libasound2-dev` first.

## Rules

- Never log cookies or tokens, and never log message text at the default level.
  Protocol payloads go at trace level only (`MESSENGER_LOG=trace`, for debugging).
- Secrets live only on the user's computer. Keychain keys seal the session, the
  cache and the E2EE stores. Nothing goes to any server except Meta's and GitHub's
  (the update check).
- Add tests next to the code, in `#[cfg(test)]` modules or in `tests.rs`.
- When you change the shape of the cache `Snapshot` (`src/backend/mapper.rs`),
  bump `CACHE_VERSION`. Old caches are then skipped, not misread.
- Encrypted thread types are 7, 8, 13, 15 and 16. In a hybrid thread the FB thread
  key maps to a WA key. Follow whatsmeow for retries, sender keys and device lists.

## Releases

`.github/workflows/build-native.yml` runs the tests and the build for Windows,
macOS and Linux on every push. Each push to `main` publishes a release named
`native-build-N`, where N is the run number, passed in as `MESSENGER_BUILD`. The
app updates itself from these releases, so the asset names in `src/update.rs`
(`messenger-native-<target>[.exe]`) and in the workflow must stay in step.
Setting `MESSENGER_NO_UPDATES=1` turns the update check off.

## Git

Work on the branch you were given and push to it with normal pushes: never
force-push. Open a pull request or merge only when the user asks.
