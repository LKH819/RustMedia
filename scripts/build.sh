#!/bin/bash
# Builds the release program for the Mac and puts mpv beside it, so target/release/rustmedia runs as it is.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
"$root/scripts/fetch-mpv.sh"
# The compiler writes where each library lies into the program, and with that the name of whoever builds it. This shortens it.
libraries=${CARGO_HOME:-$HOME/.cargo}
export MACOSX_DEPLOYMENT_TARGET=13.0
(cd "$root" && cargo build --release --locked --config "build.rustflags=['--remap-path-prefix=$libraries=cargo', '--remap-path-prefix=$root=rustmedia']")
# (a hard link: this way the library is on the disk once)
ln -f "$root/vendor/mpv/macos-arm64/libmpv.2.dylib" "$root/target/release/libmpv.2.dylib"
echo "Built $root/target/release/rustmedia"
