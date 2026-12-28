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
