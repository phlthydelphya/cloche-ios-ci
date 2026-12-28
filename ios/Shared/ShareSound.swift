import AVFoundation

/// Turns any sound into what a share sends: 16-bit stereo at 48 kHz, interleaved.
final class Resampler {
    static let out = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 48_000, channels: 2, interleaved: true)!
    private var converter: AVAudioConverter?
    private var from: AVAudioFormat?

    func convert(_ pcm: AVAudioPCMBuffer) -> [Int16] {
        if from != pcm.format {
            from = pcm.format
            converter = AVAudioConverter(from: pcm.format, to: Self.out)
        }
        guard let converter, pcm.frameLength > 0 else { return [] }
        let capacity = AVAudioFrameCount(Double(pcm.frameLength) * 48_000 / pcm.format.sampleRate) + 64
        guard let out = AVAudioPCMBuffer(pcmFormat: Self.out, frameCapacity: capacity) else { return [] }
        var given = false
        var error: NSError?
        converter.convert(to: out, error: &error) { _, status in
            if given {
                status.pointee = .noDataNow
                return nil
            }
            given = true
            status.pointee = .haveData
            return pcm
        }
        guard error == nil, let data = out.int16ChannelData else { return [] }
        return Array(UnsafeBufferPointer(start: data[0], count: Int(out.frameLength) * 2))
    }
}
