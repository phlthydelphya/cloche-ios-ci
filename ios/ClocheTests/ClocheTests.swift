import XCTest
import CoreVideo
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
        let seen = ["ada", "Ada", "0", "0", "1", "1", "0", "1", "0", "aGk="].joined(separator: p)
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
        XCTAssertEqual(initials("ada"), "AD")
        XCTAssertEqual(initials("Ada Owusu"), "AO")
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
        _ = Door.open(link: "https://example.org/", name: "Ada", call: false, camera: false, cameraOn: false, micOn: false, quiet: true,
                      host: nil, betaPass: nil, tone: nil, onStep: { _ in }, onRoom: { _ in }) { end in
            XCTAssertEqual(end, .badInvite)
            ended.fulfill()
        }
        wait(for: [ended], timeout: 10)
    }
}

/// Android's LayoutTest, for the same rules.
final class LayoutTests: XCTestCase {
    private let room = [
        Seat(id: "me", name: "Me", you: true, video: true),
        Seat(id: "ada", name: "Ada", you: false, video: false),
        Seat(id: "bo", name: "bo", you: false, video: true),
        Seat(id: "cy", name: "Cy", you: false, video: true),
    ]

    private func ids(_ s: [Seat]) -> [String] { s.map(\.id) }

    func testTheGalleryPutsPinsThenTheSpeakerThenPicturesFirst() {
        XCTAssertEqual(ids(Layout.ordered(room, pins: [], active: nil, order: .activeSpeaker)), ["me", "bo", "cy", "ada"])
        XCTAssertEqual(ids(Layout.ordered(room, pins: [], active: "ada", order: .activeSpeaker)), ["ada", "me", "bo", "cy"])
        XCTAssertEqual(ids(Layout.ordered(room, pins: ["cy"], active: "ada", order: .activeSpeaker)), ["cy", "ada", "me", "bo"])
    }

    func testAlphabeticalIgnoresCaseAndTheSpeakerButKeepsPinsFirst() {
        XCTAssertEqual(ids(Layout.ordered(room, pins: [], active: "cy", order: .alphabetical)), ["ada", "bo", "cy", "me"])
        XCTAssertEqual(ids(Layout.ordered(room, pins: ["me"], active: nil, order: .alphabetical)), ["me", "ada", "bo", "cy"])
    }

    func testHidingSelfOrAudioOnlyDropsThem() {
        XCTAssertEqual(ids(Layout.shown(room, hideSelf: true, hideAudioOnly: false)), ["ada", "bo", "cy"])
        XCTAssertEqual(ids(Layout.shown(room, hideSelf: false, hideAudioOnly: true)), ["me", "bo", "cy"])
    }

    func testPinsToggleAndStopAtTheCap() {
        XCTAssertEqual(Layout.pin([], "a"), ["a"])
        XCTAssertEqual(Layout.pin(["a"], "a"), [])
        let full = (0..<Layout.multiPinMax).map(String.init)
        XCTAssertEqual(Layout.pin(full, "extra"), full)
    }

    func testTheStageIsThePinsElseTheSpeakerElseTheFirstOther() {
        let shown = ["me", "ada", "bo", "cy"], others = ["ada", "bo", "cy"]
        XCTAssertEqual(Layout.stage(ids: shown, others: others, pins: ["cy", "ada"], active: "bo", recent: [], multi: false), ["cy", "ada"])
        XCTAssertEqual(Layout.stage(ids: shown, others: others, pins: [], active: "bo", recent: [], multi: false), ["bo"])
        XCTAssertEqual(Layout.stage(ids: shown, others: others, pins: [], active: nil, recent: [], multi: false), ["ada"])
        XCTAssertEqual(Layout.stage(ids: ["me", "ada"], others: others, pins: ["cy"], active: "bo", recent: [], multi: false), ["ada"])
        XCTAssertEqual(Layout.stage(ids: ["me"], others: [], pins: [], active: nil, recent: [], multi: false), [])
    }

    func testTheMultiSpeakerStageIsTheRecentSpeakersFilledToTwo() {
        let shown = ["me", "ada", "bo", "cy", "di", "ed"], others = Array(shown.dropFirst())
        XCTAssertEqual(Layout.stage(ids: shown, others: others, pins: [], active: nil, recent: [], multi: true), ["ada", "bo"])
        XCTAssertEqual(Layout.stage(ids: shown, others: others, pins: [], active: "cy", recent: ["cy"], multi: true), ["cy", "ada"])
        XCTAssertEqual(Layout.stage(ids: shown, others: others, pins: [], active: "ed", recent: ["ed", "di", "cy", "bo", "ada"], multi: true), ["ed", "di", "cy", "bo"])
    }

    func testTheGridPicksTheLargestUprightTiles() {
        XCTAssertEqual(Layout.columns(1, width: 360, height: 480, gap: 8), 1)
        XCTAssertEqual(Layout.columns(2, width: 360, height: 960, gap: 8), 1)
        XCTAssertEqual(Layout.columns(4, width: 360, height: 480, gap: 8), 2)
        XCTAssertEqual(Layout.columns(9, width: 360, height: 480, gap: 8), 3)
    }

    func testDynamicRowsAreBalancedAndCoverEveryone() {
        XCTAssertEqual(Layout.rows(0, width: 360, height: 480), [])
        XCTAssertEqual(Layout.rows(1, width: 360, height: 480), [1])
        XCTAssertEqual(Layout.rows(5, width: 360, height: 480), [3, 2])
        for n in 1...12 { XCTAssertEqual(Layout.rows(n, width: 360, height: 480).reduce(0, +), n) }
    }

    func testTheStageShowsTheChosenShareOrBoth() {
        XCTAssertEqual(Layout.screens([], choice: nil), [])
        XCTAssertEqual(Layout.screens(["ada", "bo"], choice: nil), ["ada"])
        XCTAssertEqual(Layout.screens(["ada", "bo"], choice: "bo"), ["bo"])
        XCTAssertEqual(Layout.screens(["ada", "bo"], choice: RoomLayout.both), ["ada", "bo"])
        XCTAssertEqual(Layout.screens(["ada"], choice: "bo"), ["ada"])
        XCTAssertEqual(Layout.screens(["ada"], choice: RoomLayout.both), ["ada"])
    }
}

/// The file lines and words, as Android reads and says them.
final class FileTests: XCTestCase {
    private let f = RoomEvent.field

    func testAnOfferLineReads() {
        let line = ["file", "offer", "abc", "ada", "Ada", "0", "notes.pdf", "2048", "", "0", "1"].joined(separator: f)
        XCTAssertEqual(RoomEvent.parse(line), .file(.offer(id: "abc", from: "ada", fromName: "Ada", direct: false, name: "notes.pdf", size: 2048, drop: nil)))
    }

    func testTheRoomLineAndCaptureRead() {
        XCTAssertEqual(RoomEvent.parse(["file", "room", "off", "0", "1"].joined(separator: f)), .file(.room(block: .off, on: false, canSet: true)))
        XCTAssertEqual(RoomEvent.parse(["capture", "1"].joined(separator: f)), .capture(true))
        XCTAssertNil(RoomEvent.parse(["file", "offer", "abc"].joined(separator: f)))
    }

    func testSizesReadAsTheCapsSayThem() {
        XCTAssertEqual(sizeWords(1), "1 byte")
        XCTAssertEqual(sizeWords(2048), "2 KB")
        XCTAssertEqual(sizeWords(25 << 20), "25 MB")
        XCTAssertEqual(sizeWords(1_572_864), "1.5 MB")
    }

    func testSafeNamesAreOnePlainFile() {
        XCTAssertEqual(SafeName.of("../../etc/passwd"), "_.._etc_passwd")
        XCTAssertEqual(SafeName.of("  .hidden "), "hidden")
        XCTAssertEqual(SafeName.of(""), "file")
    }
}

final class EffectsTests: XCTestCase {
    func testEffectsStartOffAndKeepWhatIsOn() throws {
        var e = CameraEffects()
        XCTAssertFalse(e.any)
        e.blur = true
        e.follow = .group
        XCTAssertEqual(e.count, 2)
        let back = try JSONDecoder().decode(CameraEffects.self, from: JSONEncoder().encode(e))
        XCTAssertEqual(back, e)
    }

    func testNoEffectsLeavesTheFrameAsItIs() {
        var pixels: CVPixelBuffer?
        CVPixelBufferCreate(nil, 64, 48, kCVPixelFormatType_420YpCbCr8BiPlanarFullRange, nil, &pixels)
        let box = EffectsBox()
        XCTAssertTrue(box.process(pixels!) === pixels!)
        box.current.grain = true
        let out = box.process(pixels!)
        XCTAssertEqual(CVPixelBufferGetWidth(out), 64)
        XCTAssertEqual(CVPixelBufferGetPixelFormatType(out), kCVPixelFormatType_420YpCbCr8BiPlanarFullRange)
    }
}

final class NotesTests: XCTestCase {
    func testTheNotesLineReads() {
        let f = RoomEvent.field
        XCTAssertEqual(RoomEvent.parse(["notes", "1", "0", "1"].joined(separator: f)), .notes(paid: true, on: false, lapsed: true))
        XCTAssertNil(RoomEvent.parse(["notes", "1"].joined(separator: f)))
    }

    func testALongCallIsCutIntoPartsAndItsStartLeftOut() {
        let line = String(repeating: "a", count: 1000)
        let short = NoteMaker.parts(["Ada: hi", "You: hello"])
        XCTAssertEqual(short.parts, ["Ada: hi\nYou: hello"])
        XCTAssertFalse(short.partial)
        let long = NoteMaker.parts(Array(repeating: line, count: 60))
        XCTAssertEqual(long.parts.count, NoteMaker.rounds)
        XCTAssertTrue(long.partial)
        XCTAssertTrue(long.parts.allSatisfy { $0.count <= NoteMaker.part })
    }
}
