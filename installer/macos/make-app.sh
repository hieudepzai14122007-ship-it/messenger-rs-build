#!/bin/sh
# Wrap the macOS binary in "Messenger Native.app" and zip it.
#
#   installer/macos/make-app.sh <binary> <build number> <output zip>
#
# The bundle is signed ad hoc (no Apple account): Apple silicon Macs refuse
# to open a downloaded app that has no signature at all ("is damaged").
# The first time, right-click the app and choose Open.
set -eu

bin=$1
build=$2
out=$3

here=$(cd "$(dirname "$0")" && pwd)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$here/../../Cargo.toml" | head -n 1)
work=$(mktemp -d)
app="$work/Messenger Native.app"

mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin" "$app/Contents/MacOS/messenger-native"
chmod 755 "$app/Contents/MacOS/messenger-native"
sed -e "s/BUILD_NUMBER/$build/" -e "s/APP_VERSION/$version/" \
    "$here/Info.plist" > "$app/Contents/Info.plist"
printf 'APPL????' > "$app/Contents/PkgInfo"

codesign --force --deep --sign - "$app"
codesign --verify --deep "$app"

mkdir -p "$(dirname "$out")"
rm -f "$out"
ditto -c -k --keepParent "$app" "$out"
rm -rf "$work"
echo "made $out"
