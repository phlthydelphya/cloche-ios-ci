//! On Android the app's library must export libwebrtc's JNI natives
//! (`Java_livekit_org_webrtc_*`, called by `libwebrtc.jar`). They live in
//! libwebrtc.a and nothing in Rust references them, so the linker is told to
//! keep and export them. Needs LK_CUSTOM_WEBRTC (third_party/livekit/README.md).

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=LK_CUSTOM_WEBRTC");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        webrtc_sys_build::configure_jni_symbols().expect("libwebrtc JNI symbols");
    }
}
