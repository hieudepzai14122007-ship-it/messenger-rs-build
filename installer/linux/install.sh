#!/bin/sh
# Install messenger-native for the current user (no root needed):
#
#   curl -fsSL https://github.com/hieudepzai14122007-ship-it/messenger-rs-build/releases/latest/download/install.sh | sh
#
# Puts the latest release in ~/.local/bin/messenger-native (a folder you can
# write to, so the app's updater can replace it later) and adds it to your
# applications menu. Run it again to reinstall; `sh install.sh --uninstall`
# removes the app (not your data in ~/.local/share/messenger-native).
set -eu

REPO="hieudepzai14122007-ship-it/messenger-rs-build"
ASSET="messenger-native-x86_64-unknown-linux-gnu"
BIN_DIR="${XDG_BIN_HOME:-$HOME/.local/bin}"
APPS_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
BIN="$BIN_DIR/messenger-native"
DESKTOP="$APPS_DIR/messenger-native.desktop"
# Written by the app when "Start when I log in" is on.
AUTOSTART="${XDG_CONFIG_HOME:-$HOME/.config}/autostart/messenger-native.desktop"

say() { printf '%s\n' "$*"; }
fail() { printf 'install.sh: %s\n' "$*" >&2; exit 1; }

refresh_menu() {
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database "$APPS_DIR" >/dev/null 2>&1 || true
    fi
}

if [ "${1:-}" = "--uninstall" ]; then
    rm -f "$BIN" "$BIN_DIR/.messenger-native.update" "$DESKTOP" "$AUTOSTART"
    refresh_menu
    say "Messenger Native is uninstalled."
    say "Your data (session, encrypted chats, cache) stays in ~/.local/share/messenger-native;"
    say "use Log out in the app first, or delete that folder, to remove it."
    exit 0
fi

[ "$(uname -s)" = "Linux" ] || fail "this script is for Linux (see the README for Windows and macOS)"
[ "$(uname -m)" = "x86_64" ] || fail "only x86_64 Linux builds are published"

mkdir -p "$BIN_DIR" "$APPS_DIR"
url="https://github.com/$REPO/releases/latest/download/$ASSET"
tmp=$(mktemp "$BIN_DIR/.messenger-native.XXXXXX")
trap 'rm -f "$tmp"' EXIT

say "Downloading the latest Messenger Native…"
if command -v curl >/dev/null 2>&1; then
    curl -fL --progress-bar -o "$tmp" "$url" || fail "download failed"
elif command -v wget >/dev/null 2>&1; then
    wget -q --show-progress -O "$tmp" "$url" || fail "download failed"
else
    fail "curl or wget is needed"
fi
[ -s "$tmp" ] || fail "the download is empty"
chmod 755 "$tmp"
mv -f "$tmp" "$BIN"
trap - EXIT

cat > "$DESKTOP" <<EOF
[Desktop Entry]
Type=Application
Name=Messenger Native
GenericName=Chat
Comment=Native Messenger client
Exec="$BIN"
Icon=internet-group-chat
Terminal=false
Categories=Network;InstantMessaging;Chat;
StartupWMClass=messenger-native
EOF
refresh_menu

say "Installed: $BIN"
say "Open it from your applications menu, or run: messenger-native"
case ":$PATH:" in
    *":$BIN_DIR:"*) ;;
    *) say "(Note: $BIN_DIR is not in your PATH; the menu entry works anyway.)" ;;
esac
