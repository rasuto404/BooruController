#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
target_dir="${CARGO_TARGET_DIR:-$PWD/target}"
export CARGO_TARGET_DIR="$target_dir"
# Keep this Mac's home folder (and so its user name) out of the shipped binary.
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=~"
app="${1:-$PWD/BooruController.app}"
cargo build --locked --release
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$target_dir/release/booru-controller" "$app/Contents/MacOS/BooruController"
cp packaging/Info.plist "$app/Contents/Info.plist"
cp packaging/BooruController.icns "$app/Contents/Resources/"
cp packaging/vendor/ffmpeg "$app/Contents/MacOS/ffmpeg"
chmod +x "$app/Contents/MacOS/ffmpeg"
codesign --force --sign - "$app/Contents/MacOS/ffmpeg"
cp packaging/vendor/NOTICE.txt packaging/vendor/COPYING.LGPLv2.1 packaging/vendor/build-ffmpeg.sh "$app/Contents/Resources/"
cp packaging/vendor/Buttplug-LICENSE.txt packaging/vendor/Btleplug-LICENSE.md "$app/Contents/Resources/"
cp packaging/fonts/Inter-OFL.txt "$app/Contents/Resources/"
codesign --force --sign - "$app"
codesign --verify --strict "$app"
