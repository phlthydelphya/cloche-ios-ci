//! JNI over the engine for the Android app (`android/`, class
//! `app.getcloche.cloche.engine.Native`). The codes here are the contract with
//! `Native.kt`; change both together.
//!
//! A door is an `Arc<Door>` passed to Kotlin as a `long`. Every call that uses
//! it takes its own reference, so `doorFree` while `doorEnter` still runs on
//! another thread cannot free the door under it. Panics never cross into the
//! JVM: each export catches them and answers with a failure code.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Arc;

use cloche_session::files::{fid_from_text, fid_text, FileEvent, FileId, NewFile};
use cloche_session::{
    room_meta, Answer, Directive, Door, End, Listener, Meta, NotSent, RoomEvent, RoomRules, Rule,
    Step, TokenRefusal,
};
use jni::objects::{JByteArray, JClass, JObject, JString, JValue};
use jni::sys::{jboolean, jdouble, jint, jlong, jstring, JNI_FALSE, JNI_TRUE};
use jni::JNIEnv;
use room::FIELD;
use rustwinui_engine::admission::Decision;
use rustwinui_engine::guest::ServerOutcome;

#[cfg(target_os = "android")]
mod media;
pub mod planes;
pub mod room;
#[cfg(target_os = "android")]
mod video;

pub const STEP_CONNECTING: jint = 0;
pub const STEP_KNOCKING: jint = 1;
pub const STEP_JOINING: jint = 2;
pub const STEP_IN_ROOM: jint = 3;
pub const STEP_RETURNED: jint = 4;

pub const END_LEFT: jint = 0;
pub const END_NOT_NOW: jint = 1;
pub const END_DENIED: jint = 2;
pub const END_PASSWORD: jint = 3;
pub const END_INCOMPATIBLE: jint = 4;
pub const END_EXPIRED: jint = 10;
pub const END_NO_HOST: jint = 11;
pub const END_FULL: jint = 12;
pub const END_INVITE_INVALID: jint = 13;
pub const END_LOCKED: jint = 14;
pub const END_BAD_INVITE: jint = 20;
pub const END_REFUSED: jint = 21;
pub const END_CLOSED: jint = 22;
pub const END_NETWORK: jint = 23;
pub const END_LOCAL: jint = 24;
pub const END_REMOVED: jint = 25;
pub const END_OUT_OF_STEP: jint = 26;
pub const END_MEDIA: jint = 27;
pub const END_ENDED: jint = 28;
pub const END_PASS_REQUIRED: jint = 29;
/// The server opened no room for the host token (`TokenRefusal`).
pub const END_TOKEN_INVALID: jint = 30;
pub const END_TOKEN_NOT_ACTIVE: jint = 31;
pub const END_TOKEN_EXPIRED: jint = 32;
pub const END_TOKEN_LIMIT: jint = 33;
/// A bad argument from Kotlin, or a panic caught at this boundary.
pub const END_INTERNAL: jint = 99;

/// `doorSay`'s answers other than a message id (ids start at 1).
pub const SAY_NOT_IN_ROOM: jlong = -1;
pub const SAY_SIZE: jlong = -2;
/// `doorSayTo`: the person is not in the room.
pub const SAY_GONE: jlong = -3;

fn said(r: Result<u64, NotSent>) -> jlong {
    match r {
        Ok(id) => jlong::try_from(id).unwrap_or(SAY_NOT_IN_ROOM),
        Err(NotSent::NotInRoom) => SAY_NOT_IN_ROOM,
        Err(NotSent::Size) => SAY_SIZE,
        Err(NotSent::Gone) => SAY_GONE,
    }
}

pub fn step_code(s: Step) -> jint {
    match s {
        Step::Connecting => STEP_CONNECTING,
        Step::Knocking => STEP_KNOCKING,
        Step::Joining => STEP_JOINING,
        Step::InRoom => STEP_IN_ROOM,
        // The Android app has no words of its own for a re-knock yet: the
        // same as being sent back, the call ends and the knock starts over.
        Step::Returned | Step::Reknocking => STEP_RETURNED,
    }
}

pub fn end_code(e: End) -> jint {
    match e {
        End::Left => END_LEFT,
        End::Host(Decision::NotNow) => END_NOT_NOW,
        End::Host(Decision::Denied) => END_DENIED,
        End::Host(Decision::Password) => END_PASSWORD,
        End::Host(Decision::IncompatibleClient) => END_INCOMPATIBLE,
        End::Server(ServerOutcome::Expired) => END_EXPIRED,
        End::Server(ServerOutcome::NoHost) => END_NO_HOST,
        End::Server(ServerOutcome::Full) => END_FULL,
        End::Server(ServerOutcome::InviteInvalid) => END_INVITE_INVALID,
        End::Server(ServerOutcome::Locked) => END_LOCKED,
        End::BadInvite => END_BAD_INVITE,
        End::Refused => END_REFUSED,
        End::Closed => END_CLOSED,
        End::Network => END_NETWORK,
        End::Local => END_LOCAL,
        End::Removed => END_REMOVED,
        End::OutOfStep => END_OUT_OF_STEP,
        End::Media => END_MEDIA,
        End::Ended => END_ENDED,
        End::PassRequired => END_PASS_REQUIRED,
        End::HostToken(TokenRefusal::Invalid) => END_TOKEN_INVALID,
        End::HostToken(TokenRefusal::NotActive) => END_TOKEN_NOT_ACTIVE,
        End::HostToken(TokenRefusal::Expired) => END_TOKEN_EXPIRED,
        End::HostToken(TokenRefusal::ConcurrentLimit) => END_TOKEN_LIMIT,
    }
}

/// The start-up self-check of this build's crypto. On `false` the app must not start.
pub fn self_check() -> bool {
    cloche_primitives::self_check(cloche_primitives::backend()).is_ok()
}

/// Whether `link` is a Cloche invite this build can use.
pub fn is_invite(link: &str) -> bool {
    rustwinui_engine::invite::parse_invite(link).is_ok()
}

/// Whether `link` is a bare room link: the room's address with no invite
/// code, sent apart from the password.
pub fn is_room_link(link: &str) -> bool {
    rustwinui_engine::invite::parse_room_link(link).is_ok()
}

/// A rule from its text, as [`rule`] writes it.
fn rule_of(text: &str) -> Option<Rule> {
    match text {
        "on" => Some(Rule::On),
        "off" => Some(Rule::Off),
        "any" => Some(Rule::Any),
        _ => None,
    }
}

pub(crate) fn rule(r: Rule) -> &'static str {
    match r {
        Rule::On => "on",
        Rule::Off => "off",
        Rule::Any => "any",
    }
}

/// `room_meta` as one line: `open␟camera␟mic` (each `on`, `off` or `any`,
/// fields apart by [`FIELD`]),
/// `missing`, `offline` or `bad`.
pub fn meta_line(meta: Meta) -> String {
    match meta {
        Meta::Open(rules) => {
            let r = rules.unwrap_or_default();
            format!("open{FIELD}{}{FIELD}{}", rule(r.camera), rule(r.mic))
        }
        Meta::Missing => "missing".into(),
        Meta::Offline => "offline".into(),
        Meta::BadLink => "bad".into(),
    }
}

fn guard<T>(fallback: T, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(fallback)
}

fn jbool(b: bool) -> jboolean {
    if b {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

fn string(env: &mut JNIEnv, s: &JString) -> Option<String> {
    env.get_string(s).ok().map(Into::into)
}

/// A new reference to the door behind `handle`, or `None` for 0.
///
/// # Safety
/// `handle` is 0 or came from `doorNew` and has not been passed to `doorFree`.
unsafe fn door(handle: jlong) -> Option<Arc<Door>> {
    let ptr = handle as *const Door;
    if ptr.is_null() {
        return None;
    }
    Arc::increment_strong_count(ptr);
    Some(Arc::from_raw(ptr))
}

#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_selfCheck(
    _env: JNIEnv,
    _class: JClass,
) -> jboolean {
    guard(JNI_FALSE, || jbool(self_check()))
}

#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_isInvite(
    mut env: JNIEnv,
    _class: JClass,
    link: JString,
) -> jboolean {
    guard(JNI_FALSE, || {
        jbool(string(&mut env, &link).is_some_and(|l| is_invite(&l)))
    })
}

#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_isRoomLink(
    mut env: JNIEnv,
    _class: JClass,
    link: JString,
) -> jboolean {
    guard(JNI_FALSE, || {
        jbool(string(&mut env, &link).is_some_and(|l| is_room_link(&l)))
    })
}

/// The room's name `link` carries ('' if none): shown on this device only.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_roomName(
    mut env: JNIEnv,
    _class: JClass,
    link: JString,
) -> jstring {
    let name = guard(String::new(), || {
        string(&mut env, &link)
            .map_or_else(String::new, |l| rustwinui_engine::invite::room_name(&l))
    });
    env.new_string(name)
        .map_or(std::ptr::null_mut(), |s| s.into_raw())
}

/// `link` with the room's `name` added to its fragment
/// (`invite::with_room_name`); `link` as it is if there is no name.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_withRoomName(
    mut env: JNIEnv,
    _class: JClass,
    link: JString,
    name: JString,
) -> jstring {
    let named = guard(None, || {
        let link = string(&mut env, &link)?;
        let name = string(&mut env, &name).unwrap_or_default();
        Some(rustwinui_engine::invite::with_room_name(&link, &name))
    });
    named
        .and_then(|n| env.new_string(n).ok())
        .map_or(std::ptr::null_mut(), |s| s.into_raw())
}

/// The name a host typed, cleaned to one short line (`invite::clean_room_name`).
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_cleanRoomName(
    mut env: JNIEnv,
    _class: JClass,
    name: JString,
) -> jstring {
    let clean = guard(String::new(), || {
        string(&mut env, &name).map_or_else(String::new, |n| {
            rustwinui_engine::invite::clean_room_name(&n)
        })
    });
    env.new_string(clean)
        .map_or(std::ptr::null_mut(), |s| s.into_raw())
}

/// The meta of the room `link` names, as [`meta_line`]. Blocks on the
/// network: call it off the main thread.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_roomMeta(
    mut env: JNIEnv,
    _class: JClass,
    link: JString,
) -> jstring {
    let line = guard(meta_line(Meta::Offline), || {
        string(&mut env, &link)
            .map_or_else(|| meta_line(Meta::BadLink), |l| meta_line(room_meta(&l)))
    });
    env.new_string(line)
        .map_or(std::ptr::null_mut(), |s| s.into_raw())
}

#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorNew(
    _env: JNIEnv,
    _class: JClass,
) -> jlong {
    guard(0, || Arc::into_raw(Arc::new(Door::new())) as jlong)
}

/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorCancel(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) {
    guard((), || {
        if let Some(d) = unsafe { door(handle) } {
            d.cancel();
        }
    })
}

/// Blocks until the walk ends; calls `listener.onStep(int)` and
/// `listener.onRoom(String)` on this thread.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorEnter(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    link: JString,
    name: JString,
    listener: JObject,
) -> jint {
    walk(
        &mut env,
        handle,
        &link,
        &name,
        &listener,
        |d, link, name, on_step| d.enter(link, name, on_step),
    )
}

/// As `doorEnter`, for a host: opens a new room on the server at `origin`
/// and keeps it, without a call.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorHost(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    origin: JString,
    name: JString,
    listener: JObject,
) -> jint {
    walk(
        &mut env,
        handle,
        &origin,
        &name,
        &listener,
        |d, origin, name, on_step| d.host(origin, name, on_step),
    )
}

/// The beta pass `doorHost` opens its room with; null for none.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorBetaPass(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    pass: JString,
) {
    guard((), || {
        if let Some(d) = unsafe { door(handle) } {
            let pass = (!pass.is_null()).then(|| string(&mut env, &pass)).flatten();
            d.set_beta_pass(pass);
        }
    })
}

/// `doorEnter`'s body: `enter` is the walk to take on the door.
fn walk(
    env: &mut JNIEnv,
    handle: jlong,
    link: &JString,
    name: &JString,
    listener: &JObject,
    enter: impl FnOnce(&Door, &str, &str, &mut dyn Listener) -> End,
) -> jint {
    guard(END_INTERNAL, || {
        let Some(d) = (unsafe { door(handle) }) else {
            return END_INTERNAL;
        };
        let (Some(link), Some(name)) = (string(env, link), string(env, name)) else {
            return END_INTERNAL;
        };
        let end = enter(
            &d,
            &link,
            &name,
            &mut Kotlin {
                env,
                listener,
                door: &d,
            },
        );
        end_code(end)
    })
}

/// The Kotlin listener, called on the walk's own thread.
struct Kotlin<'a, 'e, 'o> {
    env: &'a mut JNIEnv<'e>,
    listener: &'a JObject<'o>,
    door: &'a Door,
}

impl Listener for Kotlin<'_, '_, '_> {
    fn step(&mut self, s: Step) {
        let told = self.env.call_method(
            self.listener,
            "onStep",
            "(I)V",
            &[JValue::Int(step_code(s))],
        );
        if told.is_err() {
            // The listener threw: clear it so this thread can go on, and stop.
            let _ = self.env.exception_clear();
            self.door.cancel();
        }
    }

    fn room(&mut self, e: RoomEvent) {
        // A file's bytes cross as bytes, never as text in a line.
        if let RoomEvent::File(FileEvent::Chunk { fid, at, bytes }) = &e {
            let listener = self.listener;
            let told = self
                .env
                .with_local_frame(3, |env| -> jni::errors::Result<()> {
                    let id = env.new_string(fid_text(fid))?;
                    let data = env.byte_array_from_slice(bytes)?;
                    env.call_method(
                        listener,
                        "onFileChunk",
                        "(Ljava/lang/String;J[B)V",
                        &[
                            JValue::Object(&id),
                            JValue::Long(jlong::from(*at)),
                            JValue::Object(&data),
                        ],
                    )?;
                    Ok(())
                });
            if told.is_err() {
                let _ = self.env.exception_clear();
                self.door.cancel();
            }
            return;
        }
        let Some(line) = room::line(&e) else {
            return;
        };
        let listener = self.listener;
        // A frame of its own, so a long call's events don't pile up local refs.
        let told = self
            .env
            .with_local_frame(2, |env| -> jni::errors::Result<()> {
                let s = env.new_string(&line)?;
                env.call_method(
                    listener,
                    "onRoom",
                    "(Ljava/lang/String;)V",
                    &[JValue::Object(&s)],
                )?;
                Ok(())
            });
        if told.is_err() {
            let _ = self.env.exception_clear();
            self.door.cancel();
        }
    }
}

/// Answers the knock of `id`: 0 Let in, 1 Not now, 2 Not today. A co-host
/// asks the host to, and has no Not now. False when neither the host nor a
/// co-host, or for another answer.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorAnswer(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    id: JString,
    answer: jint,
) -> jboolean {
    guard(JNI_FALSE, || {
        let answer = match answer {
            0 => Answer::LetIn,
            1 => Answer::NotNow,
            2 => Answer::Deny,
            _ => return JNI_FALSE,
        };
        match (unsafe { door(handle) }, string(&mut env, &id)) {
            (Some(d), Some(id)) => jbool(d.answer(&id, answer)),
            _ => JNI_FALSE,
        }
    })
}

/// Lets everyone waiting in; a co-host asks the host to. False when neither
/// the host nor a co-host.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorAdmitAll(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jboolean {
    guard(JNI_FALSE, || {
        unsafe { door(handle) }.map_or(JNI_FALSE, |d| jbool(d.admit_all()))
    })
}

/// Host: a fresh invite link in place of every one before it, or, not to
/// `renew`, none. False when not hosting.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorChangeInvites(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
    renew: jboolean,
) -> jboolean {
    guard(JNI_FALSE, || {
        unsafe { door(handle) }.map_or(JNI_FALSE, |d| jbool(d.change_invites(renew != JNI_FALSE)))
    })
}

/// Host: asks everyone to compare the room code. False when not hosting.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorAskVerify(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jboolean {
    guard(JNI_FALSE, || {
        unsafe { door(handle) }.map_or(JNI_FALSE, |d| jbool(d.ask_verify()))
    })
}

/// Host: ends the meeting for everyone. False when not hosting.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorEndForAll(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jboolean {
    guard(JNI_FALSE, || {
        unsafe { door(handle) }.map_or(JNI_FALSE, |d| jbool(d.end_for_all()))
    })
}

/// Host: sends a directive (meet-signal `directive.go`): `action`, with
/// `op` and `target` where it takes them (empty otherwise), and `enabled`
/// -1 for none, 0 false, 1 true. The server checks it. False when not
/// hosting, or for a co-host, an action only the host may take.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorDirect(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    action: JString,
    op: JString,
    target: JString,
    enabled: jint,
) -> jboolean {
    guard(JNI_FALSE, || {
        let enabled = match enabled {
            -1 => None,
            0 => Some(false),
            1 => Some(true),
            _ => return JNI_FALSE,
        };
        let (Some(d), Some(action), Some(op), Some(target)) = (
            unsafe { door(handle) },
            string(&mut env, &action),
            string(&mut env, &op),
            string(&mut env, &target),
        ) else {
            return JNI_FALSE;
        };
        jbool(d.direct(Directive {
            action,
            op,
            target,
            enabled,
            ..Directive::default()
        }))
    })
}

/// Host: sets the room rules, each `on`, `off` or `any`. False when not
/// hosting, or for another value.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorSetRules(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    camera: JString,
    mic: JString,
) -> jboolean {
    guard(JNI_FALSE, || {
        let d = unsafe { door(handle) };
        let camera = string(&mut env, &camera).and_then(|c| rule_of(&c));
        let mic = string(&mut env, &mic).and_then(|m| rule_of(&m));
        let (Some(d), Some(camera), Some(mic)) = (d, camera, mic) else {
            return JNI_FALSE;
        };
        jbool(d.direct(Directive {
            action: "set_room_rules".to_owned(),
            rules: Some(RoomRules { camera, mic }),
            ..Directive::default()
        }))
    })
}

/// Host of a paid room: Screen Capture Deterrence on or off
/// (`Door::set_capture_deterrence`). The room's `capture` line says how it
/// stands. False when not in the room.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorCaptureDeterrence(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
    on: jboolean,
) -> jboolean {
    guard(JNI_FALSE, || {
        jbool(unsafe { door(handle) }.is_some_and(|d| d.set_capture_deterrence(on == JNI_TRUE)))
    })
}

/// Host: file sharing on or off (`Door::set_file_share`). False when not in
/// the room.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorFileShare(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
    on: jboolean,
) -> jboolean {
    guard(JNI_FALSE, || {
        jbool(unsafe { door(handle) }.is_some_and(|d| d.set_file_share(on == JNI_TRUE)))
    })
}

/// Offers files to the room, or to the member `to` alone (empty for the
/// room). `files` is one `name US size` per file, joined by RS. Their ids in
/// order, joined by commas; null when not in the room or a row is not so.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorFileOffer(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    to: JString,
    files: JString,
) -> jstring {
    guard(std::ptr::null_mut(), || {
        let (Some(d), Some(to), Some(files)) = (
            unsafe { door(handle) },
            string(&mut env, &to),
            string(&mut env, &files),
        ) else {
            return std::ptr::null_mut();
        };
        let Some(files) = new_files(&files) else {
            return std::ptr::null_mut();
        };
        let Some(ids) = d.offer_files((!to.is_empty()).then_some(to.as_str()), files) else {
            return std::ptr::null_mut();
        };
        let ids: Vec<String> = ids.iter().map(fid_text).collect();
        env.new_string(ids.join(","))
            .map_or(std::ptr::null_mut(), JString::into_raw)
    })
}

/// `doorFileOffer`'s rows.
fn new_files(rows: &str) -> Option<Vec<NewFile>> {
    rows.split(room::PERSON)
        .map(|row| {
            let (name, size) = row.split_once(room::FIELD)?;
            Some(NewFile {
                name: name.to_owned(),
                size: size.parse().ok()?,
                mime: String::new(),
            })
        })
        .collect()
}

/// What Kotlin asks about the file `id`; false for an id that is none, or
/// when not in the room.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
unsafe fn on_file(
    env: &mut JNIEnv,
    handle: jlong,
    id: &JString,
    ask: impl FnOnce(&Door, FileId) -> bool,
) -> jboolean {
    let d = unsafe { door(handle) };
    let fid = string(env, id).and_then(|i| fid_from_text(&i));
    jbool(d.zip(fid).is_some_and(|(d, fid)| ask(&d, fid)))
}

/// Accept (`accept`) or decline an offer.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorFileAnswer(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    id: JString,
    accept: jboolean,
) -> jboolean {
    guard(JNI_FALSE, || unsafe {
        on_file(&mut env, handle, &id, |d, fid| {
            if accept == JNI_TRUE {
                d.accept_file(fid)
            } else {
                d.decline_file(fid)
            }
        })
    })
}

/// Ends a transfer, on either side.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorFileCancel(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    id: JString,
) -> jboolean {
    guard(JNI_FALSE, || unsafe {
        on_file(&mut env, handle, &id, |d, fid| d.cancel_file(fid))
    })
}

/// The bytes a `need` line asked for.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorFilePush(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    id: JString,
    at: jlong,
    bytes: JByteArray,
) -> jboolean {
    guard(JNI_FALSE, || {
        let (Ok(at), Ok(bytes)) = (u32::try_from(at), env.convert_byte_array(&bytes)) else {
            return JNI_FALSE;
        };
        unsafe { on_file(&mut env, handle, &id, |d, fid| d.push_file(fid, at, bytes)) }
    })
}

/// Every byte before `upto` is written.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorFileWrote(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    id: JString,
    upto: jlong,
) -> jboolean {
    guard(JNI_FALSE, || {
        let Ok(upto) = u32::try_from(upto) else {
            return JNI_FALSE;
        };
        unsafe { on_file(&mut env, handle, &id, |d, fid| d.wrote_file(fid, upto)) }
    })
}

/// The shell could not read or write the file.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorFileFail(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    id: JString,
) -> jboolean {
    guard(JNI_FALSE, || unsafe {
        on_file(&mut env, handle, &id, |d, fid| d.fail_file(fid))
    })
}

/// Says `body` to the room: the message's id, or SAY_NOT_IN_ROOM / SAY_SIZE.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorSay(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    body: JString,
) -> jlong {
    guard(SAY_NOT_IN_ROOM, || {
        let (Some(d), Some(body)) = (unsafe { door(handle) }, string(&mut env, &body)) else {
            return SAY_NOT_IN_ROOM;
        };
        said(d.say(&body))
    })
}

/// Says `body` to the member `to` alone: the message's id, or SAY_NOT_IN_ROOM
/// / SAY_SIZE / SAY_GONE.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorSayTo(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    to: JString,
    body: JString,
) -> jlong {
    guard(SAY_NOT_IN_ROOM, || {
        let (Some(d), Some(to), Some(body)) = (
            unsafe { door(handle) },
            string(&mut env, &to),
            string(&mut env, &body),
        ) else {
            return SAY_NOT_IN_ROOM;
        };
        said(d.say_to(&to, &body))
    })
}

/// Raises or lowers the hand; false when not in the room.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorHand(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
    raised: jboolean,
) -> jboolean {
    guard(JNI_FALSE, || {
        jbool(unsafe { door(handle) }.is_some_and(|d| d.raise_hand(raised == JNI_TRUE)))
    })
}

/// One of the four reactions; false for any other, or when not in the room.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorReact(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    emoji: JString,
) -> jboolean {
    guard(JNI_FALSE, || {
        let (Some(d), Some(emoji)) = (unsafe { door(handle) }, string(&mut env, &emoji)) else {
            return JNI_FALSE;
        };
        jbool(d.react(&emoji))
    })
}

/// The camera and mic as they are now; set before entering too.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorDevices(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
    camera: jboolean,
    mic: jboolean,
) {
    guard((), || {
        if let Some(d) = unsafe { door(handle) } {
            d.set_devices(camera == JNI_TRUE, mic == JNI_TRUE);
        }
    })
}

/// The seat tone the room shows for this member (`talk::TONES`); set before
/// knocking or hosting.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorTone(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    tone: JString,
) {
    guard((), || {
        let Some(tone) = string(&mut env, &tone) else {
            return;
        };
        if let Some(d) = unsafe { door(handle) } {
            d.set_tone(&tone);
        }
    })
}

/// Plays the room's sound, or silences it while the room is covered.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorSetAway(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
    away: jboolean,
) {
    guard((), || {
        if let Some(d) = unsafe { door(handle) } {
            d.set_away(away == JNI_TRUE);
        }
    })
}

#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorHearRoom(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
    on: jboolean,
) {
    guard((), || {
        if let Some(d) = unsafe { door(handle) } {
            d.hear_room(on == JNI_TRUE);
        }
    })
}

/// Host: the note everyone waiting sees; blank takes it down. False when
/// not hosting.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorNote(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    text: JString,
) -> jboolean {
    guard(JNI_FALSE, || {
        let d = unsafe { door(handle) };
        match (d, string(&mut env, &text)) {
            (Some(d), Some(text)) => jbool(d.door_note(&text)),
            _ => JNI_FALSE,
        }
    })
}

/// While waiting: the camera through the peephole, or status only.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorPeepholePreview(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
    on: jboolean,
) {
    guard((), || {
        if let Some(d) = unsafe { door(handle) } {
            d.peephole_preview(on == JNI_TRUE);
        }
    })
}

/// The camera's small JPEG for the peephole, or null for none.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorPeekImage(
    env: JNIEnv,
    _class: JClass,
    handle: jlong,
    jpeg: JByteArray,
) {
    guard((), || {
        if let Some(d) = unsafe { door(handle) } {
            let bytes = if jpeg.is_null() {
                None
            } else {
                env.convert_byte_array(&jpeg).ok()
            };
            d.peek_image(bytes);
        }
    })
}

/// Media frames the door's call has opened so far: the room is heard.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorFramesOpened(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jlong {
    guard(0, || {
        unsafe { door(handle) }.map_or(0, |d| d.frames_opened() as jlong)
    })
}

/// This member's own voice level in the running call, 0 to 1, as sent
/// (`Door::mic_level`); -1 outside a call or before the first readings.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorMicLevel(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jdouble {
    guard(-1.0, || {
        unsafe { door(handle) }
            .and_then(|d| d.mic_level())
            .unwrap_or(-1.0)
    })
}

/// Each heard member's voice level in the running call (`Door::levels`), as
/// [`levels_line`]; '' outside a call.
///
/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorLevels(
    env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jstring {
    let line = guard(String::new(), || {
        unsafe { door(handle) }.map_or_else(String::new, |d| levels_line(&d.levels()))
    });
    env.new_string(line)
        .map_or(std::ptr::null_mut(), |s| s.into_raw())
}

/// `member FIELD level` for each member, joined by `PERSON`; the level is
/// written with three decimals.
fn levels_line(levels: &[(String, f64)]) -> String {
    levels
        .iter()
        .map(|(m, l)| format!("{m}{FIELD}{:.3}", l.clamp(0.0, 1.0)))
        .collect::<Vec<_>>()
        .join(&room::PERSON.to_string())
}

/// # Safety (Kotlin's side)
/// `handle` is 0 or a live handle from `doorNew`, passed here once.
#[no_mangle]
pub extern "system" fn Java_app_getcloche_cloche_engine_Native_doorFree(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) {
    guard((), || {
        let ptr = handle as *const Door;
        if !ptr.is_null() {
            drop(unsafe { Arc::from_raw(ptr) });
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_build_passes_its_self_check() {
        assert!(self_check());
    }

    #[test]
    fn invites_are_told_from_other_links() {
        assert!(!is_invite("https://example.org/"));
        assert!(!is_invite(""));
        assert!(is_room_link("https://getcloche.app/AbCdEfGhIjKlMnOpQrStUv"));
        assert!(!is_room_link("https://example.org/"));
    }

    #[test]
    fn meta_lines() {
        use cloche_session::RoomRules;
        let rules = RoomRules {
            camera: Rule::On,
            mic: Rule::Any,
        };
        assert_eq!(meta_line(Meta::Open(Some(rules))), "open\u{1f}on\u{1f}any");
        assert_eq!(meta_line(Meta::Open(None)), "open\u{1f}any\u{1f}any");
        assert_eq!(meta_line(Meta::Missing), "missing");
        assert_eq!(meta_line(Meta::BadLink), "bad");
    }

    #[test]
    fn rules_read_back_as_written() {
        for r in [Rule::On, Rule::Off, Rule::Any] {
            assert_eq!(rule_of(rule(r)), Some(r));
        }
        assert_eq!(rule_of("maybe"), None);
    }

    #[test]
    fn step_codes_are_distinct() {
        let steps = [
            Step::Connecting,
            Step::Knocking,
            Step::Joining,
            Step::InRoom,
            Step::Returned,
        ];
        let mut codes: Vec<jint> = steps.iter().map(|s| step_code(*s)).collect();
        codes.dedup();
        assert_eq!(codes, [0, 1, 2, 3, 4]);
    }

    #[test]
    fn levels_line_joins_members_and_clamps() {
        let line = levels_line(&[("ana".into(), 0.5), ("bo".into(), 1.7)]);
        assert_eq!(
            line,
            format!("ana{FIELD}0.500{}bo{FIELD}1.000", room::PERSON)
        );
        assert_eq!(levels_line(&[]), "");
    }

    #[test]
    fn end_codes_are_distinct() {
        let ends = [
            End::Left,
            End::Host(Decision::NotNow),
            End::Host(Decision::Denied),
            End::Host(Decision::Password),
            End::Host(Decision::IncompatibleClient),
            End::Server(ServerOutcome::Expired),
            End::Server(ServerOutcome::NoHost),
            End::Server(ServerOutcome::Full),
            End::Server(ServerOutcome::InviteInvalid),
            End::Server(ServerOutcome::Locked),
            End::BadInvite,
            End::Refused,
            End::Closed,
            End::Network,
            End::Local,
        ];
        let mut codes: Vec<jint> = ends.iter().map(|e| end_code(*e)).collect();
        codes.push(END_INTERNAL);
        let n = codes.len();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), n);
    }

    #[test]
    fn a_handle_outlives_its_free_while_in_use() {
        let h = Arc::into_raw(Arc::new(Door::new())) as jlong;
        let held = unsafe { door(h) }.unwrap();
        drop(unsafe { Arc::from_raw(h as *const Door) }); // doorFree
        held.cancel(); // still valid: the walk's own reference
        assert_eq!(Arc::strong_count(&held), 1);
    }
}
