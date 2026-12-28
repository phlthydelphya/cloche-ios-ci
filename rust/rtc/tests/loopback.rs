//! The in-process call of `cloche_rtc::selftest` on this machine. Android runs
//! the same call from the app (android/app/src/androidTest).

use cloche_primitives::Primitives;
use cloche_rtc::selftest::{loopback, Received};

fn p() -> &'static dyn Primitives {
    cloche_primitives::all_backends()[0]
}

#[tokio::test(flavor = "multi_thread")]
async fn sealed_audio_reaches_the_other_member() {
    let r = loopback(p(), true, true).await.unwrap();
    assert!(r.opened > 50, "B opened only {} frames", r.opened);
    assert_eq!((r.not_enabled, r.other), (0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_sent_before_an_epoch() {
    // B's transform never saw a frame: A sent none, sealed or plain.
    let r = loopback(p(), false, true).await.unwrap();
    assert_eq!(
        r,
        Received {
            opened: 0,
            not_enabled: 0,
            other: 0
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_decoded_before_an_epoch() {
    let r = loopback(p(), true, false).await.unwrap();
    assert_eq!((r.opened, r.other), (0, 0));
    assert!(
        r.not_enabled > 50,
        "B refused only {} frames",
        r.not_enabled
    );
}
