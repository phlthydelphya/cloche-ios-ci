//! C ABI over the engine for the iOS app (`ios/`). `include/cloche_engine.h`
//! declares these exports; change both together. Panics never cross into Swift:
//! each export catches them and answers false.

use std::panic::catch_unwind;

use cloche_mls::Client;
use cloche_session::{room_meta, Meta};

/// The crypto backend's known answers, an MLS group of one, and the session's
/// room lookup on an empty link (refused before any network use).
fn self_check() -> bool {
    cloche_primitives::self_check(cloche_primitives::backend()).is_ok()
        && Client::new(b"cloche-self-check")
            .and_then(|mut client| client.create_group(b"cloche-self-check"))
            .is_ok()
        && matches!(room_meta(""), Meta::BadLink)
}

/// The two-member call of `cloche_rtc::selftest` inside this process: true if
/// the receiver opened frames and refused none.
#[cfg(target_os = "ios")]
fn media_check() -> bool {
    let Ok(runtime) = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    else {
        return false;
    };
    runtime
        .block_on(cloche_rtc::selftest::loopback(
            cloche_primitives::backend(),
            true,
            true,
        ))
        .is_ok_and(|r| r.opened > 0 && r.not_enabled == 0 && r.other == 0)
}

#[no_mangle]
pub extern "C" fn cloche_self_check() -> bool {
    catch_unwind(self_check).unwrap_or(false)
}

/// Blocks for a few seconds: call it off the main thread.
#[cfg(target_os = "ios")]
#[no_mangle]
pub extern "C" fn cloche_media_check() -> bool {
    catch_unwind(media_check).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_build_passes_its_self_check() {
        assert!(cloche_self_check());
    }
}
