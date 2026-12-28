#!/usr/bin/env bash
# Build the engine (rust/ios, the C ABI the iOS app uses too) for Macs with
# Apple silicon and Intel, join the two into one universal library, and package
# macos/build/ClocheEngine.xcframework. Needs macOS with Xcode.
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

targets=(aarch64-apple-darwin x86_64-apple-darwin)
slices=()
for target in "${targets[@]}"; do
  LK_CUSTOM_WEBRTC="$("$root/scripts/fetch-webrtc.sh" "$target")"
  export LK_CUSTOM_WEBRTC
  cargo build --locked --release --manifest-path "$root/Cargo.toml" --features media \
    -p cloche-ios --target "$target"
  slices+=("$target_dir/$target/release/libcloche_ios.a")
done

rm -rf "$out/ClocheEngine.xcframework" "$out/universal"
mkdir -p "$out/universal"
lipo -create "${slices[@]}" -output "$out/universal/libcloche_ios.a"
lipo -info "$out/universal/libcloche_ios.a"
xcodebuild -create-xcframework \
  -library "$out/universal/libcloche_ios.a" -headers "$root/rust/ios/include" \
  -output "$out/ClocheEngine.xcframework"
