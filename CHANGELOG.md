# Changelog

Releases are published for every build of `main` as *vX.Y.Z (build N)*; the
version changes when there is something new worth naming.

## 0.2.0

What is new since the first version (0.1.0: cookie login, chat list, normal chats,
photos, videos, voice messages, replies, reactions, edits, unsends, search, and
end-to-end encrypted chats).

### Logging in
- *Log in with Facebook*: facebook.com's own login page in a window, on Windows
  and macOS. Facebook asks for the password and any two-factor check; the app
  keeps only the session. Pasting cookies still works.

### Encrypted chats
- Older messages are restored from the Messenger PIN backup.
- Photos, videos, voice messages and files can be sent and viewed, in one-to-one
  chats and in groups.
- Messages to encrypted group chats can be sent.
- Fixed: messages sent to encrypted chats showed *Sent* but never reached the other
  side's apps (and your phone). They now use Messenger's own message ids, and a
  device that cannot decrypt a message gets it again.
- Fixed: encrypted chats with a "?" name or no messages, and chats that stayed
  empty after entering the PIN.

### The app
- Opens with your chats from the last run (an encrypted cache), then updates them.
- Updates itself: *Update to build N* in the status bar, and *Check for updates*.
- Installers: a Windows setup (with an optional desktop shortcut), a macOS app, and
  a Linux install script.
- The status bar shows the version and build.
