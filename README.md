# messenger-native

A native desktop Messenger client written in Rust. No browser and no webview:
the UI is drawn with [egui](https://github.com/emilk/egui) and the app talks to
Facebook's Messenger servers directly over the same realtime gateway the web
client uses. (The one exception is the optional login window, which shows
facebook.com's own login page only while you log in.)

![Chat view (demo data)](docs/screenshots/chat.png)

> Unofficial. Not made or endorsed by Meta. Using an unofficial client can make
> Facebook ask you to confirm your identity (a "checkpoint"), and in rare cases
> lock the account for review. Use it at your own risk.

## Status

| Stage | What | State |
|------|------|-------|
| 1 | Log in with cookies, chat list, read and send text in normal chats | built, not yet tried with a real account |
| 2 | Send and view photos and videos | built, not yet tried with a real account |
| 2b | Record, send and play voice messages | built, not yet tried with a real account |
| 2c | Replies, reactions, paste images, seen and typing, unsend and edit, search in a chat | built, not yet tried with a real account |
| 3 | End-to-end encrypted chats: read and send text, replies, reactions, edits, unsends, seen | built, not yet tried with a real account |
| 3c | Photos, videos, voice messages and files in encrypted chats: send, view, play and save | built, not yet tried with a real account |
| 3b | Older messages of encrypted chats, restored from the Messenger PIN backup | built, not yet tried with a real account |
| 4 | New chats, mute, mark as unread, delete chats, drafts | built, not yet tried with a real account |
| 5 | Light and dark theme, emoji picker, keyboard shortcuts, forward, chat details, search all chats, link previews | built, not yet tried with a real account |
| 6 | New groups, polls, active status, remove for you, block and unblock | built, not yet tried with a real account |

Most 1:1 chats on Messenger have been end-to-end encrypted since late 2023. See
[Encrypted chats](#encrypted-chats) for what works in them and what does not yet.

## Install

Every build of `main` is published on the repository's *Releases* page as
*Build N*. The installers set the app up the first time; after that it updates
itself (see [Updates](#updates)).

- **Windows 10/11:** download `messenger-native-setup-x86_64.exe` and run it. It
  installs for your user only (no administrator prompt) into
  `%LOCALAPPDATA%\Programs\Messenger Native`, adds *Messenger Native* to the Start
  menu (and, if you tick it, the desktop), and can start the app right away.
  Uninstall it from *Settings → Apps*.
- **macOS (Apple silicon):** download `messenger-native-macos.zip`, open it, and
  drag *Messenger Native* into *Applications*. The first time, right-click it and
  choose *Open*.
- **Linux (x86_64):** run

  ```sh
  curl -fsSL https://github.com/hieudepzai14122007-ship-it/messenger-rs-build/releases/latest/download/install.sh | sh
  ```

  It puts the app in `~/.local/bin` and adds it to your applications menu.
  `sh install.sh --uninstall` removes it.

The builds are not signed: Windows SmartScreen may warn the first time (*More info*,
then *Run anyway*). Uninstalling keeps your data (saved session, encrypted chats,
cache); use *Log out* in the app first to delete it.

The release also has the bare programs the updater uses
(`messenger-native-<platform>`), which run from anywhere without installing (on
macOS and Linux, make them runnable with `chmod +x`). Builds of other branches are
in the *Actions* tab (logged in to GitHub).

### Updates

The app looks for a newer build a few seconds after it starts, then every 6 hours;
*Check for updates* in *Settings* (the gear in the top-left corner) looks right away. When
there is one, a blue dot shows on the gear and *Settings* has an *Update to build N*
button, with what changed. Click it: the app downloads the new version, checks it
against the size and SHA-256 GitHub gives, and puts it in place of the old one. Then
click *Restart to update*. *Settings* also shows which build runs (*build N*, or
*local build* for a copy you built yourself, which is offered the latest release
too).

The check only asks GitHub for the latest release; nothing about you is sent. To
turn it off, start the app with `MESSENGER_NO_UPDATES=1`. The app must be able to
write to its own folder to update itself (otherwise download the new build by hand).

## Logging in

The app never asks for your password. There are two ways in:

### Log in with Facebook (Windows and macOS)

Click *Log in with Facebook*. A window opens with facebook.com's own login page
(in the system web view: Edge WebView2 on Windows, WebKit on macOS). Log in there;
Facebook asks for a two-factor code, an approval or a captcha there if it wants
one. Once you are in, the window closes by itself and the app keeps only the
session cookies, as if you had pasted them. Your password goes only to Facebook,
and the window keeps nothing on disk (it is a private browsing session). The web
view is used for nothing else.

Not on Linux yet: use cookies there.

### Cookies from your browser

You give the app the cookies of a browser session that is already logged in to
facebook.com:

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

*Log out* in the app deletes that file, and the photos and videos it downloaded.
Logging out of Facebook in the browser also ends the session.

### Opening fast

The app keeps a cache of your chat list (names, pictures, previews) and the newest
messages of your recent chats in `cache.json`, next to `session.json`, with the
text you typed and did not send yet. When you open
the app again, your chats show at once while it connects; then it updates them from
Messenger, and a chat you open loads its newest messages. The cache is encrypted
with a key kept in your system keychain (like the encrypted chats' files) and
*Log out* deletes it.

## Notifications and running in the background

- **New messages notify you** with your system's notifications: the chat's name
  and the message (in a group, who wrote it). Click one to open the chat. Your own
  messages, muted chats, and the chat you are reading don't notify, and older
  messages loaded from history never do. When many arrive at once, only the
  first few pop up.
- **Turn them on or off** in *Settings* (the gear in the top-left corner) or with the
  *Notifications* item in the tray icon's menu. *Show who wrote and what they
  said* off shows only "New message", for a screen others can see.
- **Reply from the notification:** on Windows and macOS a notification has a reply
  box (on macOS, *Reply* in its menu): type and press Enter to send the text to the
  chat, which is then marked read, without opening the window. On Linux the
  *Reply* button opens the chat ready to type. An @mention of you notifies even in
  a muted chat, as on Messenger.
- **Unread chats** (not counting muted ones) show as *(3)* in the window title, a
  red dot on the tray icon, and a badge on the Dock icon on macOS. A new message
  flashes the taskbar button on Windows when the window is in the background.
- **Closing the window keeps the app running** in the tray (the notification area
  on Windows, the menu bar on macOS), so notifications still come. Click the tray
  icon, or its *Open Messenger*, to bring the window back; *Quit* in its menu (or
  in *Settings*, or Ctrl+Q) quits. Turn this off in *Settings* to make closing
  quit. Starting the app again while it runs shows its window instead of opening
  a second copy.
- **Start when I log in to this computer** (in *Settings*) starts the app hidden in
  the tray. It uses the system's own per-user setting: the *Run* key on Windows
  (*Settings → Apps → Startup* lists it), a login item in
  `~/Library/LaunchAgents` on macOS, and `~/.config/autostart` on Linux.

On Linux, notifications need a notification service (every desktop has one) and
the tray needs a StatusNotifierItem host: KDE Plasma, Cinnamon, XFCE, LXQt and
others have one; GNOME needs the *AppIndicator and KStatusNotifierItem Support*
extension (Ubuntu ships it). Without a tray, closing the window quits as before.
Under Wayland a window can't hide itself, so closing minimizes it instead. On
macOS, bring a hidden window back from the menu bar icon (clicking the Dock icon
doesn't yet).

The settings are kept in `prefs.json` next to `session.json`. Notification text
goes only to your system's notification service on this computer.

## Photos and videos

![Sending a photo (demo data)](docs/screenshots/sending-photo.png)

- **Send:** click the 📎 button next to the message box and pick files, or drag
  photos and videos from your file manager onto the chat. Up to 10 files at a time,
  25 MB each (Messenger's own limit). Each file shows in the chat at once, with its
  upload progress; if it fails, click *Failed to send* to try again.
- **View:** click a photo to see it large. *Save* puts it in your Downloads folder,
  *Open* opens it in your default photo app; Esc or a click outside closes it. The
  ‹ and › buttons (or ← and →) move to the chat's previous and next photo, among
  the messages loaded so far.
- **Videos** play in your default video player: click one to open it. Right-click
  any photo or video for *Open in default app* and *Save to Downloads*.
- The app shows JPEG, PNG, GIF (first frame) and WebP pictures itself. A video you
  send shows a plain tile until Messenger returns its thumbnail.
- Photos and videos you open are downloaded to a `media` folder next to
  `session.json`. *Log out* deletes that folder too.
- End-to-end encrypted chats take photos, videos, voice messages and
  files too, and show what people send there (see
  [Encrypted chats](#encrypted-chats)).

On Linux the file picker uses the desktop portal (`xdg-desktop-portal`), or
`zenity` when there is no portal. Dropping files onto the window works on X11 but
not yet under Wayland (the windowing library does not support it there): use the
📎 button instead.

![Photo viewer (demo data)](docs/screenshots/photo-viewer.png)

## Voice messages

![Recording a voice message (demo data)](docs/screenshots/recording-voice.png)

- **Record:** click the microphone button next to 📎. A bar shows the time and how
  loud the sound is. *Send* (or Enter) sends it; ✕ (or Esc) throws it away.
  Up to 15 minutes. Opening another chat while recording throws the recording away.
- **Play:** click ▶ on any voice message; click again to pause. Click on the
  waveform to jump to that point. One message plays at a time, on your default
  speakers or headphones.
- Voice messages are recorded as Opus (about 3 KB per second of speech) and sent
  with the waveform Messenger shows. Received ones (AAC, MP3, Ogg) are decoded by the
  app itself: everything is Rust, with no ffmpeg or system codecs.
- The ones you record are kept in a `voice` folder inside the `media` folder until
  you log out, so a failed send can be retried.
- Voice and video *calls* are not supported.

The first time you record, your system may ask whether the app can use the microphone:

- **Windows:** *Settings → Privacy & security → Microphone* must allow
  *Let desktop apps access your microphone*.
- **macOS:** allow it when asked, or later in *System Settings → Privacy & Security →
  Microphone*. If you start the app from a terminal, it is the terminal app that
  needs the permission.
- **Linux:** the app uses ALSA, which reaches PulseAudio or PipeWire through their
  ALSA plugins (installed by default on desktop distributions).

If the app says nothing was recorded, the microphone is muted, turned off, or not
allowed for the app.

![Playing a voice message (demo data)](docs/screenshots/voice-message.png)

## Your chats

- **New message:** the pencil next to *Chats* (or Ctrl+N, ⌘N on macOS) opens
  *New message*. Type a name: your chats that match show first, then people on
  Messenger (its own people search). Click one, or press Enter for the first, to
  open the chat. With someone you have no chat with yet, a new chat starts: an
  end-to-end encrypted one, as new one-to-one chats on Messenger are, once this
  computer is set up for encrypted chats.
- **New group:** in *New message*, click *Create a group*, pick two people or more
  (each one you click is added; click again to take them off), give it a name if
  you like, and click *Create*. The new group opens.
- **Active now:** a green dot on someone's picture, in the list and in the chat's
  header, means they are on Messenger now; the header also says *Active now* or
  *Active 5m ago* (for up to a day). Turn it off in *Settings → Active status*.
  Who can see that *you* are active is set in Messenger's own settings, not here.
  This shows only what Messenger sends to this app: if it sends no presence, no
  dots show. Encrypted chats show none, since their WhatsApp presence isn't asked
  for.

  ![Active now (demo data)](docs/screenshots/active-now.png)
- **Profile pictures:** people and groups show their Messenger picture, downloaded
  like other images and kept in the encrypted cache; initials show until it is in.
- **Filters:** *All*, *Unread*, *Groups* and *Requests* above the list. The ✓✓
  next to the unread count marks every chat read.
- **Pin chat** (right-click a chat) keeps it at the top of the list, in the order
  you pinned them, with a pin icon. Pins are kept on this computer.
- **New messages line:** opening a chat with unread messages shows a *New messages*
  line above the first one, and opens the chat there when there are many.
- **Message requests:** chats from people who are not your friends wait in the
  *Requests* tab. Opening one shows who wrote with *Accept* and *Delete*. Until you
  accept (or reply, which accepts too), they don't see that you read it or type.
- **Right-click a chat** in the list for:
  - **Mark as read / Mark as unread.** Messenger has no way to share "unread"
    marks, so a chat you mark unread stays so on this computer only, until you
    open it or read it on another device.
  - **Mute notifications** for 15 minutes, 1 hour, 8 hours, 24 hours or until you
    turn them back on, and **Unmute**. This is Messenger's own mute, so it applies
    on your other devices too. Muted chats show a bell with a slash, a grey unread
    dot, and never notify.
  - **Delete chat:** after you confirm, it is deleted from your Messenger account
    on every device. The others in the chat keep their copy.
  - **Block… / Unblock** (one-to-one chats): after you confirm, you can't message
    or call each other on Messenger. The chat stays, with *You blocked …* and an
    *Unblock* button in place of the message box. The chat's details panel has
    *Block* and *Unblock* too.
- **Drafts:** text you type and don't send stays in its chat when you switch to
  another one, and the chat list shows it as *Draft: …*. Drafts are kept with the
  encrypted cache, so they are still there after a restart.
- **Search all chats:** type two letters or more in *Search chats*: under the chats
  whose name matches, *Messages* lists the messages of every chat that contain
  them (newest first, ignoring case and Vietnamese accents), with the match
  highlighted. Click one to open its chat at that message. Enter opens the first
  chat found, or the first message when no chat name matches. This looks only
  through the messages on this computer (the ones loaded, and those kept in the
  cache); nothing is sent to search.
- **Chat details:** the ⓘ button in a chat's header, or a click on its picture or
  name, opens a panel on the right with the people in a group, the photos and
  videos, files and links shared in the messages loaded so far, and buttons to
  mute (or unmute), search and delete the chat.
- **Export a chat:** *Export chat…* in the details panel saves the chat in your
  Downloads folder, as a web page or plain text, with names, times, replies and
  reactions. It loads the older messages first (a long chat can take several
  minutes; *Stop and save* keeps what came so far), or saves only the ones loaded.
  Photos and other files are named in it, not included. The file is not encrypted:
  anyone who can open it can read the chat.
- **Groups:** in a group's details panel, click its name to rename it, *+ Add
  people* to pick people to add, the × next to a member (shown on hover) to remove
  them, and *Leave group* at the bottom. Removing someone and leaving ask first.
  Click the group's picture to choose a new one (JPEG, PNG or WebP) or remove it.
  Admins are marked *Admin* in the list; when you are one, the … next to a member
  makes them an admin or takes that back. These are not offered in encrypted groups yet, which use WhatsApp's group
  protocol.
- **Light or dark:** *Settings → Appearance* follows the system's theme, or keeps
  the app light or dark.
- **Text size:** *Settings → Appearance* has sizes from 90% to 150%, for the text
  and everything around it. Ctrl + and Ctrl - (⌘ on macOS) change it too, and
  Ctrl 0 goes back to 100%. The app remembers it.
- **Nicknames:** the nicknames set in a chat show on its messages, replies,
  reactions, *Seen by* and notifications, and as the title of a one-to-one chat.
  Everyone's own name is under the nickname in the chat details, and the search
  finds both. A mention (`@`) is written with the own name. Setting or changing a
  nickname is not possible from the app yet: do it on your phone.

### Keyboard shortcuts

| Keys (⌘ instead of Ctrl on macOS) | What they do |
|------|------|
| Alt+↓ / Alt+↑ (⌥ on macOS), Ctrl+Tab / Ctrl+Shift+Tab (Ctrl on macOS too) | Open the next / previous chat in the list |
| Ctrl+1 … Ctrl+9 | Open the 1st … 9th chat in the list |
| Ctrl+K | Find a chat (the search field of the list) |
| Ctrl+N | New message |
| Ctrl+F | Search in the open chat |
| ← / → in the photo viewer | Previous / next photo of the chat |
| ↑ in an empty message box | Edit your last message |
| Esc | Close what is open (menu, dialog, reply, search bar), else the chat |

## Replies, reactions and more

![Replies, reactions, Seen and typing (demo data)](docs/screenshots/reactions-replies.png)

Hover over a message to see three buttons next to it: **react**, **reply** and
**more**. Right-clicking a message opens the same menu with the reactions on top.

- **Reply:** the composer shows *Replying to …* with the quoted text; your next
  message, photo or voice message is sent as a reply. Esc or ✕ cancels it. A reply
  shows the message it quotes above it: click the quote to scroll to it.
- **React:** pick one of Messenger's six reactions (love, haha, wow, sad, angry,
  like). Pick the same one again to remove it. Reactions show in a small pill under
  the message; hover it to see who reacted.
- **Paste images:** Ctrl+V (⌘V on macOS) in a chat sends a copied picture, such as
  a screenshot or *Copy image* from a browser, as a photo (saved as PNG first).
  Copied files from a file manager are sent too when the clipboard has them as
  file links or paths (most Linux file managers do), and so are files copied in
  Windows Explorer.
- **Seen and typing:** under your last message the app shows *Sent*, *Seen*, or in
  a group *Seen by …* with the readers' avatars. The others see that you read a
  message as soon as it shows in the chat you are looking at; not while the window
  is in the background, or while you are scrolled up to older messages (then once
  you scroll down or leave the chat). While someone types, three dots
  bounce at the bottom of the chat. The other side sees when you type, too (it
  stops 5 seconds after your last keystroke, or when you send or clear the text).
- **Privacy:** *Settings → Privacy* has a switch for each: *Tell people when I've
  seen their messages* and *Show people when I'm typing*. You still see theirs.
  With the first one off, a chat you read here stays unread on your phone and on
  messenger.com, since Messenger has no way to mark it read without telling the
  others.
- **Edit:** *More → Edit*, or ↑ in an empty message box, puts your last message's
  text in the composer; Enter saves, Esc cancels. Messenger allows edits for 15
  minutes after sending. Edited messages say *Edited*.
- **Unsend:** *More → Unsend* removes your message for everyone after you confirm.
  The chat shows *You unsent a message* in its place.
- **Remove for you:** *More → Remove for you*, on anyone's message, removes it
  from your chat after you confirm; the others still see it. In an encrypted chat
  it goes from this computer only, and stays away when older messages are restored
  or the app restarts: your phone still shows it.
- **Polls:** in a group, the chart button next to the microphone opens *Create a
  poll*: a question and two options or more (Enter moves to the next field). A
  poll shows as a card with each option's votes; click an option to vote for it,
  click again to take your vote back, and hover over an option to see who voted
  for it.
  You can vote for more than one option. Not offered in encrypted groups yet.

  ![A poll in a group chat (demo data)](docs/screenshots/poll.png)
- **Emoji:** the smiley next to *Send* opens a picker with categories, the emoji
  you used lately and a search field (*heart*, *thumbs*, *joy*…; Enter picks the
  first). Click as many as you like: each goes where the text cursor is. Only
  emoji the app's font can draw are offered, so flags and joined emoji (families,
  skin tones) are not there.
- **Like and stickers:** with an empty message box, *Send* becomes 👍, which sends
  Messenger's Like. The smiley's picker has a 🐱 *Stickers* tab with the packs in
  your Messenger sticker tray (loaded when you open the tab) and the stickers you
  sent lately (kept on this computer). Encrypted chats take stickers too; Like
  goes there as a 👍 emoji.
- **@mentions:** in a group, type `@` and a name to pick someone from the list
  (↑/↓ and Enter or Tab, Esc closes it). Mentioned names show in bold in the
  message. It works in encrypted groups too.
- **Spell check:** misspelled words get a red wavy line in the message box (the
  word you are still typing is left alone, and so are links, @mentions and
  numbers). Right-click one for up to five suggestions, *Add to dictionary* or
  *Ignore*. To turn it off or on, right-click anywhere in the message box and
  click *Check spelling*, or use *Settings → Spelling*, which also picks English,
  Vietnamese or both.
  The dictionaries come with the app and nothing is sent anywhere; your added
  words are kept in `prefs.json`.
- **Forward:** *More → Forward* lists your chats, with a search field; *Send* next
  to each chat sends the message there (Enter sends to the first chat found). The
  app sends it again as your own message: its text and links, then each photo,
  video and file, downloaded and uploaded again. It works between any chats,
  encrypted or not, but the copy is not marked *Forwarded*. Stickers are not
  forwarded.
- **Link previews:** a link someone shares shows as a card under the message, with
  the picture, title, description and site that Messenger made for it. Click the
  card to open the link. The app never visits the linked website to make a
  preview: a card shows only what came with the message, so links typed in an
  encrypted chat may show a title and description without a picture.
- **Search:** Ctrl+F (⌘F), or the magnifier in the chat header, searches the
  messages loaded in the chat, ignoring case and Vietnamese accents (*hang* finds
  *Hằng*). Enter goes to the next older match, Shift+Enter to the newer one; matches
  are highlighted. *Search older* (or Enter at the oldest match) loads older messages
  and keeps looking. Esc closes the search bar. Ctrl+K (⌘K) still searches your
  chats by name.

![Searching a chat (demo data)](docs/screenshots/search.png)

All of this works in end-to-end encrypted chats too.
Search only looks through messages the app has loaded; Messenger's own search of a
whole chat's history is not used.

In the demo (`--demo`), send a message in an open chat and the other side will
read it, type, and answer, sometimes quoting you or reacting.

## Encrypted chats

End-to-end encrypted chats (a lock next to the name) work like the others: read and
send messages, reply, react, edit, unsend, see who read what, search.

![An encrypted chat (demo data)](docs/screenshots/encrypted-chat.png)

How it works: the first time you log in, the app makes its own encryption keys and
registers this computer as one of your account's devices, the way messenger.com
does in a browser (it may show up as a new device in your account's settings).
It then keeps a second connection open to Messenger's encrypted-chat server. The
encryption is the Signal protocol, written in Rust in this app; messages are
encrypted on this computer for every device of the people in the chat (and for
your other devices).

Things to know:

- **Older messages come from your Messenger PIN backup.** Messages that arrived
  before this computer was set up were encrypted for your other devices only. If
  your account has secure storage turned on (the 6-digit PIN Messenger asks for on
  a new device), an encrypted chat shows a banner above the message box: enter the
  PIN and the app joins the backup as a device of its own. It then loads the
  newest messages of every encrypted chat in the background (so the chat list
  shows their last message), and older ones as you scroll up. The PIN is sent to Meta's
  recovery servers only through the same PIN protocol Messenger's apps use (it never
  leaves this computer in readable form) and is not stored. A wrong PIN shows how
  many tries are left; too many wrong tries lock the backup, as in Messenger.
  Restored messages are kept on this computer like the others, photos, videos,
  voice messages and files included.
- Without the PIN, only messages that arrive after this computer was set up can be
  read. A message that can't be decrypted shows a notice instead (the sender's
  device is asked to send it again, which sometimes works; restoring the backup
  replaces it when the backup has it).
- Encrypted messages are kept on this computer in the `e2ee` folder next to
  `session.json` (readable only by you), along with this computer's keys and its
  device in the PIN backup. Those
  files are also encrypted with a key kept in your system keychain (Keychain on
  macOS, Credential Manager on Windows, the Secret Service such as GNOME Keyring or
  KWallet on Linux); without a keychain they are stored unencrypted. If the keychain
  is locked or its entry is deleted, encrypted chats stop with an error until you
  unlock it or log out; files that are already encrypted are never written back
  unencrypted. A damaged keys file is set aside and new keys are made, and the
  messages kept so far stay. *Log out*
  deletes that folder: the keys are gone and old encrypted messages can't be read
  here again. Logging in with another account also starts over.
- **Photos, videos, voice messages and files can be sent** to encrypted one-to-one
  chats: with 📎, the 🎤 button, by dragging them onto the chat, or by pasting. Each
  file is encrypted on this computer with a new key before it is uploaded to Meta's
  media servers; the key goes only inside the end-to-end encrypted message. MP4 and
  QuickTime videos go as videos (other video types, and audio files, go as files,
  since Messenger's apps only play those and voice messages). Stickers go as
  stickers: the picture is downloaded, then encrypted and uploaded the same way.
- Nothing is sent until the keys it used are saved, and a message that arrives is
  confirmed to the server only once it is saved here. *Click to retry* on a message that
  failed sends it under the same id, so nobody gets it twice.
- **Photos, videos, voice messages, stickers and files that people send** in
  encrypted chats are downloaded and decrypted when they are shown or opened: photos
  and stickers appear in the chat, voice messages play in it, videos open in your
  video player, and clicking a file saves it to your Downloads folder. Decrypted
  copies are kept in the `media/e2ee` folder (deleted by *Log out*). Messages that
  arrived before this version show their media by name only. Polls and other
  Messenger-only messages show a short notice.
- **Encrypted group chats** work like one-to-one ones: messages, photos, videos,
  voice messages and files can be sent and read. The app asks the server who is in
  the group the first time you send to it, and again when someone joins or leaves.
- Typing shows and is sent in encrypted chats too. Encrypted groups can't be
  renamed or changed from the app yet.
- While the encrypted-chat connection is down, encrypted chats show a banner and the
  app retries in the background (*Retry now* in *Settings* also retries it).

## Logs

If something goes wrong, *Settings → Help → Report a problem…* shows a report made
from the log: the version, your system, the connection, the settings, and the latest
warnings and errors. *Copy* puts it on the clipboard, *Save to Downloads* saves it as
a text file. Messages, names, links, ids and file paths are left out of it, and the
app sends it nowhere: read it, then send it yourself. Share this report rather than
the log, which has more in it.

`messenger-native.log` is in the same folder. It never contains cookies, tokens
or message text at the default level. Set `MESSENGER_LOG=trace` to log protocol
payloads when debugging (these do include message text, so do not share such a
log publicly).

## Building

Rust 1.89 or newer.

```
cargo build --release
```

Linux needs the usual X11/Wayland development packages for egui
(`libxkbcommon-dev`, `libgl1-mesa-dev`, `libwayland-dev`), and `libasound2-dev`
for sound.

Run `cargo run -- --demo` to try the UI with fake data and no network.

`cargo test` needs no sound hardware. One more test records two seconds from the
default microphone and plays them back; it runs only when asked:
`cargo test -- --ignored record_then_play`. On a machine without sound hardware,
PulseAudio null sinks work as a microphone and speakers.

## License

AGPL-3.0-or-later. The protocol code is a port of
[mautrix-meta](https://github.com/mautrix/meta)'s `messagix` package (AGPL-3.0);
see `NOTICE`.
