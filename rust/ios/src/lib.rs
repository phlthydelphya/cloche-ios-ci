//! C ABI over the engine for the iOS app (`ios/`) and the macOS app (`macos/`). `include/cloche_engine.h`
//! declares these exports; change both together. Panics never cross into Swift:
//! each export catches them and answers with a failure value.
//!
//! The codes and the room's event lines are the Android app's
//! (`cloche_android`): Swift's `Door.swift` and `RoomEvent.swift` read them as
//! Kotlin's `Door.kt` and `RoomEvent.kt` do.
//!
//! A door is an `Arc<Door>` handed to Swift as an opaque pointer. Every call
//! that uses it takes its own reference, so `cloche_door_free` while
//! `cloche_door_enter` still runs on another thread cannot free the door under
//! it. Strings the engine hands back are freed with `cloche_string_free`.

use std::ffi::{c_char, c_void, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Arc;

use cloche_android::{end_code, meta_line, room, step_code};
use cloche_mls::Client;
use cloche_session::files::{fid_from_text, fid_text, FileEvent, FileId, NewFile};
use cloche_session::{
    room_meta, Answer, Directive, Door, End, Listener, Meta, NotSent, RoomEvent, RoomRules, Rule,
    Step,
};

#[cfg(feature = "media")]
mod video;

/// `cloche_door_say`'s answers other than a message id (ids start at 1).
pub const SAY_NOT_IN_ROOM: i64 = -1;
pub const SAY_SIZE: i64 = -2;
/// `cloche_door_say_to`: the person is not in the room.
pub const SAY_GONE: i64 = -3;
/// A bad argument from Swift, or a panic caught at this boundary.
pub const END_INTERNAL: i32 = 99;

fn guard<T>(fallback: T, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(fallback)
}

/// The C string at `s`, or `None` for null or text that is not UTF-8.
///
/// # Safety
/// `s` is null or a NUL-terminated string that stays valid for the call.
unsafe fn text<'a>(s: *const c_char) -> Option<&'a str> {
    if s.is_null() {
        return None;
    }
    CStr::from_ptr(s).to_str().ok()
}

/// `s` as a string for Swift to free with `cloche_string_free`; null if it
/// holds a NUL.
fn give(s: String) -> *mut c_char {
    CString::new(s).map_or(std::ptr::null_mut(), CString::into_raw)
}

fn said(r: Result<u64, NotSent>) -> i64 {
    match r {
        Ok(id) => i64::try_from(id).unwrap_or(SAY_NOT_IN_ROOM),
        Err(NotSent::NotInRoom) => SAY_NOT_IN_ROOM,
        Err(NotSent::Size) => SAY_SIZE,
        Err(NotSent::Gone) => SAY_GONE,
    }
}

fn rule_of(text: &str) -> Option<Rule> {
    match text {
        "on" => Some(Rule::On),
        "off" => Some(Rule::Off),
        "any" => Some(Rule::Any),
        _ => None,
    }
}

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
#[cfg(feature = "media")]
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
    guard(false, self_check)
}

/// Blocks for a few seconds: call it off the main thread.
#[cfg(feature = "media")]
#[no_mangle]
pub extern "C" fn cloche_media_check() -> bool {
    guard(false, media_check)
}

/// # Safety
/// `s` is null or came from this library and is freed here once.
#[no_mangle]
pub unsafe extern "C" fn cloche_string_free(s: *mut c_char) {
    guard((), || {
        if !s.is_null() {
            drop(CString::from_raw(s));
        }
    })
}

/// Whether `link` is a Cloche invite this build can use.
///
/// # Safety
/// `link` is null or a NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn cloche_is_invite(link: *const c_char) -> bool {
    guard(false, || {
        text(link).is_some_and(|l| rustwinui_engine::invite::parse_invite(l).is_ok())
    })
}

/// Whether `link` is a bare room link: the room's address with no invite
/// code, sent apart from the password.
///
/// # Safety
/// As `cloche_is_invite`.
#[no_mangle]
pub unsafe extern "C" fn cloche_is_room_link(link: *const c_char) -> bool {
    guard(false, || {
        text(link).is_some_and(|l| rustwinui_engine::invite::parse_room_link(l).is_ok())
    })
}

/// The room's name `link` carries ("" if none): shown on this device only.
///
/// # Safety
/// As `cloche_is_invite`.
#[no_mangle]
pub unsafe extern "C" fn cloche_room_name(link: *const c_char) -> *mut c_char {
    let name = guard(String::new(), || {
        text(link).map_or_else(String::new, rustwinui_engine::invite::room_name)
    });
    give(name)
}

/// `link` with the room's `name` in its fragment (`invite::with_room_name`).
///
/// # Safety
/// `link` and `name` are null or NUL-terminated strings.
#[no_mangle]
pub unsafe extern "C" fn cloche_with_room_name(
    link: *const c_char,
    name: *const c_char,
) -> *mut c_char {
    let named = guard(None, || {
        let link = text(link)?;
        Some(rustwinui_engine::invite::with_room_name(
            link,
            text(name).unwrap_or(""),
        ))
    });
    named.map_or(std::ptr::null_mut(), give)
}

/// The name a host typed, cleaned to one short line (`invite::clean_room_name`).
///
/// # Safety
/// As `cloche_is_invite`.
#[no_mangle]
pub unsafe extern "C" fn cloche_clean_room_name(name: *const c_char) -> *mut c_char {
    let clean = guard(String::new(), || {
        text(name).map_or_else(String::new, rustwinui_engine::invite::clean_room_name)
    });
    give(clean)
}

/// The meta of the room `link` names, as `cloche_android::meta_line`. Blocks
/// on the network: call it off the main thread.
///
/// # Safety
/// As `cloche_is_invite`.
#[no_mangle]
pub unsafe extern "C" fn cloche_room_meta(link: *const c_char) -> *mut c_char {
    let line = guard(meta_line(Meta::Offline), || {
        text(link).map_or_else(|| meta_line(Meta::BadLink), |l| meta_line(room_meta(l)))
    });
    give(line)
}

/// A new reference to the door behind `handle`, or `None` for null.
///
/// # Safety
/// `handle` is null or came from `cloche_door_new` and has not been passed to
/// `cloche_door_free`.
unsafe fn door(handle: *const Door) -> Option<Arc<Door>> {
    if handle.is_null() {
        return None;
    }
    Arc::increment_strong_count(handle);
    Some(Arc::from_raw(handle))
}

#[no_mangle]
pub extern "C" fn cloche_door_new() -> *const Door {
    guard(std::ptr::null(), || Arc::into_raw(Arc::new(Door::new())))
}

/// # Safety
/// `handle` is null or a live door, passed here once.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_free(handle: *const Door) {
    guard((), || {
        if !handle.is_null() {
            drop(Arc::from_raw(handle));
        }
    })
}

/// Ends the walk from any thread; `cloche_door_enter` then returns.
///
/// # Safety
/// `handle` is null or a live door.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_cancel(handle: *const Door) {
    guard((), || {
        if let Some(d) = door(handle) {
            d.cancel();
        }
    })
}

/// Called on the walk's own thread with a step code (`cloche_android::step_code`).
pub type StepFn = extern "C" fn(context: *mut c_void, step: i32);
/// Called on the walk's own thread with one event line (`cloche_android::room::line`),
/// valid only for the call.
pub type RoomFn = extern "C" fn(context: *mut c_void, line: *const c_char);

/// Called on the walk's own thread with a file's bytes: the file's id (as
/// `file` lines write it), where in the file they start, and the bytes, valid
/// only for the call. A file's bytes never cross as text in a line.
pub type FileFn =
    extern "C" fn(context: *mut c_void, fid: *const c_char, at: u64, bytes: *const u8, len: usize);

/// The Swift listener, called on the walk's own thread.
struct Swift {
    context: *mut c_void,
    on_step: StepFn,
    on_room: RoomFn,
    on_file: FileFn,
}

impl Listener for Swift {
    fn step(&mut self, s: Step) {
        (self.on_step)(self.context, step_code(s));
    }

    fn room(&mut self, e: RoomEvent) {
        if let RoomEvent::File(FileEvent::Chunk { fid, at, bytes }) = &e {
            if let Ok(id) = CString::new(fid_text(fid)) {
                (self.on_file)(
                    self.context,
                    id.as_ptr(),
                    u64::from(*at),
                    bytes.as_ptr(),
                    bytes.len(),
                );
            }
            return;
        }
        // Meeting notes: the Android shell makes none, this one does.
        if let RoomEvent::Notes { paid, on, lapsed } = &e {
            let flag = |b: bool| if b { "1" } else { "0" };
            let line = ["notes", flag(*paid), flag(*on), flag(*lapsed)].join("\u{1F}");
            if let Ok(l) = CString::new(line) {
                (self.on_room)(self.context, l.as_ptr());
            }
            return;
        }
        let Some(line) = room::line(&e) else {
            return;
        };
        if let Ok(line) = CString::new(line) {
            (self.on_room)(self.context, line.as_ptr());
        }
    }
}

/// A walk's body: `enter` is the walk to take on the door. The end code.
///
/// # Safety
/// As `cloche_door_enter`.
#[allow(clippy::too_many_arguments)]
unsafe fn walk(
    handle: *const Door,
    link: *const c_char,
    name: *const c_char,
    context: *mut c_void,
    on_step: StepFn,
    on_room: RoomFn,
    on_file: FileFn,
    enter: impl FnOnce(&Door, &str, &str, &mut dyn Listener) -> End,
) -> i32 {
    guard(END_INTERNAL, || {
        let (Some(d), Some(link), Some(name)) = (door(handle), text(link), text(name)) else {
            return END_INTERNAL;
        };
        let mut listener = Swift {
            context,
            on_step,
            on_room,
            on_file,
        };
        end_code(enter(&d, link, name, &mut listener))
    })
}

/// Knocks with the invite `link` as `name`, without a call. Blocks until the
/// walk ends, calling `on_step` and `on_room` with `context` on this thread.
///
/// # Safety
/// `handle` is null or a live door; the strings are null or NUL-terminated;
/// `context` stays valid until this returns.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_enter(
    handle: *const Door,
    link: *const c_char,
    name: *const c_char,
    context: *mut c_void,
    on_step: StepFn,
    on_room: RoomFn,
    on_file: FileFn,
) -> i32 {
    walk(
        handle,
        link,
        name,
        context,
        on_step,
        on_room,
        on_file,
        |d, l, n, s| d.enter(l, n, s),
    )
}

/// As `cloche_door_enter`, for a host: opens a new room on the server at
/// `origin` and keeps it, without a call.
///
/// # Safety
/// As `cloche_door_enter`.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_host(
    handle: *const Door,
    origin: *const c_char,
    name: *const c_char,
    context: *mut c_void,
    on_step: StepFn,
    on_room: RoomFn,
    on_file: FileFn,
) -> i32 {
    walk(
        handle,
        origin,
        name,
        context,
        on_step,
        on_room,
        on_file,
        |d, o, n, s| d.host(o, n, s),
    )
}

/// The beta pass `cloche_door_host` opens its room with; null for none.
///
/// # Safety
/// `handle` is null or a live door; `pass` is null or NUL-terminated.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_beta_pass(handle: *const Door, pass: *const c_char) {
    guard((), || {
        if let Some(d) = door(handle) {
            d.set_beta_pass(text(pass).map(str::to_owned));
        }
    })
}

/// Answers the knock of `id`: 0 Let in, 1 Not now, 2 Not today.
///
/// # Safety
/// `handle` is null or a live door; `id` is null or NUL-terminated.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_answer(
    handle: *const Door,
    id: *const c_char,
    answer: i32,
) -> bool {
    guard(false, || {
        let answer = match answer {
            0 => Answer::LetIn,
            1 => Answer::NotNow,
            2 => Answer::Deny,
            _ => return false,
        };
        match (door(handle), text(id)) {
            (Some(d), Some(id)) => d.answer(id, answer),
            _ => false,
        }
    })
}

/// Lets everyone waiting in; a co-host asks the host to.
///
/// # Safety
/// `handle` is null or a live door.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_admit_all(handle: *const Door) -> bool {
    guard(false, || door(handle).is_some_and(|d| d.admit_all()))
}

/// Host: a fresh invite link in place of every one before it, or, not to
/// `renew`, none.
///
/// # Safety
/// `handle` is null or a live door.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_change_invites(handle: *const Door, renew: bool) -> bool {
    guard(false, || {
        door(handle).is_some_and(|d| d.change_invites(renew))
    })
}

/// Host: asks everyone to compare the room code.
///
/// # Safety
/// `handle` is null or a live door.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_ask_verify(handle: *const Door) -> bool {
    guard(false, || door(handle).is_some_and(|d| d.ask_verify()))
}

/// Host: ends the meeting for everyone.
///
/// # Safety
/// `handle` is null or a live door.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_end_for_all(handle: *const Door) -> bool {
    guard(false, || door(handle).is_some_and(|d| d.end_for_all()))
}

/// Host or co-host: a directive (meet-signal `directive.go`): `action`, with
/// `op` and `target` where it takes them (empty otherwise), and `enabled` -1
/// for none, 0 false, 1 true. The server checks it.
///
/// # Safety
/// `handle` is null or a live door; the strings are null or NUL-terminated.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_direct(
    handle: *const Door,
    action: *const c_char,
    op: *const c_char,
    target: *const c_char,
    enabled: i32,
) -> bool {
    guard(false, || {
        let enabled = match enabled {
            -1 => None,
            0 => Some(false),
            1 => Some(true),
            _ => return false,
        };
        let (Some(d), Some(action)) = (door(handle), text(action)) else {
            return false;
        };
        d.direct(Directive {
            action: action.to_owned(),
            op: text(op).unwrap_or("").to_owned(),
            target: text(target).unwrap_or("").to_owned(),
            enabled,
            ..Directive::default()
        })
    })
}

/// Host: sets the room rules, each `on`, `off` or `any`.
///
/// # Safety
/// `handle` is null or a live door; the strings are null or NUL-terminated.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_set_rules(
    handle: *const Door,
    camera: *const c_char,
    mic: *const c_char,
) -> bool {
    guard(false, || {
        let camera = text(camera).and_then(rule_of);
        let mic = text(mic).and_then(rule_of);
        let (Some(d), Some(camera), Some(mic)) = (door(handle), camera, mic) else {
            return false;
        };
        d.direct(Directive {
            action: "set_room_rules".to_owned(),
            rules: Some(RoomRules { camera, mic }),
            ..Directive::default()
        })
    })
}

/// Host: the note everyone waiting sees; blank takes it down.
///
/// # Safety
/// `handle` is null or a live door; `note` is null or NUL-terminated.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_note(handle: *const Door, note: *const c_char) -> bool {
    guard(false, || match (door(handle), text(note)) {
        (Some(d), Some(note)) => d.door_note(note),
        _ => false,
    })
}

/// Host: Screen Capture Deterrence on or off for the room
/// (`Door::set_capture_deterrence`). False when not in the room.
///
/// # Safety
/// `handle` is null or a live door.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_capture_deterrence(handle: *const Door, on: bool) -> bool {
    guard(false, || {
        door(handle).is_some_and(|d| d.set_capture_deterrence(on))
    })
}

/// Host of a paid room: meeting notes on or off for the room
/// (`Door::set_notes`). False when it can't be said.
///
/// # Safety
/// `handle` is null or a live door.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_set_notes(handle: *const Door, on: bool) -> bool {
    guard(false, || door(handle).is_some_and(|d| d.set_notes(on)))
}

/// Live captions on or off (`Door::set_captions`): while on, each heard
/// member's voice waits for `cloche_door_take_audio`; off wipes it.
///
/// # Safety
/// `handle` is null or a live door.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_set_captions(handle: *const Door, on: bool) {
    guard((), || {
        if let Some(d) = door(handle) {
            d.set_captions(on);
        }
    })
}

/// This member's own voice for captions too, or not (`Door::set_own_captions`).
///
/// # Safety
/// `handle` is null or a live door.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_set_own_captions(handle: *const Door, on: bool) {
    guard((), || {
        if let Some(d) = door(handle) {
            d.set_own_captions(on);
        }
    })
}

/// Moves `member`'s waiting voice (mono, 16-bit) into `out`, at most `cap`
/// samples, and wipes it in the engine; `rate` gets its sample rate. A null
/// `member` is this member's own voice. Returns the samples moved (0 when
/// none, or captions are off).
///
/// # Safety
/// `handle` is null or a live door; `member` is null or a C string; `out`
/// holds `cap` samples; `rate` is null or writable.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_take_audio(
    handle: *const Door,
    member: *const c_char,
    out: *mut i16,
    cap: usize,
    rate: *mut u32,
) -> usize {
    guard(0, || {
        let Some(d) = door(handle) else {
            return 0;
        };
        if out.is_null() || cap == 0 {
            return 0;
        }
        let buf = unsafe { std::slice::from_raw_parts_mut(out, cap) };
        let (n, r) = if member.is_null() {
            d.take_own_audio(buf)
        } else {
            match text(member) {
                Some(m) => d.take_audio(m, buf),
                None => (0, 0),
            }
        };
        if !rate.is_null() {
            unsafe { *rate = r };
        }
        n
    })
}

/// Host: file sharing on or off (`Door::set_file_share`). False when not in
/// the room.
///
/// # Safety
/// `handle` is null or a live door.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_file_share(handle: *const Door, on: bool) -> bool {
    guard(false, || door(handle).is_some_and(|d| d.set_file_share(on)))
}

/// `cloche_door_file_offer`'s rows: one `name US size` per file, joined by RS.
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

/// Offers files to the room, or to the member `to` alone (empty for the
/// room). `files` is one `name US size` per file, joined by RS. Their ids in
/// order, joined by commas (free it); null when not in the room or a row is
/// not so.
///
/// # Safety
/// `handle` is null or a live door; the strings are null or NUL-terminated.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_file_offer(
    handle: *const Door,
    to: *const c_char,
    files: *const c_char,
) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        let (Some(d), Some(to), Some(files)) = (door(handle), text(to), text(files)) else {
            return std::ptr::null_mut();
        };
        let Some(files) = new_files(files) else {
            return std::ptr::null_mut();
        };
        let Some(ids) = d.offer_files((!to.is_empty()).then_some(to), files) else {
            return std::ptr::null_mut();
        };
        let ids: Vec<String> = ids.iter().map(fid_text).collect();
        give(ids.join(","))
    })
}

/// What Swift asks about the file `id`: false for an id that is none, or when
/// not in the room.
///
/// # Safety
/// `handle` is null or a live door; `id` is null or NUL-terminated.
unsafe fn on_file(
    handle: *const Door,
    id: *const c_char,
    ask: impl FnOnce(&Door, FileId) -> bool,
) -> bool {
    guard(false, || {
        let fid = text(id).and_then(fid_from_text);
        door(handle).zip(fid).is_some_and(|(d, fid)| ask(&d, fid))
    })
}

/// Accepts (`accept`) or declines an offer.
///
/// # Safety
/// As `on_file`.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_file_answer(
    handle: *const Door,
    id: *const c_char,
    accept: bool,
) -> bool {
    on_file(handle, id, |d, fid| {
        if accept {
            d.accept_file(fid)
        } else {
            d.decline_file(fid)
        }
    })
}

/// Ends a transfer, on either side.
///
/// # Safety
/// As `on_file`.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_file_cancel(handle: *const Door, id: *const c_char) -> bool {
    on_file(handle, id, |d, fid| d.cancel_file(fid))
}

/// The `len` bytes at `bytes` that a `need` line asked for, from `at`.
///
/// # Safety
/// As `on_file`; `bytes` is null or points at `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_file_push(
    handle: *const Door,
    id: *const c_char,
    at: u64,
    bytes: *const u8,
    len: usize,
) -> bool {
    let (Ok(at), false) = (u32::try_from(at), bytes.is_null() && len > 0) else {
        return false;
    };
    let data = if len == 0 {
        Vec::new()
    } else {
        std::slice::from_raw_parts(bytes, len).to_vec()
    };
    on_file(handle, id, |d, fid| d.push_file(fid, at, data))
}

/// Every byte of the file before `upto` is written.
///
/// # Safety
/// As `on_file`.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_file_wrote(
    handle: *const Door,
    id: *const c_char,
    upto: u64,
) -> bool {
    let Ok(upto) = u32::try_from(upto) else {
        return false;
    };
    on_file(handle, id, |d, fid| d.wrote_file(fid, upto))
}

/// The app could not read or write the file.
///
/// # Safety
/// As `on_file`.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_file_fail(handle: *const Door, id: *const c_char) -> bool {
    on_file(handle, id, |d, fid| d.fail_file(fid))
}

/// Says `body` to the room: the message's id, or SAY_NOT_IN_ROOM / SAY_SIZE.
///
/// # Safety
/// `handle` is null or a live door; `body` is null or NUL-terminated.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_say(handle: *const Door, body: *const c_char) -> i64 {
    guard(SAY_NOT_IN_ROOM, || match (door(handle), text(body)) {
        (Some(d), Some(body)) => said(d.say(body)),
        _ => SAY_NOT_IN_ROOM,
    })
}

/// Says `body` to the member `to` alone: the message's id, or SAY_NOT_IN_ROOM
/// / SAY_SIZE / SAY_GONE.
///
/// # Safety
/// `handle` is null or a live door; the strings are null or NUL-terminated.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_say_to(
    handle: *const Door,
    to: *const c_char,
    body: *const c_char,
) -> i64 {
    guard(SAY_NOT_IN_ROOM, || {
        match (door(handle), text(to), text(body)) {
            (Some(d), Some(to), Some(body)) => said(d.say_to(to, body)),
            _ => SAY_NOT_IN_ROOM,
        }
    })
}

/// Raises or lowers the hand; false when not in the room.
///
/// # Safety
/// `handle` is null or a live door.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_hand(handle: *const Door, raised: bool) -> bool {
    guard(false, || door(handle).is_some_and(|d| d.raise_hand(raised)))
}

/// One of the four reactions; false for any other, or when not in the room.
///
/// # Safety
/// `handle` is null or a live door; `emoji` is null or NUL-terminated.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_react(handle: *const Door, emoji: *const c_char) -> bool {
    guard(false, || match (door(handle), text(emoji)) {
        (Some(d), Some(emoji)) => d.react(emoji),
        _ => false,
    })
}

/// The camera and mic as they are now; set before entering too.
///
/// # Safety
/// `handle` is null or a live door.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_devices(handle: *const Door, camera: bool, mic: bool) {
    guard((), || {
        if let Some(d) = door(handle) {
            d.set_devices(camera, mic);
        }
    })
}

/// The seat tone the room shows for this member; before knocking or hosting.
///
/// # Safety
/// `handle` is null or a live door; `tone` is null or NUL-terminated.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_tone(handle: *const Door, tone: *const c_char) {
    guard((), || {
        if let (Some(d), Some(tone)) = (door(handle), text(tone)) {
            d.set_tone(tone);
        }
    })
}

/// Steps out of the call's sound (`away`), or comes back.
///
/// # Safety
/// `handle` is null or a live door.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_set_away(handle: *const Door, away: bool) {
    guard((), || {
        if let Some(d) = door(handle) {
            d.set_away(away);
        }
    })
}

/// Plays the room's sound, or silences it while the room is covered.
///
/// # Safety
/// `handle` is null or a live door.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_hear_room(handle: *const Door, on: bool) {
    guard((), || {
        if let Some(d) = door(handle) {
            d.hear_room(on);
        }
    })
}

/// The mic's noise suppression from now on.
///
/// # Safety
/// `handle` is null or a live door.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_reduce_noise(handle: *const Door, on: bool) {
    guard((), || {
        if let Some(d) = door(handle) {
            d.reduce_noise(on);
        }
    })
}

/// The call's mic and speaker: the platform's ids, or on macOS `name:` and the
/// device's name; empty for the system's default. Takes effect at once in a
/// running call, and on every join after.
///
/// # Safety
/// `handle` is null or a live door; `mic` and `speaker` are null or
/// NUL-terminated strings.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_audio_devices(
    handle: *const Door,
    mic: *const c_char,
    speaker: *const c_char,
) {
    guard((), || {
        if let Some(d) = door(handle) {
            d.use_audio_devices(text(mic).unwrap_or(""), text(speaker).unwrap_or(""));
        }
    })
}

/// While waiting: the camera through the peephole, or status only.
///
/// # Safety
/// `handle` is null or a live door.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_peephole_preview(handle: *const Door, on: bool) {
    guard((), || {
        if let Some(d) = door(handle) {
            d.peephole_preview(on);
        }
    })
}

/// The camera's small JPEG for the peephole (`len` bytes at `jpeg`), or null
/// for none.
///
/// # Safety
/// `handle` is null or a live door; `jpeg` is null or points at `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_peek_image(handle: *const Door, jpeg: *const u8, len: usize) {
    guard((), || {
        if let Some(d) = door(handle) {
            let bytes = (!jpeg.is_null()).then(|| std::slice::from_raw_parts(jpeg, len).to_vec());
            d.peek_image(bytes);
        }
    })
}

/// Media frames the door's call has opened so far: the room is heard.
///
/// # Safety
/// `handle` is null or a live door.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_frames_opened(handle: *const Door) -> u64 {
    guard(0, || door(handle).map_or(0, |d| d.frames_opened()))
}

/// This member's mic level, 0 to 1, or -1 while there is none.
///
/// # Safety
/// `handle` is null or a live door.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_mic_level(handle: *const Door) -> f64 {
    guard(-1.0, || {
        door(handle).and_then(|d| d.mic_level()).unwrap_or(-1.0)
    })
}

/// Each heard member's voice level, as lines `"<id> <level>"`; free it.
///
/// # Safety
/// `handle` is null or a live door.
#[no_mangle]
pub unsafe extern "C" fn cloche_door_levels(handle: *const Door) -> *mut c_char {
    let lines = guard(String::new(), || {
        door(handle).map_or_else(String::new, |d| levels_text(&d.levels()))
    });
    give(lines)
}

fn levels_text(levels: &[(String, f64)]) -> String {
    levels
        .iter()
        .map(|(id, level)| format!("{id} {level:.3}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn c(s: &str) -> CString {
        CString::new(s).unwrap()
    }

    fn taken(s: *mut c_char) -> String {
        assert!(!s.is_null());
        let out = unsafe { CStr::from_ptr(s) }.to_str().unwrap().to_owned();
        unsafe { cloche_string_free(s) };
        out
    }

    #[test]
    fn the_build_passes_its_self_check() {
        assert!(cloche_self_check());
    }

    #[test]
    fn links_are_told_apart() {
        unsafe {
            assert!(!cloche_is_invite(c("https://example.org/").as_ptr()));
            assert!(!cloche_is_invite(std::ptr::null()));
            assert!(cloche_is_room_link(
                c("https://getcloche.app/AbCdEfGhIjKlMnOpQrStUv").as_ptr()
            ));
            assert!(!cloche_is_room_link(c("https://example.org/").as_ptr()));
        }
    }

    #[test]
    fn a_bad_link_has_a_bad_meta_without_the_network() {
        let line = taken(unsafe { cloche_room_meta(c("not a link").as_ptr()) });
        assert_eq!(line, "bad");
        assert_eq!(taken(unsafe { cloche_room_meta(std::ptr::null()) }), "bad");
    }

    #[test]
    fn room_names_are_cleaned_and_carried() {
        let clean = taken(unsafe { cloche_clean_room_name(c("  Book\nclub  ").as_ptr()) });
        assert!(!clean.contains('\n'));
        assert!(clean.contains("Book"));
        assert_eq!(taken(unsafe { cloche_room_name(c("").as_ptr()) }), "");
    }

    #[test]
    fn a_door_says_nothing_outside_a_room() {
        let d = cloche_door_new();
        assert!(!d.is_null());
        let none = std::ptr::null();
        unsafe {
            assert_eq!(cloche_door_say(d, c("hello").as_ptr()), SAY_NOT_IN_ROOM);
            assert!(!cloche_door_hand(d, true));
            assert!(!cloche_door_answer(d, c("ada").as_ptr(), 0));
            assert!(!cloche_door_answer(d, c("ada").as_ptr(), 7));
            assert!(!cloche_door_direct(
                d,
                c("lock_room").as_ptr(),
                none,
                none,
                1
            ));
            assert!(!cloche_door_direct(
                d,
                c("lock_room").as_ptr(),
                none,
                none,
                5
            ));
            assert!(!cloche_door_set_rules(
                d,
                c("on").as_ptr(),
                c("maybe").as_ptr()
            ));
            assert_eq!(cloche_door_frames_opened(d), 0);
            assert_eq!(cloche_door_mic_level(d), -1.0);
            assert_eq!(taken(cloche_door_levels(d)), "");
            cloche_door_devices(d, true, false);
            cloche_door_peek_image(d, std::ptr::null(), 0);
            cloche_door_free(d);
        }
    }

    #[test]
    fn null_doors_are_refused_not_followed() {
        unsafe {
            assert_eq!(
                cloche_door_say(std::ptr::null(), c("x").as_ptr()),
                SAY_NOT_IN_ROOM
            );
            cloche_door_cancel(std::ptr::null());
            cloche_door_free(std::ptr::null());
        }
    }

    static STEPS: Mutex<Vec<i32>> = Mutex::new(Vec::new());

    extern "C" fn on_step(_: *mut c_void, step: i32) {
        STEPS.lock().unwrap().push(step);
    }

    extern "C" fn on_room(_: *mut c_void, _: *const c_char) {}

    extern "C" fn on_file(_: *mut c_void, _: *const c_char, _: u64, _: *const u8, _: usize) {}

    #[test]
    fn a_walk_with_a_bad_invite_ends_at_once() {
        let d = cloche_door_new();
        let none = std::ptr::null_mut();
        let end = unsafe {
            cloche_door_enter(
                d,
                c("https://example.org/").as_ptr(),
                c("Ada").as_ptr(),
                none,
                on_step,
                on_room,
                on_file,
            )
        };
        assert_eq!(end, cloche_android::END_BAD_INVITE);
        let missing = unsafe {
            cloche_door_enter(
                d,
                std::ptr::null(),
                c("Ada").as_ptr(),
                none,
                on_step,
                on_room,
                on_file,
            )
        };
        assert_eq!(missing, END_INTERNAL);
        unsafe { cloche_door_free(d) };
    }

    #[test]
    fn levels_read_as_lines() {
        let levels = [("ada".to_owned(), 0.5), ("bo".to_owned(), 0.0)];
        assert_eq!(levels_text(&levels), "ada 0.500\nbo 0.000");
    }
}
