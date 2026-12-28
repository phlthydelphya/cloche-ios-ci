import XCTest
@testable import Cloche

/// The engine's lines as rust/android/src/room.rs writes them (its own tests' cases).
final class RoomEventTests: XCTestCase {
    private let f = "\u{1F}", p = "\u{1E}"

    func testPeopleAreRead() {
        let line = ["people", ["ada", "Ada", "1", "1", "0", "1", "", "fig", "0"].joined(separator: p), ["bo", "", "0", "0", "1", "0", "1"].joined(separator: p)].joined(separator: f)
        guard case .people(let people) = RoomEvent.parse(line) else { return XCTFail("not people") }
        XCTAssertEqual(people.count, 2)
        XCTAssertEqual(people[0].name, "Ada")
        XCTAssertTrue(people[0].you && people[0].host && !people[0].hand)
        XCTAssertEqual(people[0].camera, true)
        XCTAssertNil(people[0].mic)
        XCTAssertEqual(people[0].tone, .fig)
        XCTAssertNil(people[1].name)
        XCTAssertTrue(people[1].hand)
        XCTAssertNil(people[1].tone)
    }

    func testAMessageKeepsItsSeparatorsInTheBody() {
        let line = ["message", "k1", "bo", "Bo", "", "0", "1", "1700000000000", "one", "two"].joined(separator: f)
        guard case let .message(key, from, name, claimed, host, direct, body, ts) = RoomEvent.parse(line) else { return XCTFail("not a message") }
        XCTAssertEqual(key, "k1")
        XCTAssertEqual(from, "bo")
        XCTAssertEqual(name, "Bo")
        XCTAssertNil(claimed)
        XCTAssertFalse(host)
        XCTAssertTrue(direct)
        XCTAssertEqual(body, "one\u{1F}two")
        XCTAssertEqual(ts, 1_700_000_000_000)
    }

    func testTheRoomStateIsRead() {
        let line = ["room", "ada", "1", "0", "1", "0", "on", "off", "bo,cy", "", "dee", "1"].joined(separator: f)
        guard case .room(let s) = RoomEvent.parse(line) else { return XCTFail("not the room") }
        XCTAssertEqual(s.host, "ada")
        XCTAssertTrue(s.locked)
        XCTAssertTrue(s.guestChatOff)
        XCTAssertEqual(s.rules, RoomRules(camera: .on, mic: .off))
        XCTAssertEqual(s.spotlight, ["bo", "cy"])
        XCTAssertEqual(s.cohosts, [])
        XCTAssertEqual(s.speakers, ["dee"])
        XCTAssertTrue(s.paid)
        XCTAssertTrue(s.isModerator("ada"))
        XCTAssertFalse(s.isModerator("bo"))
    }

    func testKnocksAndThePeephole() {
        let seen = ["ama", "Ama", "0", "0", "1", "1", "0", "1", "0", "aGk="].joined(separator: p)
        let blind = ["bo", "", "1", "1", "0"].joined(separator: p)
        guard case .knocks(let w) = RoomEvent.parse(["knocks", seen, blind].joined(separator: f)) else { return XCTFail("not knocks") }
        XCTAssertEqual(w.count, 2)
        XCTAssertEqual(w[0].peek, .seen(camera: true, mic: false, rulesMet: true, previewOff: false, image: "aGk="))
        XCTAssertEqual(w[1].peek, .unreadable)
        XCTAssertTrue(w[1].returning && w[1].busy)
    }

    func testSmallEvents() {
        XCTAssertEqual(RoomEvent.parse("verify"), .verifyAsk)
        XCTAssertEqual(RoomEvent.parse("line\(f)0"), .line(up: false))
        XCTAssertEqual(RoomEvent.parse("invite\(f)live\(f)https://getcloche.app/r/x#y"), .invite(.live("https://getcloche.app/r/x#y")))
        XCTAssertEqual(RoomEvent.parse("invite\(f)revoked"), .invite(.revoked))
        XCTAssertEqual(RoomEvent.parse("doornote\(f)Back soon"), .doorNote("Back soon"))
        XCTAssertEqual(RoomEvent.parse("doornote\(f)"), .doorNote(nil))
        XCTAssertEqual(RoomEvent.parse("doorcount\(f)just-you"), .count(.justYou))
        XCTAssertEqual(RoomEvent.parse("code\(f)3\(f)12345"), .roomCode(epoch: 3, code: "12345"))
        XCTAssertEqual(RoomEvent.parse("speakers\(f)\(f)ada\(f)bo"), .speakers(active: nil, recent: ["ada", "bo"]))
        XCTAssertEqual(RoomEvent.parse("off\(f)1\(f)0\(f)host"), .turnedOff(camera: true, mic: false, by: .host))
        XCTAssertEqual(RoomEvent.parse("refused\(f)4\(f)rate\(f)1500"), .refused(id: 4, reason: .rate, retryAfterMs: 1500))
        XCTAssertEqual(RoomEvent.parse("reaction\(f)ada\(f)👏"), .reaction(from: "ada", emoji: "👏"))
        XCTAssertNil(RoomEvent.parse("something-new"))
        XCTAssertNil(RoomEvent.parse("room\(f)short"))
    }

    func testMetaLines() {
        XCTAssertEqual(Meta.parse("open\(f)on\(f)any"), .open(RoomRules(camera: .on, mic: .any)))
        XCTAssertEqual(Meta.parse("open\(f)any\(f)any"), .open(nil))
        XCTAssertEqual(Meta.parse("missing"), .missing)
        XCTAssertEqual(Meta.parse("bad"), .badLink)
        XCTAssertEqual(Meta.parse(nil), .offline)
    }
}

final class WordsAndShapesTests: XCTestCase {
    func testJavaHashMatchesAndroid() {
        // "ada".hashCode() in Java, and a long one past Int32's wrap.
        XCTAssertEqual(javaHash("ada"), 96414)
        XCTAssertEqual(javaHash(""), 0)
        XCTAssertEqual(javaHash("you are here"), "you are here".utf16.reduce(Int32(0)) { $0 &* 31 &+ Int32($1) })
    }

    func testInitials() {
        XCTAssertEqual(initials("ama"), "AM")
        XCTAssertEqual(initials("Ama Owusu"), "AO")
        XCTAssertEqual(initials("  "), "?")
    }

    func testGreetingByTheClock() {
        XCTAssertEqual(greeting("", hour: 8), "Good morning.")
        XCTAssertEqual(greeting(" Sam ", hour: 13), "Good afternoon, Sam.")
        XCTAssertEqual(greeting("Sam", hour: 23), "Good evening, Sam.")
    }

    func testDoorLinksAndPasswords() {
        XCTAssertEqual(doorLink("https://getcloche.app/r/abc", "#code"), "https://getcloche.app/r/abc#code")
        XCTAssertEqual(doorLink("https://getcloche.app/r/abc#old", "https://x.test/r#y"), "https://x.test/r#y")
        XCTAssertTrue(looksLikePassword("abcdefghijklmnopqrstuvwxyz1"))
        XCTAssertFalse(looksLikePassword("short"))
    }

    func testServersAndPasses() {
        XCTAssertEqual(hostOrigin(" https://getcloche.app/ "), "https://getcloche.app")
        XCTAssertNil(hostOrigin("getcloche.app"))
        let pass = betaPass("https://getcloche.app/?beta_pass=abcdefghijklmnop")
        XCTAssertEqual(pass?.origin, "https://getcloche.app")
        XCTAssertEqual(pass?.pass, "abcdefghijklmnop")
        XCTAssertNil(betaPass("https://getcloche.app/?beta_pass=short"))
    }

    func testRuleLocks() {
        var room = RoomState(host: "host", rules: RoomRules(camera: .on, mic: .off))
        XCTAssertNil(ruleLocks(room, "host").mic)
        XCTAssertNil(ruleLocks(room, "host").camera)
        XCTAssertEqual(ruleLocks(room, "bo").mic, .off)
        XCTAssertEqual(ruleLocks(room, "bo").camera, .on)
        room.speakers = ["bo"]
        XCTAssertNil(ruleLocks(room, "bo").mic)
        XCTAssertEqual(ruleLocks(room, "bo").camera, .on)
        XCTAssertTrue(breaksRules(room, "cy", camera: false, mic: false))
        XCTAssertFalse(breaksRules(room, "bo", camera: true, mic: true))
    }

    func testTheEveningThreadWaves() {
        XCTAssertEqual(threadWave(14), "M2 12 Q8.0 4 14.0 12")
        XCTAssertTrue(threadWave(242).hasPrefix("M2 12 Q8.0 4 14.0 12 Q20.0 20 26.0 12"))
    }

    func testTheKnockLandsHome() {
        XCTAssertEqual(knockAt(-1).x, -90, accuracy: 0.001)
        XCTAssertEqual(knockAt(-1).alpha, 0, accuracy: 0.001)
        XCTAssertEqual(knockAt(5).x, 0, accuracy: 0.001)
        XCTAssertEqual(knockAt(5).alpha, 1, accuracy: 0.001)
    }

    func testEasingsStartAndEndInPlace() {
        for e in [Bezier.spring, .glide, .shut, .fall] {
            XCTAssertEqual(e(0), 0)
            XCTAssertEqual(e(1), 1)
        }
        // The spring goes past the mark before it comes home.
        XCTAssertGreaterThan((0..<100).map { Bezier.spring(Double($0) / 100) }.max()!, 1)
    }

    func testSVGPathsKeepTheirBounds() {
        let ring = SVGPath.parse("M21 12 A9 9 0 1 1 3 12 A9 9 0 1 1 21 12")
        XCTAssertEqual(ring.boundingRect.minX, 3, accuracy: 0.01)
        XCTAssertEqual(ring.boundingRect.maxX, 21, accuracy: 0.01)
        XCTAssertEqual(ring.boundingRect.minY, 3, accuracy: 0.01)
        XCTAssertEqual(ring.boundingRect.maxY, 21, accuracy: 0.01)
        let hill = SVGPath.parse("M0 236Q90 150 190 214T436 190V316H0Z")
        XCTAssertEqual(hill.boundingRect.maxX, 436, accuracy: 0.01)
        XCTAssertEqual(hill.boundingRect.maxY, 316, accuracy: 0.01)
    }

    func testEndsSayWhetherToKnockAgain() {
        XCTAssertEqual(End.of(13), .inviteInvalid)
        XCTAssertFalse(End.inviteInvalid.canKnockAgain)
        XCTAssertTrue(End.network.canKnockAgain)
        XCTAssertEqual(End.of(1234), .internal)
    }
}

/// The engine itself, linked into the app.
final class EngineTests: XCTestCase {
    func testTheEnginePassesItsSelfCheck() {
        XCTAssertTrue(Engine.selfCheck())
    }

    func testLinksAreToldApart() {
        XCTAssertFalse(Engine.isInvite("https://example.org/"))
        XCTAssertTrue(Engine.isRoomLink("https://getcloche.app/AbCdEfGhIjKlMnOpQrStUv"))
        XCTAssertEqual(Engine.roomMeta("not a link"), .badLink)
    }

    func testAWalkWithABadInviteEnds() {
        let ended = expectation(description: "ended")
        _ = Door.open(link: "https://example.org/", name: "Ama", call: false, camera: false, cameraOn: false, micOn: false, quiet: true,
                      host: nil, betaPass: nil, tone: nil, onStep: { _ in }, onRoom: { _ in }) { end in
            XCTAssertEqual(end, .badInvite)
            ended.fulfill()
        }
        wait(for: [ended], timeout: 10)
    }
}
