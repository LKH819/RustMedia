#!/bin/bash
# Builds RustMedia.app and the disk image with it into dist/. The version is the one in Cargo.toml.
# The app is not signed by Apple: a copy from the internet has to be allowed once, in System Settings › Privacy & Security.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$root/Cargo.toml" | head -1)
if [ -z "$version" ]; then echo "Cargo.toml has no version" >&2; exit 1; fi
"$root/scripts/build.sh"

image="$root/target/package-mac"
app="$image/RustMedia.app"
rm -rf "$image"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Frameworks" "$app/Contents/Resources"
cp "$root/target/release/rustmedia" "$app/Contents/MacOS/"
cp "$root/vendor/mpv/macos-arm64/libmpv.2.dylib" "$app/Contents/Frameworks/"
cp "$root/assets/mac/rustmedia.icns" "$app/Contents/Resources/"
python3 "$root/scripts/licences.py" "$app/Contents/Resources/licences"
sed "s/@VERSION@/$version/" "$root/assets/mac/Info.plist" > "$app/Contents/Info.plist"
plutil -lint -s "$app/Contents/Info.plist"
# Without a name, only so that macOS runs it at all.
codesign --force --sign - "$app/Contents/Frameworks/libmpv.2.dylib"
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"

ln -s /Applications "$image/Applications"
mkdir -p "$root/dist"
# (without the version, so the link to the newest one never changes)
made="$root/dist/RustMedia-mac.dmg"
hdiutil create -quiet -ov -volname RustMedia -srcfolder "$image" -fs HFS+ -format ULFO "$made"
ls -lh "$made"
