#!/bin/bash
set -euo pipefail

vendor_dir="$(cd "$(dirname "$0")" && pwd)"
version=9.0.3
sha256=ca9648b3add91f598ae8fecdddc18d8e58adc210efff22fd14a3ed39664aa7da
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT

archive="${1:-$scratch/ffmpeg-$version.tar.xz}"
if [ "$#" -eq 0 ]; then
    /usr/bin/curl --disable --fail --silent --show-error --location \
        --proto '=https' --proto-redir '=https' --max-time 120 \
        --output "$archive" "https://ffmpeg.org/releases/ffmpeg-$version.tar.xz"
fi
printf '%s  %s\n' "$sha256" "$archive" | /usr/bin/shasum -a 256 --check --status
/usr/bin/tar -xf "$archive" -C "$scratch"
cd "$scratch/ffmpeg-$version"

export MACOSX_DEPLOYMENT_TARGET=12.0
./configure --arch=arm64 --cc=/usr/bin/clang --disable-autodetect \
    --disable-debug --disable-doc --disable-ffplay --disable-ffprobe \
    --disable-avdevice --disable-network --disable-hwaccels \
    --disable-encoders --enable-encoder=ppm,pcm_s16le \
    --disable-muxers --enable-muxer=image2pipe,pcm_s16le \
    --disable-demuxers --enable-demuxer=gif,matroska,mov \
    --disable-protocols --enable-protocol=fd,pipe
/usr/bin/make -j"$(/usr/sbin/sysctl -n hw.logicalcpu)" ffmpeg
/usr/bin/strip -S ffmpeg
/usr/bin/install -m 0755 ffmpeg "$vendor_dir/ffmpeg"
/usr/bin/install -m 0644 COPYING.LGPLv2.1 "$vendor_dir/COPYING.LGPLv2.1"
