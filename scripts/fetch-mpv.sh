#!/bin/bash
# Makes the pinned mpv library (LGPL build) for the Mac in vendor/mpv/macos-arm64, and stops if a part is not exactly the expected
# file. mpv and what it needs are MPVKit's, without its GPL parts. They come as archives to link, and RustMedia loads mpv while it
# runs, so they are joined into one library here. FFmpeg is built from its source: MPVKit's leaves out many older formats (DivX 3,
# Theora, DV, MXF, WTV). It takes a minute or two and needs Xcode's command line tools.
set -euo pipefail
ffmpeg_url=https://ffmpeg.org/releases/ffmpeg-9.1.tar.xz
ffmpeg_sha256=1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433

root=$(cd "$(dirname "$0")/.." && pwd)
target="$root/vendor/mpv/macos-arm64"
library="$target/libmpv.2.dylib"
if [ -f "$library" ]; then echo "mpv is already in $target"; exit 0; fi
mkdir -p "$target"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/downloads" "$work/parts" "$work/arm64" "$work/ffmpeg"

download() {
    local name=$1 url=$2 sha256=$3 actual
    curl -sSfL --retry 3 "$url" -o "$work/downloads/$name"
    actual=$(shasum -a 256 "$work/downloads/$name" | cut -d' ' -f1)
    if [ "$actual" != "$sha256" ]; then echo "The downloaded $name has the wrong hash: $actual" >&2; return 1; fi
}
# scripts/mpvkit.txt has a part in each line: name, address, SHA-256.
fetch() {
    local name=$1 archive
    download "$@"
    mkdir "$work/parts/$name"
    unzip -qq "$work/downloads/$name" '*/macos-*' -d "$work/parts/$name"
    archive=$(find "$work/parts/$name" -type f \( -name "$name" -o -name '*.a' \) | head -1)
    lipo -thin arm64 "$archive" -output "$work/arm64/$name.a"
}
export -f download fetch
export work
echo "downloading FFmpeg's source and $(wc -l < "$root/scripts/mpvkit.txt" | tr -d ' ') parts of mpv"
download ffmpeg.tar.xz "$ffmpeg_url" "$ffmpeg_sha256" &
source=$!
xargs -P 8 -L 1 bash -c 'set -euo pipefail; fetch "$@"' fetch < "$root/scripts/mpvkit.txt"
wait "$source"

echo "building FFmpeg"
tar xf "$work/downloads/ffmpeg.tar.xz" -C "$work/ffmpeg" --strip-components 1
mkdir -p "$work/dav1d"
cp -R "$(find "$work/parts/Libdav1d" -type d -path '*Headers/dav1d' | head -1)" "$work/dav1d/dav1d"
cp "$work/arm64/Libdav1d.a" "$work/dav1d/libdav1d.a"
# FFmpeg asks pkg-config for dav1d, which decodes AV1. This answers in its place, and knows nothing else.
cat > "$work/pkg-config" <<ANSWERS
#!/bin/bash
case "\$*" in
    *--version*) echo 0.29 ;;
    *--exists*dav1d*) ;;
    *--cflags*dav1d*) echo "-I$work/dav1d" ;;
    *--libs*dav1d*) echo "-L$work/dav1d -ldav1d" ;;
    *) exit 1 ;;
esac
ANSWERS
chmod +x "$work/pkg-config"
# Everything FFmpeg can read by itself, and what macOS decodes in hardware. Nothing that writes files or uses a network.
if ! (cd "$work/ffmpeg" && ./configure --prefix=/rustmedia --pkg-config="$work/pkg-config" --cc=clang --arch=arm64 \
    --disable-autodetect --disable-network --disable-programs --disable-doc --disable-encoders --disable-muxers --disable-debug \
    --enable-pic --enable-static --disable-shared --enable-zlib --enable-bzlib --enable-iconv --enable-videotoolbox \
    --enable-audiotoolbox --enable-libdav1d --extra-cflags='-mmacosx-version-min=13.0' \
    --extra-ldflags='-mmacosx-version-min=13.0' && make -j"$(sysctl -n hw.ncpu)") > "$work/ffmpeg.log" 2>&1; then
    tail -30 "$work/ffmpeg.log" >&2
    exit 1
fi
if ! grep -q '^License: LGPL' "$work/ffmpeg.log"; then echo "This FFmpeg is not under the LGPL" >&2; exit 1; fi

mv "$work/arm64/Libmpv.a" "$work/mpv.a"
# Only mpv's own functions can be seen from outside.
nm "$work/mpv.a" 2>/dev/null | awk '/ T _mpv_/ { print $3 }' | sort -u > "$work/exports.txt"
frameworks=()
for name in AppKit AudioToolbox AudioUnit AVFoundation Carbon Cocoa CoreAudio CoreFoundation CoreImage CoreMedia CoreText CoreVideo \
    Foundation IOKit IOSurface MediaPlayer Metal OpenGL QuartzCore VideoToolbox; do
    frameworks+=(-framework "$name")
done
swift=$(dirname "$(dirname "$(xcrun -f swiftc)")")/lib/swift/macosx
clang++ -dynamiclib -arch arm64 -mmacosx-version-min=13.0 -o "$work/libmpv.2.dylib" -install_name @rpath/libmpv.2.dylib \
    -Wl,-exported_symbols_list,"$work/exports.txt" -Wl,-dead_strip -Wl,-x -Wl,-force_load,"$work/mpv.a" "$work"/arm64/*.a \
    "$work"/ffmpeg/lib*/*.a -L"$swift" -L"$(xcrun --show-sdk-path)/usr/lib/swift" "${frameworks[@]}" \
    -lbz2 -liconv -lexpat -lresolv -lxml2 -lz
# (last, so that a library is there only when it is whole)
mv "$work/libmpv.2.dylib" "$library"
ls -lh "$library"
