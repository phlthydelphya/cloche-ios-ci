# Cloche for Mac

The native macOS app: SwiftUI with AppKit where a Mac needs it, on the same engine as every
other Cloche app. This is the framework the rest of the app grows on, not the finished app.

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

- The engine is built for Apple silicon by `build-macos-engine.sh` into
  `macos/build/ClocheEngine.xcframework`, with LiveKit's pinned `mac-arm64` libwebrtc
  (`scripts/fetch-webrtc.sh`).
- `project.yml` (XcodeGen) compiles the three shared engine files straight from
  `ios/Cloche/Engine`, so a change to the engine's lines reaches the iPhone and the Mac together.
  Text that names the device reads "Mac" here and "iPhone" there (`thisDevice` in `Door.swift`).
- The Linear Tangerine tokens are in `Cloche/Theme.swift`: cream in the light, the iPhone
  boards' cocoa in the dark, the room's stage dark in both.

## What is in this first pass

- Start-up crypto self-check; Cloche stops if it fails, as on every platform.
- Welcome, Home (join with an invite, host on a server with a beta pass), getting ready with the
  camera's preview, the walk in (connecting, knocking, joining), the room, and the ended screen.
- The room: a stage of seats sized to fill the window, the dock (mic, camera, hand, react, step
  out), the toolbar, and an inspector with Who's here, Chat and At the door (let in, not now,
  let everyone in, mute, ask to leave).
- Mac conventions: a Room menu with keyboard shortcuts, Paste Invite Link (⇧⌘V), a Settings
  window (General, Hosting, About), SF Symbols throughout, App Sandbox entitlements.
- The call itself: the engine's microphone and speaker, the camera's NV12 frames sent through
  the door, and other members' frames drawn on their seats.

## Not built yet

Screen sharing (ScreenCaptureKit), captions, camera effects, file sharing, layouts and pins,
reactions on the stage, the walkthrough and tour from the other apps, device pickers, the mic
meter, a Metal path for remote video, picture in picture, notifications for knocks, an Intel
build, and signing, notarizing and a `.dmg`.

## Build

On a Mac with Xcode 16 and Rust:

```sh
macos/build-macos-engine.sh
brew install xcodegen
cd macos && xcodegen generate && open ClocheMac.xcodeproj
```

CI (`.github/workflows/macos-build.yml`) builds the engine and the app, runs the unit tests,
runs `Cloche -cloche-check` (crypto, MLS and an encrypted call inside the process), and draws
each screen with `Cloche -cloche-render <folder>`, cream and cocoa.
