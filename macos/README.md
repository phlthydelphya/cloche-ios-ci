# Cloche for Mac

The native macOS app: SwiftUI with AppKit where a Mac needs it, on the same engine as every
other Cloche app, with the iPhone app's features.

## How it fits together

```
 macos/Cloche (SwiftUI, this folder)        ios/Cloche (SwiftUI, iPhone)
   │  Mac screens, camera, Settings, menus     │  iPhone screens
   └──────────────┬───────────────────────────┘
        ios/Cloche/Engine: Door, RoomEvent, FileEvent  (shared Swift over the C ABI)
                      │ C ABI: rust/ios/include/cloche_engine.h
        rust/ios (libcloche_ios.a, `media` feature for the call)
                      │
        rust/session · rust/rtc (libwebrtc) · rust/mls · rust/core · rust/primitives
```

- The engine is built for Apple silicon and Intel by `build-macos-engine.sh` and joined into one
  universal `macos/build/ClocheEngine.xcframework`, with LiveKit's pinned `mac-arm64` and
  `mac-x64` libwebrtc (`scripts/fetch-webrtc.sh`).
- `project.yml` (XcodeGen) compiles the three shared engine files straight from
  `ios/Cloche/Engine`, so a change to the engine's lines reaches the iPhone and the Mac together.
  Text that names the device reads "Mac" here and "iPhone" there (`thisDevice` in `Door.swift`).
- The Linear Tangerine tokens are in `Cloche/Theme.swift`: cream in the light, the iPhone
  boards' cocoa in the dark, the room's stage dark in both.

## What it does

- Start-up crypto self-check; Cloche stops if it fails, as on every platform.
- The walkthrough (an evening in a room, six parts) and the tour (five stops), Home (join with
  an invite, host on a server with a beta pass), getting ready with the camera, its effects and
  the mic meter, the walk in with the host's door note, the room, and the ended screen.
- The room: gallery with pages, speaker and multi-speaker views, pins, spotlight, hide self and
  people without video; shared screens side by side, over and below, picture in picture or
  alone; reactions floating on seats; captions under the stage.
- The dock: mic (with its level), camera, camera effects, share screen, hand, react, captions,
  and More (views, floating video over other apps, stepping away from the sound, send a file).
- The inspector: Who's here, Chat (the room and direct conversations, files offered in place),
  the Door (peeks, let in, not now, not today, let everyone in, the door note) and the Room
  tools (room code compare, invite copy, renew and stop, lock, camera and mic rules, guest chat
  and share, file sharing, cover everyone, screenshot protection for the room).
- Right-click on a person: pin, message, hide on my screen, and for hosts spotlight, mute, let
  speak, co-host, send to the waiting room, ask to leave. Hosts can end the room for everyone.
- Screen sharing through ScreenCaptureKit and macOS's own picker, with the shared app's sound.
- Capture protection keeps Cloche's windows out of screenshots and recordings.
- The microphone and speakers for calls, chosen in Settings or while getting ready
  (`cloche_door_audio_devices`, by name, as macOS's audio module gives no device ids), with a
  test sound through the chosen speakers and the mic meter on the chosen mic.
- Knock and message alerts while Cloche is in the background, saying who and never what.
- Mac conventions: a Room menu with keyboard shortcuts, Paste Invite Link (⇧⌘V), Help with the
  tour, a Settings window (General, Camera and Sound, Privacy, Hosting, About), SF Symbols, App
  Sandbox entitlements, one universal app for Apple silicon and Intel.

Shared with the iPhone app, compiled from `ios/`: Door, RoomEvent, FileEvent, Captions, Effects,
Layout and FileShare.

## Not built yet

- Remote video is copied to images on the main thread at 24 a second; a Metal path is the next
  step for large rooms.
- Signing, notarizing and a `.dmg`: these need an Apple Developer account and its secrets.

## Build

On a Mac with Xcode 16 and Rust:

```sh
macos/build-macos-engine.sh
brew install xcodegen
cd macos && xcodegen generate && open ClocheMac.xcodeproj
```

CI (`.github/workflows/macos-build.yml`) builds the engine and the app (debug, and a universal
release), runs the unit tests,
runs `Cloche -cloche-check` (crypto, MLS and an encrypted call inside the process), and draws
each screen with `Cloche -cloche-render <folder>`, cream and cocoa.
