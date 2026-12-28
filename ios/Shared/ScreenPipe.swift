import Darwin
import Foundation

/// How the screen broadcast hands its pictures and sound to the app: a Unix
/// socket in the app group's shared folder, each picture a 32-byte header
/// (`magic`, width, height, then zeros) and the NV12 planes packed row after
/// row, each piece of sound a header (`soundMagic`, its sample count) and the
/// samples.
enum ScreenPipe {
    static let group = "group.app.getcloche.cloche"
    /// The longest side sent, as Android's ScreenShare.
    static let maxSide = 1280
    static let magic: UInt32 = 0x434C_5343
    /// A message of sound instead: header[1] is the count of 16-bit samples that follow,
    /// stereo at 48 kHz, interleaved.
    static let soundMagic: UInt32 = 0x434C_5341
    static let headerSize = 32

    static var path: String? {
        FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: group)?
            .appendingPathComponent("screen.sock").path
    }

    /// The share's size for a screen of `width` × `height`: even, longest side at most `maxSide`.
    static func size(_ width: Int, _ height: Int) -> (width: Int, height: Int) {
        let scale = min(1.0, Double(maxSide) / Double(max(width, height, 1)))
        func even(_ n: Double) -> Int { max(2, Int(n) / 2 * 2) }
        return (even(Double(width) * scale), even(Double(height) * scale))
    }

    /// Bytes of one packed picture after its header.
    static func body(_ width: Int, _ height: Int) -> Int { width * height + width * (height / 2) }

    /// A stream socket that never raises SIGPIPE, bound or connected to `path`.
    static func socket(_ path: String, listen: Bool) -> Int32 {
        var a = sockaddr_un()
        a.sun_family = sa_family_t(AF_UNIX)
        let bytes = Array(path.utf8)
        guard bytes.count < MemoryLayout.size(ofValue: a.sun_path) else { return -1 }
        withUnsafeMutableBytes(of: &a.sun_path) { $0.copyBytes(from: bytes) }
        let fd = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { return -1 }
        var one: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &one, socklen_t(MemoryLayout<Int32>.size))
        let len = socklen_t(MemoryLayout<sockaddr_un>.size)
        let ok = withUnsafePointer(to: &a) { p in
            p.withMemoryRebound(to: sockaddr.self, capacity: 1) { s in
                if listen {
                    unlink(path)
                    return bind(fd, s, len) == 0 && Darwin.listen(fd, 1) == 0
                }
                return connect(fd, s, len) == 0
            }
        }
        if !ok {
            close(fd)
            return -1
        }
        return fd
    }

    static func write(_ fd: Int32, _ p: UnsafeRawPointer, _ n: Int) -> Bool {
        var done = 0
        while done < n {
            let r = Darwin.write(fd, p + done, n - done)
            if r < 0, errno == EINTR { continue }
            if r <= 0 { return false }
            done += r
        }
        return true
    }

    static func read(_ fd: Int32, _ p: UnsafeMutableRawPointer, _ n: Int) -> Bool {
        var done = 0
        while done < n {
            let r = Darwin.read(fd, p + done, n - done)
            if r < 0, errno == EINTR { continue }
            if r <= 0 { return false }
            done += r
        }
        return true
    }
}
