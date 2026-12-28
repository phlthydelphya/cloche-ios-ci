//! Media on Android. libwebrtc needs the app's JavaVM and Context before the
//! first peer connection: `Native.mediaInit` gives it both.

use cloche_rtc::libwebrtc::android::initialize_android_context;
use cloche_rtc::selftest::loopback;
use cloche_rtc::Audio;
use cloche_session::CallVideo;
use jni::objects::{JClass, JObject, JString};
use jni::sys::{jboolean, jint, jlong, jlongArray, JNI_FALSE, JNI_TRUE};
use jni::JNIEnv;

use crate::{guard, jbool, walk};

/// Hands libwebrtc this process's JavaVM and `context` (the application
/// context). Idempotent. False if libwebrtc could not take them.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_mediaInit(
    env: JNIEnv,
    _class: JClass,
    context: JObject,
) -> jboolean {
    guard(JNI_FALSE, || {
        let Ok(vm) = env.get_java_vm() else {
            return JNI_FALSE;
        };
        jbool(initialize_android_context(&vm, &context))
    })
}

/// As `doorEnter`, and once in the room joins the call with the device's
/// microphone and speaker, and with `video` (a `videoNew` handle, or 0 for
/// none): its camera, and the room's cameras; `quiet` turns on the
/// microphone's noise suppression. Call `mediaInit` first, and only with the
/// microphone permission granted.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`; `video` is 0 or a live
/// handle from `videoNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorEnterCall(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    link: JString,
    name: JString,
    listener: JObject,
    video: jlong,
    quiet: jboolean,
) -> jint {
    let quiet = quiet == JNI_TRUE;
    let video = guard(None, || unsafe { crate::video::video(video) })
        .map_or_else(CallVideo::default, |v| v.call());
    walk(
        &mut env,
        handle,
        &link,
        &name,
        &listener,
        |d, link, name, on_step| d.enter_call(link, name, Audio::Device { quiet }, video, on_step),
    )
}

/// As `doorEnterCall`, for a host: opens a new room on the server at
/// `origin` and hosts it in the call. The invite link and the knocks come
/// to `listener.onRoom`.
///
/// # Safety (Kotlin's side)
/// As `doorEnterCall`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorHostCall(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    origin: JString,
    name: JString,
    listener: JObject,
    video: jlong,
    quiet: jboolean,
) -> jint {
    let quiet = quiet == JNI_TRUE;
    let video = guard(None, || unsafe { crate::video::video(video) })
        .map_or_else(CallVideo::default, |v| v.call());
    walk(
        &mut env,
        handle,
        &origin,
        &name,
        &listener,
        |d, origin, name, on_step| {
            d.host_call(origin, name, Audio::Device { quiet }, video, on_step)
        },
    )
}

/// Runs `cloche_rtc::selftest::loopback` in this process and returns what B
/// received: `[opened, notEnabled, other]`. Throws IllegalStateException if
/// the call could not run. Call `mediaInit` first.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_mediaLoopback(
    mut env: JNIEnv,
    _class: JClass,
    sender_ready: jboolean,
    receiver_ready: jboolean,
) -> jlongArray {
    let null = std::ptr::null_mut();
    let result = guard(Err("the self-test panicked".to_string()), || {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        runtime.block_on(loopback(
            cloche_primitives::backend(),
            sender_ready != JNI_FALSE,
            receiver_ready != JNI_FALSE,
        ))
    });
    let received = match result {
        Ok(r) => [r.opened, r.not_enabled, r.other].map(|n| n as i64),
        Err(e) => {
            let _ = env.throw_new("java/lang/IllegalStateException", e);
            return null;
        }
    };
    let Ok(array) = env.new_long_array(3) else {
        return null;
    };
    if env.set_long_array_region(&array, 0, &received).is_err() {
        return null;
    }
    array.into_raw()
}
