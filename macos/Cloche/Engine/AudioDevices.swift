import CoreAudio
import Foundation

/// A microphone or speaker the Mac has, as Core Audio lists it.
struct AudioDevice: Identifiable, Hashable {
    /// Core Audio's unique id: stays the same across restarts, and is what Settings keeps.
    let uid: String
    let name: String
    let id: AudioDeviceID

    /// What the engine is told: macOS's audio module has no ids, so it is found by name.
    var engineID: String { "name:" + name }
}

/// The Mac's microphones and speakers, for Settings and getting ready.
enum AudioDevices {
    static func inputs() -> [AudioDevice] { all().filter { has($0.id, scope: kAudioDevicePropertyScopeInput) } }
    static func outputs() -> [AudioDevice] { all().filter { has($0.id, scope: kAudioDevicePropertyScopeOutput) } }

    /// The device for a kept uid, or nil when it is gone or none was chosen.
    static func find(_ uid: String, in list: [AudioDevice]) -> AudioDevice? {
        uid.isEmpty ? nil : list.first { $0.uid == uid }
    }

    private static func all() -> [AudioDevice] {
        var address = AudioObjectPropertyAddress(
            mSelector: kAudioHardwarePropertyDevices,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        var size: UInt32 = 0
        guard AudioObjectGetPropertyDataSize(AudioObjectID(kAudioObjectSystemObject), &address, 0, nil, &size) == noErr else { return [] }
        var ids = [AudioDeviceID](repeating: 0, count: Int(size) / MemoryLayout<AudioDeviceID>.size)
        guard AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &address, 0, nil, &size, &ids) == noErr else { return [] }
        return ids.compactMap { id in
            guard let uid = string(id, kAudioDevicePropertyDeviceUID),
                  let name = string(id, kAudioObjectPropertyName) else { return nil }
            return AudioDevice(uid: uid, name: name, id: id)
        }
    }

    private static func string(_ id: AudioDeviceID, _ selector: AudioObjectPropertySelector) -> String? {
        var address = AudioObjectPropertyAddress(mSelector: selector, mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain)
        var value: Unmanaged<CFString>?
        var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
        guard AudioObjectGetPropertyData(id, &address, 0, nil, &size, &value) == noErr, let value else { return nil }
        return value.takeRetainedValue() as String
    }

    private static func has(_ id: AudioDeviceID, scope: AudioObjectPropertyScope) -> Bool {
        var address = AudioObjectPropertyAddress(mSelector: kAudioDevicePropertyStreams, mScope: scope, mElement: kAudioObjectPropertyElementMain)
        var size: UInt32 = 0
        return AudioObjectGetPropertyDataSize(id, &address, 0, nil, &size) == noErr && size > 0
    }
}
