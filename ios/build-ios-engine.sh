#!/usr/bin/env bash
# Build the engine (rust/ios) for iOS devices and the Apple Silicon simulator
# and package ios/build/ClocheEngine.xcframework. Needs macOS with Xcode.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
out="$root/ios/build"
target_dir="${CARGO_TARGET_DIR:-$root/target}"

command -v xcodebuild >/dev/null || {
  echo "build-ios-engine: xcodebuild not found (needs macOS with Xcode)" >&2
  exit 1
}

# Matches the app's deployment target (ios/project.yml).
export IPHONEOS_DEPLOYMENT_TARGET=16.0

libraries=()
for target in aarch64-apple-ios aarch64-apple-ios-sim; do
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
