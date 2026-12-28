//! A device call on a machine whose audio module does not start (no sound
//! device or audio service) goes on without sound, instead of failing. Run it
//! as is and once more with no sound device, both must pass:
//! `bwrap --dev-bind / / --dev /dev --tmpfs /run/user <test binary>`
//! (`--dev /dev` hides /dev/snd, the tmpfs hides PipeWire and PulseAudio).

use std::sync::{Arc, Mutex};

use cloche_primitives::Primitives;
use cloche_rtc::{device_audio_ready, Audio, Call, Video};
use rustwinui_engine::media::Media;

fn p() -> &'static dyn Primitives {
    cloche_primitives::all_backends()[0]
}

#[test]
fn a_device_call_starts_with_or_without_sound() {
    let ready = device_audio_ready();
    eprintln!("sound device: {ready}");
    let media = Arc::new(Mutex::new(Media::new(1)));
    let call = Call::new(p(), media, Audio::Device { quiet: false }, Video::default())
        .expect("a device call starts even with no sound device");
    assert_eq!(call.no_sound(), !ready);
    call.close();
}
