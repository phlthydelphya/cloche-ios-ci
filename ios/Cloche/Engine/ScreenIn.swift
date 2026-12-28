import Darwin
import Foundation
import QuartzCore

/// Takes the pictures the screen broadcast sends and gives them to the room:
/// the first starts the share, the broadcast ending stops it. One broadcast
/// at a time, while the app is in a room.
final class ScreenIn: @unchecked Sendable {
    /// The room to share into.
    var door: Door? {
        get { lock.lock(); defer { lock.unlock() }; return held }
        set { lock.lock(); held = newValue; lock.unlock() }
    }
    /// Whether the share is on, or why it could not start.
    @MainActor var changed: (_ on: Bool, _ note: String?) -> Void = { _, _ in }

    private let lock = NSLock()
    private weak var held: Door?
    private var listener: Int32 = -1
    private var client: Int32 = -1
    private var path: String?

    /// Waits for a broadcast. False when the app group isn't there (an unsigned build).
    @discardableResult func open() -> Bool {
        lock.lock()
        defer { lock.unlock() }
        guard listener < 0, let path = ScreenPipe.path else { return listener >= 0 }
        let fd = ScreenPipe.socket(path, listen: true)
        guard fd >= 0 else { return false }
        listener = fd
        self.path = path
        let thread = Thread { [weak self] in self?.accepting(fd) }
        thread.name = "Cloche screen in"
        thread.start()
        return true
    }

    /// Ends the broadcast now on, if there is one; the broadcast stops itself.
    func end() {
        lock.lock()
        let c = client
        lock.unlock()
        if c >= 0 { shutdown(c, SHUT_RDWR) }
    }

    /// Ends any broadcast and stops waiting for one.
    func close() {
        lock.lock()
        let (l, c, p) = (listener, client, path)
        listener = -1
        path = nil
        lock.unlock()
        if c >= 0 { shutdown(c, SHUT_RDWR) }
        if l >= 0 {
            shutdown(l, SHUT_RDWR)
            Darwin.close(l)
        }
        if let p { unlink(p) }
    }

    private func accepting(_ fd: Int32) {
        while true {
            let c = accept(fd, nil, nil)
            if c < 0 {
                if errno == EINTR { continue }
                return
            }
            var one: Int32 = 1
            setsockopt(c, SOL_SOCKET, SO_NOSIGPIPE, &one, socklen_t(MemoryLayout<Int32>.size))
            lock.lock()
            let busy = client >= 0
            if !busy { client = c }
            lock.unlock()
            if busy {
                Darwin.close(c)
                continue
            }
            serve(c)
            lock.lock()
            client = -1
            lock.unlock()
            Darwin.close(c)
        }
    }

    private func serve(_ c: Int32) {
        var head = [UInt32](repeating: 0, count: ScreenPipe.headerSize / 4)
        var body: [UInt8] = []
        var size: (width: Int, height: Int)?
        var sound: [Int16] = []
        var pending: [Int16] = []
        defer {
            if size != nil {
                door?.shareStop()
                tell(false, nil)
            }
        }
        while true {
            let got = head.withUnsafeMutableBytes { ScreenPipe.read(c, $0.baseAddress!, ScreenPipe.headerSize) }
            guard got else { return }
            if head[0] == ScreenPipe.soundMagic {
                let n = Int(head[1])
                guard n > 0, n <= 96_000 else { return }
                if sound.count != n { sound = [Int16](repeating: 0, count: n) }
                guard sound.withUnsafeMutableBytes({ ScreenPipe.read(c, $0.baseAddress!, n * 2) }) else { return }
                // Sound before the first picture has no share to go to.
                guard size != nil else { continue }
                pending.append(contentsOf: sound)
                let feed = Door.soundFeed
                var at = 0
                while pending.count - at >= feed {
                    door?.screenSound(Array(pending[at..<(at + feed)]))
                    at += feed
                }
                pending.removeFirst(at)
                if pending.count > feed * 50 { pending.removeAll() }
                continue
            }
            guard head[0] == ScreenPipe.magic else { return }
            let w = Int(head[1]), h = Int(head[2])
            guard w >= 2, h >= 2, w <= 4096, h <= 4096 else { return }
            let n = ScreenPipe.body(w, h)
            if body.count != n { body = [UInt8](repeating: 0, count: n) }
            guard body.withUnsafeMutableBytes({ ScreenPipe.read(c, $0.baseAddress!, n) }) else { return }
            if size == nil {
                guard door?.shareStart(width: w, height: h, sound: true) == true else {
                    tell(false, shareNoCall)
                    return
                }
                size = (w, h)
                tell(true, nil)
            }
            // The room's share keeps the size it started at.
            guard let size, size == (w, h) else { continue }
            let us = Int64(CACurrentMediaTime() * 1_000_000)
            body.withUnsafeBufferPointer { b in
                guard let p = b.baseAddress else { return }
                door?.screenFrame(
                    y: p, yLength: w * h, yStride: w,
                    uv: p + w * h, uvLength: w * (h / 2), uvStride: w,
                    width: w, height: h, timestampUs: us
                )
            }
        }
    }

    private func tell(_ on: Bool, _ note: String?) {
        Task { @MainActor [weak self] in self?.changed(on, note) }
    }
}

let shareFull = "Your screen wasn’t shared: every place for a share is taken."
let shareRate = "Your screen wasn’t shared. Give it a moment, then try again."
let shareGuestOff = "The host turned off screen sharing for guests."
let shareNoCall = "Your screen wasn’t shared: the call isn’t connected yet."
