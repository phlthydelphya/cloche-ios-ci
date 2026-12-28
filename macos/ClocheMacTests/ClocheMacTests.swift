import XCTest
@testable import Cloche

/// The engine as the Mac app reaches it, through the same C ABI and glue as the iPhone's.
@MainActor
final class EngineTests: XCTestCase {
    func testSelfCheckPasses() {
        XCTAssertTrue(Engine.selfCheck())
    }

    func testGarbageIsNoInvite() {
        XCTAssertFalse(Engine.isInvite("hello"))
        XCTAssertFalse(Engine.isInvite(""))
        XCTAssertFalse(Engine.isRoomLink("not a link"))
    }

    func testRoomNamesAreCleaned() {
        XCTAssertEqual(Engine.cleanRoomName("  Book club  "), "Book club")
    }

    func testTextNamesTheMac() {
        XCTAssertTrue(End.local.message.contains("Mac"))
        XCTAssertFalse(End.local.message.contains("iPhone"))
        XCTAssertTrue(End.tokenNotActive.message.contains("Mac"))
    }
}

/// The Mac app's own checks on what the person types.
@MainActor
final class LinkTests: XCTestCase {
    func testHostOrigins() {
        XCTAssertEqual(hostOrigin("https://getcloche.app/"), "https://getcloche.app")
        XCTAssertEqual(hostOrigin("http://localhost:8080"), "http://localhost:8080")
        XCTAssertNil(hostOrigin("getcloche.app"))
        XCTAssertNil(hostOrigin("https://getcloche.app/r/room"))
    }

    func testBetaPassLinks() {
        let pass = betaPass("https://getcloche.app/?beta_pass=abcdefghijklmnop1234")
        XCTAssertEqual(pass?.origin, "https://getcloche.app")
        XCTAssertEqual(pass?.pass, "abcdefghijklmnop1234")
        XCTAssertNil(betaPass("https://getcloche.app/?beta_pass=short"))
    }

    func testStageColumns() {
        let size = CGSize(width: 1200, height: 700)
        XCTAssertEqual(RoomView.columns(for: 1, in: size), 1)
        XCTAssertEqual(RoomView.columns(for: 2, in: size), 2)
        XCTAssertEqual(RoomView.columns(for: 4, in: size), 2)
    }

    func testBGRAFramesBecomeImages() {
        let bytes = [UInt8](repeating: 200, count: 4 * 3 * 2)
        let image = Pictures.image(bytes, width: 4, height: 3)
        XCTAssertNil(image, "too few bytes for 4 by 3")
        let full = Pictures.image([UInt8](repeating: 200, count: 4 * 4 * 3), width: 4, height: 3)
        XCTAssertEqual(full?.width, 4)
        XCTAssertEqual(full?.height, 3)
    }
}

/// The room's rules the Mac shares with the iPhone (Layout.swift).
@MainActor
final class SharedLayoutTests: XCTestCase {
    func testPinsAreCapped() {
        var pins: [String] = []
        for i in 0..<12 { pins = Layout.pin(pins, "p\(i)") }
        XCTAssertEqual(pins.count, Layout.multiPinMax)
        XCTAssertEqual(Layout.pin(pins, "p0").count, Layout.multiPinMax - 1)
    }

    func testShareTilesAreNotSeats() {
        let me = Person(id: "me", name: "Jo", you: true, host: true, hand: false, camera: true, mic: true)
        let tiles = [Tile(member: "ada.share", frames: 1, width: 1920, height: 1080)]
        let seats = Layout.seats([me], tiles: tiles, cameraOn: true)
        XCTAssertEqual(seats.map(\.id), ["me"])
    }

    func testScreenShareSize() {
        let size = ScreenShare.size(CGSize(width: 1728, height: 1117), scale: 2)
        XCTAssertEqual(max(size.width, size.height), 1920)
        XCTAssertEqual(size.width % 2, 0)
        XCTAssertEqual(size.height % 2, 0)
    }

    func testCaptionsNameTheMac() {
        XCTAssertEqual(thisDevice, "Mac")
    }
}

/// The Mac's microphones and speakers, as Core Audio lists them.
@MainActor
final class AudioDeviceTests: XCTestCase {
    func testDevicesHaveIdsAndNames() {
        for device in AudioDevices.inputs() + AudioDevices.outputs() {
            XCTAssertFalse(device.uid.isEmpty)
            XCTAssertEqual(device.engineID, "name:" + device.name)
        }
    }

    func testAGoneDeviceIsNoChoice() {
        XCTAssertNil(AudioDevices.find("", in: AudioDevices.inputs()))
        XCTAssertNil(AudioDevices.find("not-a-device", in: AudioDevices.outputs()))
    }
}

/// Meeting notes and films, shared with the iPhone.
@MainActor
final class NotesTests: XCTestCase {
    func testLongCallsKeepTheirLastParts() {
        let line = String(repeating: "a", count: 1000)
        let (parts, partial) = NoteMaker.parts(Array(repeating: line, count: 40))
        XCTAssertEqual(parts.count, NoteMaker.rounds)
        XCTAssertTrue(partial)
        XCTAssertTrue(parts.allSatisfy { $0.count <= NoteMaker.part })
    }

    func testNotesNameTheMac() {
        if !NoteMaker.available { XCTAssertTrue(NoteMaker.unavailable.contains("Mac")) }
    }

    func testFilmsStartStopped() {
        let films = Films()
        XCTAssertFalse(films.playing)
        films.play([])
        XCTAssertFalse(films.playing)
    }
}
