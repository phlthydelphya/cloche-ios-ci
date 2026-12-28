#!/usr/bin/env bash
# Fetch LiveKit's prebuilt libwebrtc for one Rust target, check it against the
# pinned SHA-256 and print the directory to export as LK_CUSTOM_WEBRTC.
#
#   export LK_CUSTOM_WEBRTC="$(scripts/fetch-webrtc.sh x86_64-unknown-linux-gnu)"
#
# webrtc-sys (third_party/livekit) never downloads on its own: every build
# links what this script verified, or a libwebrtc built from source with
# third_party/livekit/webrtc-sys/libwebrtc/build_*.sh. See third_party/livekit/README.md.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
pins="$here/third_party/livekit/webrtc-prebuilt.sha256"

target="${1:?usage: fetch-webrtc.sh <rust-target-triple>}"
case "$target" in
  x86_64-unknown-linux-gnu) triple=linux-x64 ;;
  aarch64-unknown-linux-gnu) triple=linux-arm64 ;;
  aarch64-linux-android) triple=android-arm64 ;;
  armv7-linux-androideabi) triple=android-arm ;;
  x86_64-linux-android) triple=android-x64 ;;
  x86_64-pc-windows-msvc) triple=win-x64 ;;
  aarch64-pc-windows-msvc) triple=win-arm64 ;;
  x86_64-apple-darwin) triple=mac-x64 ;;
  aarch64-apple-darwin) triple=mac-arm64 ;;
  aarch64-apple-ios) triple=ios-device-arm64 ;;
  aarch64-apple-ios-sim) triple=ios-simulator-arm64 ;;
  *) echo "fetch-webrtc: no prebuilt pinned for $target" >&2; exit 2 ;;
esac

tag="$(sed -n 's/^# tag: //p' "$pins")"
file="webrtc-$triple-release.zip"
want="$(awk -v f="$file" '$2 == f { print $1 }' "$pins")"
if [[ -z "$tag" || -z "$want" ]]; then
  echo "fetch-webrtc: $file is not pinned in $pins" >&2
  exit 2
fi

root="${XDG_CACHE_HOME:-$HOME/.cache}/cloche-webrtc/$tag"
dir="$root/$triple-release"
if [[ -f "$dir/.verified" ]]; then
  echo "$dir"
  exit 0
fi

sha256() {
  if command -v sha256sum >/dev/null; then sha256sum "$1" | awk '{ print $1 }'
  else shasum -a 256 "$1" | awk '{ print $1 }'; fi
}

mkdir -p "$root"
work="$(mktemp -d "$root/.fetch.XXXXXX")"
trap 'rm -rf "$work"' EXIT

curl -sSfL --retry 3 -o "$work/$file" \
  "https://github.com/livekit/rust-sdks/releases/download/$tag/$file"
got="$(sha256 "$work/$file")"
if [[ "$got" != "$want" ]]; then
  echo "fetch-webrtc: $file SHA-256 mismatch: want $want, got $got" >&2
  exit 1
fi

mkdir "$work/x"
if command -v unzip >/dev/null; then unzip -q "$work/$file" -d "$work/x"
else python3 -m zipfile -e "$work/$file" "$work/x"; fi
if [[ ! -f "$work/x/$triple-release/webrtc.ninja" ]]; then
  echo "fetch-webrtc: $file does not hold $triple-release/webrtc.ninja" >&2
  exit 1
fi

touch "$work/x/$triple-release/.verified"
rm -rf "$dir"
mv "$work/x/$triple-release" "$dir"
echo "$dir"
