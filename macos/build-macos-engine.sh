#!/usr/bin/env bash
# Build the engine (rust/ios, the C ABI the iOS app uses too) for Macs with
# Apple silicon and package macos/build/ClocheEngine.xcframework. Needs macOS
# with Xcode. Intel Macs: add x86_64-apple-darwin to `targets` (its libwebrtc
# is pinned too) and lipo the two libraries before packaging.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
out="$root/macos/build"
target_dir="${CARGO_TARGET_DIR:-$root/target}"

command -v xcodebuild >/dev/null || {
  echo "build-macos-engine: xcodebuild not found (needs macOS with Xcode)" >&2
  exit 1
}

# Matches the app's deployment target (macos/project.yml).
export MACOSX_DEPLOYMENT_TARGET=14.0

targets=(aarch64-apple-darwin)
libraries=()
for target in "${targets[@]}"; do
  LK_CUSTOM_WEBRTC="$("$root/scripts/fetch-webrtc.sh" "$target")"
  export LK_CUSTOM_WEBRTC
  cargo build --locked --release --manifest-path "$root/Cargo.toml" --features media \
    -p cloche-ios --target "$target"
  libraries+=(-library "$target_dir/$target/release/libcloche_ios.a"
    -headers "$root/rust/ios/include")
done

rm -rf "$out/ClocheEngine.xcframework"
mkdir -p "$out"
xcodebuild -create-xcframework "${libraries[@]}" \
  -output "$out/ClocheEngine.xcframework"
