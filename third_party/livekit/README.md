# LiveKit libwebrtc binding (vendored)

The media engine (`rust/rtc`, crate `cloche-rtc`) uses LiveKit's Rust binding to
libwebrtc. Three crates are vendored here from crates.io, with a small Cloche patch:

| Crate | Version | Role |
|---|---|---|
| `libwebrtc` | 0.5.0 | Safe Rust API (peer connections, tracks, senders, receivers) |
| `webrtc-sys` | 0.4.0 | cxx bridges and C++ glue over libwebrtc |
| `webrtc-sys-build` | 0.3.22 | Build helpers for `webrtc-sys` |

All three were published from LiveKit `rust-sdks` commit `505e01a` and are Apache-2.0
(`LICENSE`, `NOTICE`). The libwebrtc underneath is LiveKit's fork,
`webrtc-sdk/webrtc` branch `m150_release` (`webrtc-sys/libwebrtc/.gclient`), prebuilt
as release tag `webrtc-a6e4448`.

The workspace (`Cargo.toml`) excludes this folder and patches the crates.io names to
these copies. Their lints and tests are upstream's, not ours. `rustfmt.toml` is
LiveKit's, so `cargo fmt --all` leaves their style alone.

## Where libwebrtc comes from

Every build links the directory named by `LK_CUSTOM_WEBRTC`. Nothing downloads during
a build: the downloader is removed from `webrtc-sys-build`, and the build stops if the
variable is unset.

**Default: the pinned prebuilt.**
`scripts/fetch-webrtc.sh <rust-target>` downloads LiveKit's release zip for that target
and checks it against `webrtc-prebuilt.sha256` (the digests GitHub lists for the
release assets). It unpacks the zip to `~/.cache/cloche-webrtc/<tag>/` and prints the
directory:

```sh
export LK_CUSTOM_WEBRTC="$(scripts/fetch-webrtc.sh x86_64-unknown-linux-gnu)"
cargo test -p cloche-rtc
```

Pinned targets: Linux x64/ARM64, Android arm64/armv7/x64, Windows x64/ARM64, macOS
x64/ARM64, iOS device and simulator ARM64. A one-variable build changes nothing in the engine's code.

**Escape route: build from source.** Use it when a Chromium security fix lands before
LiveKit ships a new prebuilt, when the FIPS answer to Q4 requires a BoringCrypto build
(`docs/FIPS-DECISION-PACKAGE.md`), or for a target with no prebuilt. Run LiveKit's
script for the platform, `webrtc-sys/libwebrtc/build_{linux,android,macos}.sh` or
`build_windows.cmd`, which applies `webrtc-sys/libwebrtc/patches/`. Then point
`LK_CUSTOM_WEBRTC` at its output folder: `include/`, `lib/`, `webrtc.ninja`, and on
Android also `libwebrtc.jar`. A build takes hours and tens of GB, so it is not part of
CI.

Toolchain notes:

- **Linux** needs clang 21 or newer, because libwebrtc's own libc++ needs it (Ubuntu
  24.04 ships 18). It also needs GLib headers, and `lld` on ARM64
  (`.cargo/config.toml`). CI installs `clang-21` from apt.llvm.org.
- **Android**: `cargo ndk` uses the NDK's clang. On Android, libwebrtc needs the app's
  JavaVM: `PeerConnectionFactory::default()` segfaults in a bare test binary. The app
  calls `Native.mediaInit(context)` (`rust/android/src/media.rs`) first, and
  `rust/android/build.rs` exports libwebrtc's `Java_livekit_org_webrtc_*` natives for
  `libwebrtc.jar`. Gradle (`android/app/build.gradle.kts`) runs cargo-ndk once per ABI
  with that ABI's prebuilt and adds the jar. The loopback runs in the app as
  `MediaLoopbackTest` (`./gradlew connectedDebugAndroidTest` on an emulator).
- **Windows** links the same libwebrtc: the Windows shell's calls go through
  `cloche-session` (`rust/core-ffi`). Its targets build with `+crt-static`
  (`.cargo/config.toml`), as LiveKit's prebuilt is `/MT`. `scripts/fetch-webrtc.ps1`
  fetches and checks the Windows zips against the same pins, and `build/Cargo.targets`
  passes the verified folder to cargo for each platform.
- **iOS**: `ios/build-ios-engine.sh` links each target's prebuilt into
  `libcloche_ios.a` (`rust/ios`). The app links `-ObjC` and the Apple frameworks
  (`ios/project.yml`).
- **macOS** is not wired yet. CI excludes `cloche-rtc` there until that shell takes
  media. It will need `-ObjC` (see LiveKit's `.cargo/config.toml`).

## The Cloche patch

Upstream exposes only LiveKit's own `FrameCryptor`. It does its AES-GCM inside
libwebrtc (BoringSSL), and its format is not SFrame. So the patch adds a generic
encoded-frame transform whose per-frame work runs in Rust. Cloche's SFrame stack
(`rust/core/src/sframe.rs`, `media.rs`) does the crypto there.

- `webrtc-sys/include/livekit/frame_transformer.h`, `src/frame_transformer.{cpp,rs}`
  (new): a `webrtc::FrameTransformerInterface` that hands each frame to a Rust
  closure. A refused frame, a frame that isn't audio or video, or any frame after
  the handle is dropped never reaches the packetizer or the decoder.
- `webrtc-sys/build.rs`, `src/lib.rs`: register the bridge. Refuse to build without
  `LK_CUSTOM_WEBRTC` holding a `webrtc.ninja`.
- `webrtc-sys-build`: `download_webrtc`, `prebuilt_dir` and `download_url` removed,
  along with the `reqwest`, `zip`, `fs2` and `scratch` dependencies. There is no
  HTTP or TLS stack in the build graph. `webrtc_dir()` is `LK_CUSTOM_WEBRTC` or a
  panic.
- `libwebrtc/src/native/frame_transformer.rs` (new), `native/mod.rs`, `lib.rs`:
  `libwebrtc::native::frame_transformer::FrameTransform::for_rtp_{sender,receiver}`.
- `libwebrtc/src/rtp_transceiver.rs`, `native/rtp_transceiver.rs`:
  `RtpTransceiver::set_direction`, over the `webrtc-sys` call upstream already has. A
  member sends its screen share on the bridge's `sv` mid, which it must make send-only
  (app.js `handleOffer`).
- `webrtc-sys/src/rtp_sender.cpp`: `RtpSender::set_track(None)` clears the sender, as
  `replaceTrack(null)` does. Upstream dereferenced the null track and crashed.
- `webrtc-sys/{include/livekit,src}/peer_connection_factory.*`,
  `libwebrtc/src/{,native/}peer_connection_factory.rs`: `create_device_audio_track`
  takes `noise_suppression`. Upstream always turned it on; the PWA's "Reduce background
  noise" switch turns it off (the browser's `noiseSuppression` constraint).
- `webrtc-sys/{include/livekit,src}/audio_device_controller.*`,
  `libwebrtc/src/{,native/}peer_connection_factory.rs`: `set_playout_device_default` and
  `set_recording_device_default`. Upstream can pick a device by index or exact GUID only,
  so a Windows shell that chose a headset could never go back to the system's
  communications default (`kDefaultCommunicationDevice`). Elsewhere they pick the first
  device.
- `webrtc-sys/{include/livekit,src}/peer_connection_factory.*`: `set_mic_sink` hands the
  device's microphone to one sink, from a capture post-processor that reads the sound and
  changes nothing. `libwebrtc/src/native/mic_stream.rs` (new), `native/mod.rs`, `lib.rs` and
  `native/audio_stream.rs` (its queue is shared): `libwebrtc::native::mic_stream::MicStream`.
  A device track's source gives its own sinks no samples, so `NativeAudioStream` hears
  nothing from it. Live captions use this for the member's own words.

`git log -p -- third_party/livekit` shows the patch on its own: the first commit
vendors the published crates unchanged.

## Bumping

1. Download the new `webrtc-sys`, `webrtc-sys-build` and `libwebrtc` crates
   together. They must come from one `rust-sdks` commit (`.cargo_vcs_info.json`).
2. Commit them unmodified, then reapply the patch above as its own commit.
3. Take the new `WEBRTC_TAG` from the upstream `webrtc-sys-build/src/lib.rs`. Rewrite
   `webrtc-prebuilt.sha256` (tag line and digests) from the GitHub release's asset
   list.
4. Run `cargo test -p cloche-rtc` on Linux, and the Android link (`cargo ndk ... test
   -p cloche-rtc --no-run`) for both ABIs.
