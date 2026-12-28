//! C ABI for the WinUI shell.
//!
//! Rules for every export:
//! - Returns an i32 status (`CORE_OK` or an error code) unless it cannot fail.
//! - Never lets a panic cross the boundary (see `guard`).
//! - Strings in and out are UTF-8, NUL-terminated. Strings Rust returns
//!   are freed with `core_string_free`.
//! - The handle from `core_new` is freed exactly once with `core_free`.
//!
//! Bump `ABI_VERSION` on any breaking change to these signatures.

use std::cell::RefCell;
use std::ffi::{c_char, c_void, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use rustwinui_engine::invite::{parse_invite, parse_room_link, with_password, Invite, InviteError};
use rustwinui_engine::Engine;
use zeroize::Zeroizing;

// A FIPS binary must contain no unvalidated crypto: building `fips` while the
// default `standard` feature is still on would link RustCrypto into it. Use
// `--no-default-features --features fips`.
#[cfg(all(feature = "fips", feature = "standard"))]
compile_error!("choose one build: `standard` (default) or `--no-default-features --features fips`");

pub const ABI_VERSION: u32 = 21;

/// Samples in one `core_media_send_share_sound`: 10 ms of stereo at 48 kHz.
pub const CORE_SHARE_SOUND_SAMPLES: u32 = 960;

// Status codes. Mirror them in RustWinUI.Interop/CoreStatus.cs.
pub const CORE_OK: i32 = 0;
pub const CORE_ERR_NULL_ARG: i32 = 1;
pub const CORE_ERR_INVALID_UTF8: i32 = 2;
pub const CORE_ERR_PANIC: i32 = 3;
pub const CORE_ERR_STATE: i32 = 4;
pub const CORE_ERR_INVALID_INVITE: i32 = 5;
pub const CORE_ERR_CRYPTO: i32 = 6;
/// This build cannot do that (the FIPS build has no room client yet).
pub const CORE_ERR_UNSUPPORTED: i32 = 7;
/// The room did not take it: not this member's to do (a guest's host tool, a co-host's
/// host-only one), blank or too long, an unknown reaction, or for someone no longer here.
pub const CORE_ERR_REFUSED: i32 = 8;
/// A room link with no invite code: the room has a password. Ask for it and give it to
/// `core_invite_password`.
pub const CORE_ERR_NEEDS_PASSWORD: i32 = 9;

// Visit events, the `kind` of a `core_visit_start` callback. Mirror them in VisitEvent.cs.
/// Knocked: waiting for the host. `text` is null.
pub const CORE_VISIT_KNOCKING: i32 = 1;
/// Let in. `text` is the room code.
pub const CORE_VISIT_ADMITTED: i32 = 2;
/// The group changed. `text` is the new room code.
pub const CORE_VISIT_CODE: i32 = 3;
/// The visit is over. `end` says why; `text` is a fixed sentence for `CORE_END_BROKEN`.
/// Always the last event.
pub const CORE_VISIT_ENDED: i32 = 4;
/// The room's call started: camera frames go in with `core_media_send_nv12`, and each receive
/// slot's video comes out of `core_media_remote_video`. `text` is null.
pub const CORE_VISIT_MEDIA: i32 = 5;
/// The host's seat has ended: the host is not coming back. `text` is null. Sent once.
pub const CORE_VISIT_HOST_DEPARTED: i32 = 6;
/// The host or a co-host asked this guest to rest its mic. `text` is null.
pub const CORE_VISIT_MUTED_BY_HOST: i32 = 7;
/// The host or a co-host covered the room: rest the mic and camera, silence the room, cover the
/// stage. `text` is null.
pub const CORE_VISIT_COVERED: i32 = 8;
/// The room's cover came off. `text` is null.
pub const CORE_VISIT_UNCOVERED: i32 = 9;
/// Who is in the room and what each pooled receive mid carries. `text` is JSON:
/// `{"people":[{"id","name"?,"host","you","camera"?,"mic"?,"hand","tone"?,"away"}],
/// "tiles":{mid: id}}`. Names are for the screen only: never log or store them.
pub const CORE_VISIT_PEOPLE: i32 = 10;
/// Something happened in the room the shell shows: a message, a reaction, the room's state, a
/// knock (to a co-host), the door's note and count. `text` is one JSON object whose `"type"`
/// says which (see `room_json`). Messages and names are for the screen only: never log or store
/// them. A type the shell does not know is for a newer shell: ignore it.
pub const CORE_VISIT_ROOM: i32 = 11;

// Why a visit ended, the `end` of `CORE_VISIT_ENDED`. Mirror them in VisitEnd.cs.
pub const CORE_END_LEFT: i32 = 0;
pub const CORE_END_NOT_NOW: i32 = 1;
pub const CORE_END_DENIED: i32 = 2;
pub const CORE_END_PASSWORD: i32 = 3;
pub const CORE_END_INCOMPATIBLE: i32 = 4;
pub const CORE_END_EXPIRED: i32 = 5;
pub const CORE_END_NO_HOST: i32 = 6;
pub const CORE_END_FULL: i32 = 7;
pub const CORE_END_INVITE_INVALID: i32 = 8;
pub const CORE_END_LOCKED: i32 = 9;
pub const CORE_END_REMOVED: i32 = 10;
pub const CORE_END_ROOM_ENDED: i32 = 11;
pub const CORE_END_UNREACHABLE: i32 = 12;
pub const CORE_END_LOST: i32 = 13;
pub const CORE_END_BROKEN: i32 = 14;
/// Hosting only: the server's beta gate wants a beta pass to open a room, or the one given
/// is no longer active.
pub const CORE_END_PASS_REQUIRED: i32 = 15;

// What the beta gate said of a pass, the result of `core_beta_pass_check`. Mirror them in
// BetaPassCheck.cs.
/// The gate takes it; `*out` holds the pass to keep.
pub const CORE_PASS_ACTIVE: i32 = 0;
/// The text is neither a pass nor this server's pass link.
pub const CORE_PASS_NOT_A_PASS: i32 = 1;
/// The gate does not take it (unknown, or no longer active).
pub const CORE_PASS_REFUSED: i32 = 2;
/// The server could not be reached.
pub const CORE_PASS_UNREACHABLE: i32 = 3;

// Hosting events, the `kind` of a `core_host_start` callback. Mirror them in HostEvent.cs.
/// The room is open. `a` is the invite link (it carries the room secret), `b` the room code.
pub const CORE_HOST_OPEN: i32 = 1;
/// Someone knocked. `a` is their client id, `b` the name they typed.
pub const CORE_HOST_KNOCK: i32 = 2;
/// A knock went away unanswered. `a` is the client id.
pub const CORE_HOST_WITHDRAWN: i32 = 3;
/// A guest is in the room. `a` is the client id.
pub const CORE_HOST_JOINED: i32 = 4;
/// A guest left and is out of the group. `a` is the client id.
pub const CORE_HOST_LEFT: i32 = 5;
/// The group changed. `a` is the new room code.
pub const CORE_HOST_CODE: i32 = 6;
/// The meeting is over for the host: `end` is `CORE_END_LEFT`, `_UNREACHABLE`, `_LOST`
/// or `_BROKEN` (then `a` is a fixed sentence). Always the last event.
pub const CORE_HOST_ENDED: i32 = 7;
/// The room's call started (see `CORE_VISIT_MEDIA`). `a` and `b` are null.
pub const CORE_HOST_MEDIA: i32 = 8;
/// Who is in the room (see `CORE_VISIT_PEOPLE`). `a` is the JSON, `b` null.
pub const CORE_HOST_PEOPLE: i32 = 9;
/// Something happened in the room (see `CORE_VISIT_ROOM`). `a` is the JSON, `b` null.
pub const CORE_HOST_ROOM: i32 = 10;

/// A room command for the shell's own room, hosted or visited (see `room_command`).
#[cfg_attr(not(feature = "standard"), allow(dead_code))]
enum Command {
    Say(String),
    SayTo {
        to: String,
        body: String,
    },
    Hand(bool),
    React(String),
    Away(bool),
    Hear(bool),
    /// 0 let in, 1 not now, 2 deny.
    Answer {
        id: String,
        answer: i32,
    },
    AdmitAll,
    Invites {
        renew: bool,
    },
    AskVerify,
    EndForAll,
    Direct {
        action: String,
        op: String,
        target: String,
        enabled: Option<bool>,
    },
    Rules {
        camera: String,
        mic: String,
    },
    DoorNote(String),
    ListInvites,
    RevokeInvite(String),
    PeepholePreview(bool),
    PeekImage(Option<Vec<u8>>),
    /// Host of a paid room: meeting notes on or off.
    Notes(bool),
    /// Host of a paid room: capture deterrence on or off.
    CaptureDeterrence(bool),
    /// Host: file sharing on or off, in free rooms too.
    FileShare(bool),
    /// What the shell does about the file whose id is `fid`.
    File {
        fid: String,
        what: FileCommand,
    },
}

enum FileCommand {
    Answer(bool),
    Cancel,
    /// Null bytes from the shell: it could not read or write the file.
    Fail,
    Push {
        at: u32,
        bytes: Zeroizing<Vec<u8>>,
    },
    Wrote(u32),
}

// What `core_media_remote_video` found, its `*result`. Mirror them in RemoteVideo.cs.
/// A newer frame, written into the buffer.
pub const CORE_VIDEO_FRAME: i32 = 0;
/// Nothing decoded on that slot yet.
pub const CORE_VIDEO_NONE: i32 = 1;
/// No frame newer than `last`.
pub const CORE_VIDEO_SAME: i32 = 2;
/// The buffer is under `width * height * 4` bytes: size given, nothing written.
pub const CORE_VIDEO_TOO_SMALL: i32 = 3;
/// No call is running.
pub const CORE_VIDEO_NO_CALL: i32 = 4;

thread_local! {
    static LAST_ERROR: RefCell<CString> = RefCell::new(CString::default());
}

struct FfiError {
    code: i32,
    msg: String,
}

impl FfiError {
    fn new(code: i32, msg: impl Into<String>) -> Self {
        Self {
            code,
            msg: msg.into(),
        }
    }
}

fn set_last_error(msg: &str) {
    let c = CString::new(msg.replace('\0', " ")).unwrap_or_default();
    LAST_ERROR.with(|e| *e.borrow_mut() = c);
}

/// Runs `f`, turns errors and panics into a status code and sets the last error.
fn guard(f: impl FnOnce() -> Result<(), FfiError>) -> i32 {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(())) => CORE_OK,
        Ok(Err(e)) => {
            set_last_error(&e.msg);
            e.code
        }
        Err(_) => {
            set_last_error("panic inside rustwinui_core");
            CORE_ERR_PANIC
        }
    }
}

struct Ticker {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl Ticker {
    fn shutdown(self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.thread.join();
    }
}

/// A guest's visit or a host's meeting running on its own thread, through one door.
struct Running {
    door: room::DoorRef,
    thread: JoinHandle<()>,
}

impl Running {
    /// Asks the room to leave (or the knock to go) and waits for its thread.
    fn shutdown(self) {
        room::cancel(&self.door);
        let _ = self.thread.join();
    }
}

/// The stored invite: parsed, and the link it came from, which the knock reads. Neither crosses
/// the C ABI.
struct Held {
    invite: Invite,
    #[cfg_attr(not(feature = "standard"), allow(dead_code))]
    link: Zeroizing<String>,
}

struct CoreCtx {
    engine: Mutex<Engine>,
    ticker: Mutex<Option<Ticker>>,
    /// The stored invite. Its secrets never cross the C ABI. Shared with a running visit.
    invite: Mutex<Option<Arc<Held>>>,
    /// A room link opened without its invite code, waiting for the password. No secret in it.
    room_link: Mutex<Option<String>>,
    visit: Mutex<Option<Running>>,
    hosting: Mutex<Option<Running>>,
    /// The running room's call, the slots the shell reads and their latest frames, and live
    /// captions with the room's word on meeting notes. Shared with the visit's or meeting's
    /// thread.
    room: Arc<room::Shared>,
}

impl Drop for CoreCtx {
    fn drop(&mut self) {
        if let Some(c) = self
            .room
            .captions
            .running
            .lock()
            .ok()
            .and_then(|mut c| c.take())
        {
            drop(c); // the worker stops and wipes its log
        }
        if let Some(t) = self.ticker.get_mut().ok().and_then(Option::take) {
            t.shutdown();
        }
        if let Some(v) = self.visit.get_mut().ok().and_then(Option::take) {
            v.shutdown();
        }
        if let Some(h) = self.hosting.get_mut().ok().and_then(Option::take) {
            h.shutdown();
        }
    }
}

/// A raw pointer that the ticker thread may hold. C# keeps the target alive
/// until `core_ticker_stop` returns.
#[derive(Clone, Copy)]
struct SendPtr(usize);

unsafe fn ctx<'a>(p: *mut c_void) -> Result<&'a CoreCtx, FfiError> {
    (p as *const CoreCtx)
        .as_ref()
        .ok_or_else(|| FfiError::new(CORE_ERR_NULL_ARG, "ctx is null"))
}

unsafe fn str_arg<'a>(p: *const c_char, name: &str) -> Result<&'a str, FfiError> {
    if p.is_null() {
        return Err(FfiError::new(CORE_ERR_NULL_ARG, format!("{name} is null")));
    }
    CStr::from_ptr(p)
        .to_str()
        .map_err(|_| FfiError::new(CORE_ERR_INVALID_UTF8, format!("{name} is not UTF-8")))
}

fn lock<T>(m: &Mutex<T>) -> Result<std::sync::MutexGuard<'_, T>, FfiError> {
    m.lock()
        .map_err(|_| FfiError::new(CORE_ERR_STATE, "core state poisoned by an earlier panic"))
}

// ---------------------------------------------------------------- exports

/// ABI version the DLL was built with. The shell refuses to start on a mismatch.
#[no_mangle]
pub extern "C" fn core_abi_version() -> u32 {
    ABI_VERSION
}

/// The QR code for `text`, as the web's share panel draws it (`RoomQr.tsx`: error correction M,
/// printable ASCII only): one byte a module, 1 dark and 0 light, row by row, without the quiet
/// zone. `*side` gets the code's side in modules. With `out` null, or `cap` under side x side,
/// only `*side` is written. Other text is `CORE_ERR_UNSUPPORTED`.
///
/// # Safety
/// `text` a valid C string; `side` writable; `out` null or writable for `cap` bytes.
#[no_mangle]
pub unsafe extern "C" fn core_qr(
    text: *const c_char,
    out: *mut u8,
    cap: usize,
    side: *mut u32,
) -> i32 {
    guard(|| {
        let text = str_arg(text, "text")?;
        if side.is_null() {
            return Err(FfiError::new(CORE_ERR_NULL_ARG, "side is null"));
        }
        let modules = qr_modules(text)?;
        let n = (modules.len() as f64).sqrt() as usize;
        *side = n as u32;
        if !out.is_null() && cap >= modules.len() {
            std::ptr::copy_nonoverlapping(modules.as_ptr(), out, modules.len());
        }
        Ok(())
    })
}

/// The modules of [`core_qr`], or why there are none.
fn qr_modules(text: &str) -> Result<Vec<u8>, FfiError> {
    // B1 (RoomQr.tsx): printable ASCII only, no space, not empty.
    if text.is_empty() || !text.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
        return Err(FfiError::new(
            CORE_ERR_UNSUPPORTED,
            "a QR code takes printable ASCII only",
        ));
    }
    let code = qrcode::QrCode::with_error_correction_level(text.as_bytes(), qrcode::EcLevel::M)
        .map_err(|_| FfiError::new(CORE_ERR_UNSUPPORTED, "too long for a QR code"))?;
    Ok(code
        .to_colors()
        .into_iter()
        .map(|c| u8::from(c == qrcode::Color::Dark))
        .collect())
}

/// Last error text for this thread. Borrowed: copy it before the next call.
#[no_mangle]
pub extern "C" fn core_last_error() -> *const c_char {
    LAST_ERROR.with(|e| e.borrow().as_ptr())
}

/// Creates a context. Returns null on failure (see `core_last_error`).
#[no_mangle]
pub extern "C" fn core_new() -> *mut c_void {
    let mut out = ptr::null_mut();
    guard(|| {
        let ctx = Box::new(CoreCtx {
            engine: Mutex::new(Engine::new()),
            ticker: Mutex::new(None),
            invite: Mutex::new(None),
            room_link: Mutex::new(None),
            visit: Mutex::new(None),
            hosting: Mutex::new(None),
            room: Arc::default(),
        });
        out = Box::into_raw(ctx) as *mut c_void;
        Ok(())
    });
    out
}

/// Frees a context from `core_new`. Stops the ticker, any visit and any hosting first.
/// Null is a no-op.
///
/// # Safety
/// `ctx` must come from `core_new` and must not be used after this call.
#[no_mangle]
pub unsafe extern "C" fn core_free(ctx: *mut c_void) {
    if ctx.is_null() {
        return;
    }
    guard(|| {
        drop(Box::from_raw(ctx as *mut CoreCtx));
        Ok(())
    });
}

/// Frees a string returned by this library. Null is a no-op.
///
/// # Safety
/// `s` must come from this library and be freed once.
#[no_mangle]
pub unsafe extern "C" fn core_string_free(s: *mut c_char) {
    if !s.is_null() {
        // Some strings carry caption words: wipe before the memory goes back.
        let mut bytes = CString::from_raw(s).into_bytes();
        zeroize::Zeroize::zeroize(&mut bytes);
    }
}

/// Writes a greeting to `*out`. Caller frees it with `core_string_free`.
///
/// # Safety
/// `ctx` from `core_new`; `name` a valid C string; `out` writable.
#[no_mangle]
pub unsafe extern "C" fn core_greet(
    ctx: *mut c_void,
    name: *const c_char,
    out: *mut *mut c_char,
) -> i32 {
    guard(|| {
        if out.is_null() {
            return Err(FfiError::new(CORE_ERR_NULL_ARG, "out is null"));
        }
        *out = ptr::null_mut();
        let ctx = self::ctx(ctx)?;
        let name = str_arg(name, "name")?;
        let text = lock(&ctx.engine)?.greet(name);
        *out = CString::new(text)
            .map_err(|_| FfiError::new(CORE_ERR_STATE, "greeting held a NUL"))?
            .into_raw();
        Ok(())
    })
}

/// Bumps the counter and writes the new value to `*out`.
///
/// # Safety
/// `ctx` from `core_new`; `out` writable.
#[no_mangle]
pub unsafe extern "C" fn core_increment(ctx: *mut c_void, out: *mut u64) -> i32 {
    guard(|| {
        if out.is_null() {
            return Err(FfiError::new(CORE_ERR_NULL_ARG, "out is null"));
        }
        let ctx = self::ctx(ctx)?;
        *out = lock(&ctx.engine)?.increment();
        Ok(())
    })
}

/// Starts a background thread that calls `cb(user_data, n)` every
/// `interval_ms` (n = 1, 2, ...). The callback runs on a Rust thread, never the
/// UI thread, and must not call `core_ticker_stop` or `core_free`.
/// Replaces any running ticker.
///
/// # Safety
/// `ctx` from `core_new`. `user_data` must stay valid until `core_ticker_stop`
/// or `core_free` returns.
#[no_mangle]
pub unsafe extern "C" fn core_ticker_start(
    ctx: *mut c_void,
    interval_ms: u32,
    cb: extern "C" fn(*mut c_void, u64),
    user_data: *mut c_void,
) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        let mut slot = lock(&ctx.ticker)?;
        if let Some(old) = slot.take() {
            old.shutdown();
        }

        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let data = SendPtr(user_data as usize);
        let interval = Duration::from_millis(u64::from(interval_ms.max(1)));

        let thread = std::thread::Builder::new()
            .name("rustwinui-ticker".into())
            .spawn(move || {
                let data = data;
                let mut n = 0u64;
                while !stop_thread.load(Ordering::Acquire) {
                    std::thread::sleep(interval);
                    if stop_thread.load(Ordering::Acquire) {
                        break;
                    }
                    n += 1;
                    // A panic or unwind out of the callback must not escape.
                    let _ = catch_unwind(|| cb(data.0 as *mut c_void, n));
                }
            })
            .map_err(|e| FfiError::new(CORE_ERR_STATE, format!("spawn failed: {e}")))?;

        *slot = Some(Ticker { stop, thread });
        Ok(())
    })
}

/// Stops the ticker and waits for its thread. After this returns, the
/// callback will not run again. No-op when no ticker runs.
///
/// # Safety
/// `ctx` from `core_new`.
#[no_mangle]
pub unsafe extern "C" fn core_ticker_stop(ctx: *mut c_void) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        let old = lock(&ctx.ticker)?.take();
        if let Some(t) = old {
            t.shutdown();
        }
        Ok(())
    })
}

/// Parses an invite link and keeps it in the context. Any earlier invite is
/// dropped first, even when the new link is bad.
/// On a bad link returns `CORE_ERR_INVALID_INVITE`; `core_last_error` has a
/// plain sentence for the user that never repeats the link.
///
/// # Safety
/// `ctx` from `core_new`; `link` a valid C string.
#[no_mangle]
pub unsafe extern "C" fn core_invite_set(ctx: *mut c_void, link: *const c_char) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        let mut slot = lock(&ctx.invite)?;
        slot.take(); // fail closed: a bad link never leaves an older invite in place
        let mut room_link = lock(&ctx.room_link)?;
        room_link.take();
        let link = str_arg(link, "link")?;
        let invite = match parse_invite(link) {
            Ok(invite) => invite,
            Err(e) => {
                if parse_room_link(link).is_ok() {
                    *room_link = Some(link.trim().to_owned());
                    return Err(FfiError::new(CORE_ERR_NEEDS_PASSWORD, GATE_PROMPT));
                }
                return Err(FfiError::new(CORE_ERR_INVALID_INVITE, e.to_string()));
            }
        };
        *slot = Some(Arc::new(Held {
            invite,
            link: Zeroizing::new(link.to_owned()),
        }));
        Ok(())
    })
}

/// The door's prompt for a room link with no invite code (`GATE_PROMPT` in the web client).
const GATE_PROMPT: &str = "This room has a password. Paste it or type it in.";
/// A password that fails its check (`GATE_RETRY` in the web client).
const GATE_RETRY: &str = "That password doesn't look right. Check it and try again.";

/// The room password (doorways 1b-1c). Completes the room link `core_invite_set` answered with
/// `CORE_ERR_NEEDS_PASSWORD`, or, after a visit the host turned down for its password
/// (`CORE_END_PASSWORD`), the stored invite. `password` is the whole invite code (`v1.…`) or
/// the room key alone, which keeps the stored invite's code for the same room. On success the
/// invite is stored as by `core_invite_set`. A bad password returns `CORE_ERR_INVALID_INVITE`
/// with a sentence in `core_last_error`, and leaves the room link and any stored invite as
/// they were, for another try. `CORE_ERR_STATE` when there is nothing to complete.
///
/// # Safety
/// `ctx` from `core_new`; `password` a valid C string.
#[no_mangle]
pub unsafe extern "C" fn core_invite_password(ctx: *mut c_void, password: *const c_char) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        let mut slot = lock(&ctx.invite)?;
        let mut room_link = lock(&ctx.room_link)?;
        let password = Zeroizing::new(str_arg(password, "password")?.to_owned());
        let link = match (room_link.as_ref(), slot.as_ref()) {
            (Some(link), _) => Zeroizing::new(link.clone()),
            (None, Some(held)) => held.link.clone(),
            (None, None) => {
                return Err(FfiError::new(
                    CORE_ERR_STATE,
                    "no room link or invite to complete",
                ))
            }
        };
        let (invite, full) = with_password(&link, &password, slot.as_ref().map(|h| &h.invite))
            .map_err(|e| match e {
                InviteError::MissingFragment => {
                    FfiError::new(CORE_ERR_INVALID_INVITE, e.to_string())
                }
                _ => FfiError::new(CORE_ERR_INVALID_INVITE, GATE_RETRY),
            })?;
        *slot = Some(Arc::new(Held { invite, link: full }));
        room_link.take();
        Ok(())
    })
}

/// Drops the stored invite (its secrets are zeroized).
///
/// # Safety
/// `ctx` from `core_new`.
#[no_mangle]
pub unsafe extern "C" fn core_invite_clear(ctx: *mut c_void) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        lock(&ctx.invite)?.take();
        lock(&ctx.room_link)?.take();
        Ok(())
    })
}

unsafe fn invite_field(ctx: *mut c_void, out: *mut *mut c_char, pick: fn(&Invite) -> &str) -> i32 {
    guard(|| {
        if out.is_null() {
            return Err(FfiError::new(CORE_ERR_NULL_ARG, "out is null"));
        }
        *out = ptr::null_mut();
        let ctx = self::ctx(ctx)?;
        let guard = lock(&ctx.invite)?;
        let held = guard
            .as_ref()
            .ok_or_else(|| FfiError::new(CORE_ERR_STATE, "no invite set"))?;
        *out = CString::new(pick(&held.invite))
            .map_err(|_| FfiError::new(CORE_ERR_STATE, "invite field held a NUL"))?
            .into_raw();
        Ok(())
    })
}

/// Writes the stored invite's origin (e.g. `https://getcloche.app`) to `*out`.
/// Free with `core_string_free`.
///
/// # Safety
/// `ctx` from `core_new`; `out` writable.
#[no_mangle]
pub unsafe extern "C" fn core_invite_origin(ctx: *mut c_void, out: *mut *mut c_char) -> i32 {
    invite_field(ctx, out, Invite::origin)
}

/// Writes the stored invite's room id to `*out`. Free with `core_string_free`.
///
/// # Safety
/// `ctx` from `core_new`; `out` writable.
#[no_mangle]
pub unsafe extern "C" fn core_invite_room(ctx: *mut c_void, out: *mut *mut c_char) -> i32 {
    invite_field(ctx, out, Invite::room_id)
}

/// The callback a visit reports through: `(user_data, kind, end, text)`. `kind` is a
/// `CORE_VISIT_*` value, `end` a `CORE_END_*` value (only for `CORE_VISIT_ENDED`), and
/// `text` a UTF-8 string or null, borrowed for the call only.
pub type VisitCallback = extern "C" fn(*mut c_void, i32, i32, *const c_char);

/// Starts a guest's visit to the stored invite's room as `name`: knock, wait for
/// the host, join, then follow the room until `core_visit_stop`, a removal or the
/// room's end. Progress arrives through `cb` on a Rust thread, never the UI thread;
/// `CORE_VISIT_ENDED` is always the last call. `cb` must not call `core_visit_stop`
/// or `core_free`. Replaces any running visit. Needs an invite (`core_invite_set`);
/// `name` must not be blank (the knock keeps its first 64 bytes). In the FIPS build returns
/// `CORE_ERR_UNSUPPORTED`.
///
/// # Safety
/// `ctx` from `core_new`; `name` a valid C string. `user_data` must stay valid until
/// `core_visit_stop` or `core_free` returns.
#[no_mangle]
pub unsafe extern "C" fn core_visit_start(
    ctx: *mut c_void,
    name: *const c_char,
    cb: VisitCallback,
    user_data: *mut c_void,
) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        let name = str_arg(name, "name")?.trim();
        if name.is_empty() {
            return Err(FfiError::new(
                CORE_ERR_STATE,
                "Add the name the host will see.",
            ));
        }
        let invite = lock(&ctx.invite)?
            .clone()
            .ok_or_else(|| FfiError::new(CORE_ERR_STATE, "no invite set"))?;
        let mut slot = lock(&ctx.visit)?;
        if let Some(old) = slot.take() {
            old.shutdown();
        }
        *slot = Some(room::visit(
            invite,
            name.to_owned(),
            Arc::clone(&ctx.room),
            cb,
            SendPtr(user_data as usize),
        )?);
        Ok(())
    })
}

/// Leaves the room (or withdraws the knock) and waits for the visit's thread. After
/// this returns the callback will not run again. No-op when no visit runs.
///
/// # Safety
/// `ctx` from `core_new`.
#[no_mangle]
pub unsafe extern "C" fn core_visit_stop(ctx: *mut c_void) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        let old = lock(&ctx.visit)?.take();
        if let Some(v) = old {
            v.shutdown();
        }
        Ok(())
    })
}

/// The callback hosting reports through: `(user_data, kind, end, a, b)`. `kind` is a
/// `CORE_HOST_*` value, `end` a `CORE_END_*` value (only for `CORE_HOST_ENDED`), and `a`
/// and `b` UTF-8 strings or null, borrowed for the call only.
pub type HostCallback = extern "C" fn(*mut c_void, i32, i32, *const c_char, *const c_char);

/// Opens a new room on `origin` (e.g. `https://getcloche.app`) and hosts it: makes the
/// invite link, reports knocks, lets guests in or says not now (`core_host_answer`),
/// and removes guests who leave, until `core_host_stop`. Progress arrives through `cb`
/// on a Rust thread; `CORE_HOST_ENDED` is always the last call. `cb` must not call
/// `core_host_stop`, `core_host_answer` or `core_free`. Replaces any running meeting.
/// `origin` follows the invite rules (https, or http to this machine in development
/// builds). `beta_pass` is the pass the server's beta gate asks for to open a room (from
/// `core_beta_pass_check`), or null; without an active one the meeting ends at once with
/// `CORE_END_PASS_REQUIRED`. `name` is the host's own, which the room hears (its first 64
/// bytes; may be empty). In the FIPS build returns `CORE_ERR_UNSUPPORTED`.
///
/// # Safety
/// `ctx` from `core_new`; `origin` and `name` valid C strings; `beta_pass` a valid C string or
/// null. `user_data` must stay valid until `core_host_stop` or `core_free` returns.
#[no_mangle]
pub unsafe extern "C" fn core_host_start(
    ctx: *mut c_void,
    origin: *const c_char,
    beta_pass: *const c_char,
    name: *const c_char,
    cb: HostCallback,
    user_data: *mut c_void,
) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        let name = str_arg(name, "name")?.trim().to_owned();
        let origin = rustwinui_engine::invite::parse_origin(str_arg(origin, "origin")?)
            .map_err(|_| FfiError::new(CORE_ERR_STATE, "That isn't a Cloche server address."))?;
        let pass = if beta_pass.is_null() {
            None
        } else {
            Some(
                rustwinui_engine::beta::parse_beta_pass(str_arg(beta_pass, "beta_pass")?, &origin)
                    .ok_or_else(|| FfiError::new(CORE_ERR_STATE, "That isn't a beta pass."))?,
            )
        };
        let mut slot = lock(&ctx.hosting)?;
        if let Some(old) = slot.take() {
            old.shutdown();
        }
        *slot = Some(room::host(
            origin,
            pass,
            name,
            Arc::clone(&ctx.room),
            cb,
            SendPtr(user_data as usize),
        )?);
        Ok(())
    })
}

/// Reads a beta pass from `text` (the pass link the gate's bot sends, for `origin`, or the
/// bare pass) and asks the server's gate whether it takes it. Writes a `CORE_PASS_*` value to
/// `*result`; when it is `CORE_PASS_ACTIVE`, `*out` is the pass to keep (free it with
/// `core_string_free`), otherwise null. Blocks for one request: call it off the UI thread.
/// The pass is a secret: keep it in the platform's credential store, never in a file or log.
/// In the FIPS build returns `CORE_ERR_UNSUPPORTED`.
///
/// # Safety
/// `origin` and `text` valid C strings; `result` and `out` writable.
#[no_mangle]
pub unsafe extern "C" fn core_beta_pass_check(
    origin: *const c_char,
    text: *const c_char,
    result: *mut i32,
    out: *mut *mut c_char,
) -> i32 {
    guard(|| {
        if result.is_null() || out.is_null() {
            return Err(FfiError::new(CORE_ERR_NULL_ARG, "result or out is null"));
        }
        *out = ptr::null_mut();
        *result = CORE_PASS_NOT_A_PASS;
        let origin = rustwinui_engine::invite::parse_origin(str_arg(origin, "origin")?)
            .map_err(|_| FfiError::new(CORE_ERR_STATE, "That isn't a Cloche server address."))?;
        let Some(pass) = rustwinui_engine::beta::parse_beta_pass(str_arg(text, "text")?, &origin)
        else {
            return Ok(());
        };
        *result = room::check_pass(&origin, &pass)?;
        if *result == CORE_PASS_ACTIVE {
            *out = CString::new(pass.as_str())
                .map_err(|_| FfiError::new(CORE_ERR_STATE, "pass held a NUL"))?
                .into_raw();
        }
        Ok(())
    })
}

/// Answers the knock from `client_id` (from `CORE_HOST_KNOCK`): let them in when
/// `let_in` is nonzero, otherwise "not now". A knock already answered or withdrawn
/// is ignored. Returns `CORE_ERR_STATE` when no meeting runs.
///
/// # Safety
/// `ctx` from `core_new`; `client_id` a valid C string.
#[no_mangle]
pub unsafe extern "C" fn core_host_answer(
    ctx: *mut c_void,
    client_id: *const c_char,
    let_in: u8,
) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        let client_id = str_arg(client_id, "client_id")?;
        let slot = lock(&ctx.hosting)?;
        let host = slot
            .as_ref()
            .ok_or_else(|| FfiError::new(CORE_ERR_STATE, "no meeting is open"))?;
        room::answer(&ctx.room, &host.door, client_id, let_in != 0)
    })
}

/// Runs `cmd` on the meeting this shell hosts, or else on its visit (a guest's own tools, and a
/// co-host's). `CORE_ERR_STATE` when neither runs; `CORE_ERR_REFUSED` when the room does not take
/// it. The answer is a message's id, for `say` and `say_to`.
fn room_command(ctx: &CoreCtx, cmd: Command) -> Result<Option<u64>, FfiError> {
    with_door(ctx, |door| room::command(&ctx.room, door, cmd))
}

/// `f` with the door of the running meeting, else of the visit.
fn with_door<R>(
    ctx: &CoreCtx,
    f: impl FnOnce(&room::DoorRef) -> Result<R, FfiError>,
) -> Result<R, FfiError> {
    {
        let hosting = lock(&ctx.hosting)?;
        if let Some(h) = hosting.as_ref() {
            return f(&h.door);
        }
    }
    let visit = lock(&ctx.visit)?;
    let v = visit
        .as_ref()
        .ok_or_else(|| FfiError::new(CORE_ERR_STATE, "no room is running"))?;
    f(&v.door)
}

/// A nullable string argument: null reads as empty.
unsafe fn opt_str<'a>(p: *const c_char, name: &str) -> Result<&'a str, FfiError> {
    if p.is_null() {
        Ok("")
    } else {
        str_arg(p, name)
    }
}

unsafe fn put_id(out_id: *mut u64, id: Option<u64>) {
    if !out_id.is_null() {
        *out_id = id.unwrap_or(0);
    }
}

/// Says `body` to the whole room. `*out_id` (when not null) is the message's id, which the
/// room's `delivered` and `refused` events name. `CORE_ERR_REFUSED`: blank or too long.
///
/// # Safety
/// `ctx` from `core_new`; `body` a valid C string; `out_id` null or writable.
#[no_mangle]
pub unsafe extern "C" fn core_room_say(
    ctx: *mut c_void,
    body: *const c_char,
    out_id: *mut u64,
) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        let body = str_arg(body, "body")?.to_owned();
        let id = room_command(ctx, Command::Say(body))?;
        put_id(out_id, id);
        Ok(())
    })
}

/// Says `body` to the member `to` alone (a person's `id`). `CORE_ERR_REFUSED`: blank, too long,
/// or `to` is not in the room.
///
/// # Safety
/// `ctx` from `core_new`; `to` and `body` valid C strings; `out_id` null or writable.
#[no_mangle]
pub unsafe extern "C" fn core_room_say_to(
    ctx: *mut c_void,
    to: *const c_char,
    body: *const c_char,
    out_id: *mut u64,
) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        let to = str_arg(to, "to")?.to_owned();
        let body = str_arg(body, "body")?.to_owned();
        let id = room_command(ctx, Command::SayTo { to, body })?;
        put_id(out_id, id);
        Ok(())
    })
}

/// Raises (nonzero) or lowers this member's hand.
///
/// # Safety
/// `ctx` from `core_new`.
#[no_mangle]
pub unsafe extern "C" fn core_room_hand(ctx: *mut c_void, raised: u8) -> i32 {
    guard(|| room_command(self::ctx(ctx)?, Command::Hand(raised != 0)).map(drop))
}

/// Sends a reaction over this member's tile: one of 👍 👏 ❤️ 😂. `CORE_ERR_REFUSED` for any other.
///
/// # Safety
/// `ctx` from `core_new`; `emoji` a valid C string.
#[no_mangle]
pub unsafe extern "C" fn core_room_react(ctx: *mut c_void, emoji: *const c_char) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        let emoji = str_arg(emoji, "emoji")?.to_owned();
        room_command(ctx, Command::React(emoji)).map(drop)
    })
}

/// Steps out of the call's sound (nonzero) or back in; the room sees it. The shell rests the mic
/// (`core_media_set_mic`) and silences the room (`core_room_hear`) itself.
///
/// # Safety
/// `ctx` from `core_new`.
#[no_mangle]
pub unsafe extern "C" fn core_room_away(ctx: *mut c_void, away: u8) -> i32 {
    guard(|| room_command(self::ctx(ctx)?, Command::Away(away != 0)).map(drop))
}

/// Plays the room's sound (nonzero, the default) or silences it.
///
/// # Safety
/// `ctx` from `core_new`.
#[no_mangle]
pub unsafe extern "C" fn core_room_hear(ctx: *mut c_void, on: u8) -> i32 {
    guard(|| room_command(self::ctx(ctx)?, Command::Hear(on != 0)).map(drop))
}

/// Answers a knock (a waiting guest's `id`): 0 let in, 1 not now, 2 not today. A co-host's answer
/// goes to the host, and a co-host has no "not now" (`CORE_ERR_REFUSED`).
///
/// # Safety
/// `ctx` from `core_new`; `id` a valid C string.
#[no_mangle]
pub unsafe extern "C" fn core_room_answer(ctx: *mut c_void, id: *const c_char, answer: i32) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        let id = str_arg(id, "id")?.to_owned();
        room_command(ctx, Command::Answer { id, answer }).map(drop)
    })
}

/// Lets everyone waiting in, one after another (a co-host asks the host to).
///
/// # Safety
/// `ctx` from `core_new`.
#[no_mangle]
pub unsafe extern "C" fn core_room_admit_all(ctx: *mut c_void) -> i32 {
    guard(|| room_command(self::ctx(ctx)?, Command::AdmitAll).map(drop))
}

/// Host: a fresh invite link in place of every one before it (`renew` nonzero), or none until
/// the next. Either turns away everyone at the door. The link comes as the room's `invite` event.
///
/// # Safety
/// `ctx` from `core_new`.
#[no_mangle]
pub unsafe extern "C" fn core_room_invites(ctx: *mut c_void, renew: u8) -> i32 {
    guard(|| room_command(self::ctx(ctx)?, Command::Invites { renew: renew != 0 }).map(drop))
}

/// Host: every invite the room holds, as the room's `invites` event, and again after each change.
///
/// # Safety
/// `ctx` from `core_new`.
#[no_mangle]
pub unsafe extern "C" fn core_room_list_invites(ctx: *mut c_void) -> i32 {
    guard(|| room_command(self::ctx(ctx)?, Command::ListInvites).map(drop))
}

/// Host: the one invite `id` (from the `invites` event) stops working; whoever waits with it is
/// turned away.
///
/// # Safety
/// `ctx` from `core_new`; `id` a valid C string.
#[no_mangle]
pub unsafe extern "C" fn core_room_revoke_invite(ctx: *mut c_void, id: *const c_char) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        let id = str_arg(id, "id")?.to_owned();
        room_command(ctx, Command::RevokeInvite(id)).map(drop)
    })
}

/// Host: asks everyone to compare the room code aloud.
///
/// # Safety
/// `ctx` from `core_new`.
#[no_mangle]
pub unsafe extern "C" fn core_room_ask_verify(ctx: *mut c_void) -> i32 {
    guard(|| room_command(self::ctx(ctx)?, Command::AskVerify).map(drop))
}

/// Host: ends the meeting for everyone. The meeting then ends with `CORE_END_LEFT`.
///
/// # Safety
/// `ctx` from `core_new`.
#[no_mangle]
pub unsafe extern "C" fn core_room_end_for_all(ctx: *mut c_void) -> i32 {
    guard(|| room_command(self::ctx(ctx)?, Command::EndForAll).map(drop))
}

/// Sends a host directive (the web's `sendDirective`): `action` as the server names it
/// (`mute_participant`, `mute_all`, `kick_participant`, `send_to_waiting`, `disable_guest_share`,
/// `disable_guest_chat`, `cover_all`, `spotlight`, `promote_cohost`, `demote_cohost`,
/// `lock_room`, `let_speak`, ...), `op` for `spotlight` (`add`, `remove`, `clear`), `target` a
/// person's id, `enabled` -1 for none, 0 off, 1 on. Null `op` and `target` read as none. A
/// co-host may send only the co-host actions (`CORE_ERR_REFUSED`).
///
/// # Safety
/// `ctx` from `core_new`; `action` a valid C string; `op` and `target` null or valid C strings.
#[no_mangle]
pub unsafe extern "C" fn core_room_direct(
    ctx: *mut c_void,
    action: *const c_char,
    op: *const c_char,
    target: *const c_char,
    enabled: i32,
) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        let cmd = Command::Direct {
            action: str_arg(action, "action")?.to_owned(),
            op: opt_str(op, "op")?.to_owned(),
            target: opt_str(target, "target")?.to_owned(),
            enabled: match enabled {
                0 => Some(false),
                1 => Some(true),
                _ => None,
            },
        };
        room_command(ctx, cmd).map(drop)
    })
}

/// Host: the room's rules for cameras and mics, each `on`, `off` or `any`.
///
/// # Safety
/// `ctx` from `core_new`; `camera` and `mic` valid C strings.
#[no_mangle]
pub unsafe extern "C" fn core_room_rules(
    ctx: *mut c_void,
    camera: *const c_char,
    mic: *const c_char,
) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        let camera = str_arg(camera, "camera")?.to_owned();
        let mic = str_arg(mic, "mic")?.to_owned();
        room_command(ctx, Command::Rules { camera, mic }).map(drop)
    })
}

/// Host: the note everyone waiting at the door sees, cut to 280 characters; blank takes it down.
/// The server's copy comes back as the room's `doorNote` event.
///
/// # Safety
/// `ctx` from `core_new`; `text` a valid C string.
#[no_mangle]
pub unsafe extern "C" fn core_room_door_note(ctx: *mut c_void, text: *const c_char) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        let text = str_arg(text, "text")?.to_owned();
        room_command(ctx, Command::DoorNote(text)).map(drop)
    })
}

/// While knocking: lets the host see the camera through the peephole (nonzero, the default), or
/// only whether the camera and mic are on.
///
/// # Safety
/// `ctx` from `core_new`.
#[no_mangle]
pub unsafe extern "C" fn core_room_peephole_preview(ctx: *mut c_void, on: u8) -> i32 {
    guard(|| room_command(self::ctx(ctx)?, Command::PeepholePreview(on != 0)).map(drop))
}

/// While knocking: the camera's picture for the peephole, a small JPEG (the web's is 160x120,
/// mirrored); a big one is dropped. Null or `len` 0: none. The bytes are copied.
///
/// # Safety
/// `ctx` from `core_new`; `jpeg` null or readable for `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn core_room_peek_image(
    ctx: *mut c_void,
    jpeg: *const u8,
    len: usize,
) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        let image =
            (!jpeg.is_null() && len > 0).then(|| std::slice::from_raw_parts(jpeg, len).to_vec());
        room_command(ctx, Command::PeekImage(image)).map(drop)
    })
}

/// Steps out of the meeting and waits for its thread. After this returns the
/// callback will not run again. No-op when no meeting runs.
///
/// # Safety
/// `ctx` from `core_new`.
#[no_mangle]
pub unsafe extern "C" fn core_host_stop(ctx: *mut c_void) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        let old = lock(&ctx.hosting)?.take();
        if let Some(h) = old {
            h.shutdown();
        }
        Ok(())
    })
}

/// The Telegram bot `origin`'s beta gate hands passes out through (`cloche_beta_bot` on
/// getcloche.app), read from the gate's notice page, so the shell can open that chat. Writes it
/// to `*out` (free with `core_string_free`), or null when the gate names none or cannot be
/// reached. Blocks for one request: call it off the UI thread. In the FIPS build `*out` is null.
///
/// # Safety
/// `origin` a valid C string; `out` writable.
#[no_mangle]
pub unsafe extern "C" fn core_beta_pass_bot(origin: *const c_char, out: *mut *mut c_char) -> i32 {
    guard(|| {
        if out.is_null() {
            return Err(FfiError::new(CORE_ERR_NULL_ARG, "out is null"));
        }
        *out = ptr::null_mut();
        let origin = rustwinui_engine::invite::parse_origin(str_arg(origin, "origin")?)
            .map_err(|_| FfiError::new(CORE_ERR_STATE, "That isn't a Cloche server address."))?;
        if let Some(bot) = room::pass_bot(&origin) {
            *out = CString::new(bot)
                .map_err(|_| FfiError::new(CORE_ERR_STATE, "bot name held a NUL"))?
                .into_raw();
        }
        Ok(())
    })
}

/// The room's call runs in this build: the standard build on Windows and Linux, where libwebrtc
/// is linked (see build.rs).
#[cfg(calls)]
const CALLS: bool = true;
#[cfg(not(calls))]
#[cfg(feature = "standard")]
const CALLS: bool = false;

/// Visits and meetings over `cloche-session`, the engine every Cloche app shares. Its steps and
/// room events become this ABI's visit and host events; its members become the pooled slots the
/// shell reads (`r0v`..`r8v` and `r0a`..`r8a` for members, `s0v` and `s1v` for screen shares).
#[cfg(feature = "standard")]
mod room {
    use super::*;
    use std::collections::{HashMap, HashSet};

    use cloche_session::files::{
        fid_from_text, fid_text, FileBlock, FileEvent, FileProblem, NewFile,
    };
    use cloche_session::{
        Answer, Directive, Door, DoorCount, End, InviteLink, Listener, MyShare, NotSent, OffBy,
        Peephole, Person, Refusal, RoomEvent, RoomRules, RoomState, Rule, Step, Waiting,
    };
    use rustwinui_engine::admission::Decision;
    use rustwinui_engine::beta::BetaPass;
    use rustwinui_engine::guest::ServerOutcome;
    use rustwinui_engine::protocol::b64;
    use serde_json::{json, Value};

    pub(super) type DoorRef = Arc<Door>;

    pub(super) fn cancel(door: &DoorRef) {
        door.cancel();
    }

    /// The member slots the shell shows (`r<n>v` with `r<n>a`), and the share slots (`s<n>v`).
    pub(super) const MEMBER_SLOTS: usize = 9;
    pub(super) const SHARE_SLOTS: usize = 2;

    /// Which member holds each slot. A member keeps its slot while it stays in the room; a new
    /// one takes the lowest free slot. Members past the slots have no tile.
    #[derive(Default, Debug)]
    pub(super) struct Slots {
        members: [Option<String>; MEMBER_SLOTS],
        shares: [Option<String>; SHARE_SLOTS],
    }

    fn fill(slots: &mut [Option<String>], ids: &[&str]) {
        for s in slots.iter_mut() {
            if s.as_deref().is_some_and(|id| !ids.contains(&id)) {
                *s = None;
            }
        }
        for id in ids {
            if slots.iter().any(|s| s.as_deref() == Some(*id)) {
                continue;
            }
            if let Some(free) = slots.iter_mut().find(|s| s.is_none()) {
                *free = Some((*id).to_owned());
            }
        }
    }

    /// The slot number in `mid` (`r3v` is 3 for `('r', 'v')`).
    fn slot(mid: &str, first: char, last: char) -> Option<usize> {
        let n = mid.strip_prefix(first)?.strip_suffix(last)?;
        if n.is_empty()
            || !n.bytes().all(|b| b.is_ascii_digit())
            || (n.len() > 1 && n.starts_with('0'))
        {
            return None;
        }
        n.parse().ok()
    }

    impl Slots {
        /// The others in the room now, in the room's order.
        pub(super) fn members(&mut self, ids: &[&str]) {
            fill(&mut self.members, ids);
        }

        /// The others sharing a screen now.
        pub(super) fn shares(&mut self, ids: &[&str]) {
            fill(&mut self.shares, ids);
        }

        /// Each held slot's mids and their owner, for the shell's `tiles`.
        pub(super) fn tiles(&self) -> Vec<(String, String)> {
            let mut tiles = Vec::new();
            for (i, id) in self.members.iter().enumerate() {
                if let Some(id) = id {
                    tiles.push((format!("r{i}v"), id.clone()));
                    tiles.push((format!("r{i}a"), id.clone()));
                }
            }
            for (i, id) in self.shares.iter().enumerate() {
                if let Some(id) = id {
                    tiles.push((format!("s{i}v"), id.clone()));
                }
            }
            tiles
        }

        /// The call's video label whose frames slot `mid` shows: a member's id for its camera,
        /// `<id>.share` for its screen.
        pub(super) fn label(&self, mid: &str) -> Option<String> {
            if let Some(i) = slot(mid, 'r', 'v') {
                return self.members.get(i)?.clone();
            }
            let i = slot(mid, 's', 'v')?;
            Some(format!("{}.share", self.shares.get(i)?.as_ref()?))
        }

        /// The member whose voice slot `mid` (`r<n>a`) carries.
        pub(super) fn voice(&self, mid: &str) -> Option<&str> {
            self.members.get(slot(mid, 'r', 'a')?)?.as_deref()
        }
    }

    /// A slot's latest decoded frame, as BGRA8 rows of `width * 4` bytes.
    #[derive(Default)]
    pub(super) struct Frame {
        pub(super) bgra: Vec<u8>,
        pub(super) width: u32,
        pub(super) height: u32,
        /// Frames so far on this label, from 1.
        pub(super) count: u32,
    }

    /// What the exports share with the running room's thread.
    #[derive(Default)]
    pub(super) struct Shared {
        /// The door whose call runs, from the media event until the room ends.
        pub(super) call: Mutex<Option<Arc<Door>>>,
        /// Camera and mic as the shell last set them: (camera, mic). Off until it sets them.
        pub(super) devices: Mutex<(bool, bool)>,
        pub(super) slots: Mutex<Slots>,
        /// Each video label's latest frame, written on the call's video thread.
        pub(super) frames: Arc<Mutex<HashMap<String, Frame>>>,
        /// The camera's source, while a call runs.
        #[cfg(calls)]
        pub(super) camera:
            Mutex<Option<cloche_rtc::libwebrtc::video_source::native::NativeVideoSource>>,
        /// This member's screen share's source, while it shares.
        #[cfg(calls)]
        pub(super) screen:
            Mutex<Option<cloche_rtc::libwebrtc::video_source::native::NativeVideoSource>>,
        /// The shared window's sound, while it shares with sound.
        #[cfg(calls)]
        pub(super) share_sound: Mutex<Option<cloche_rtc::ShareSound>>,
        /// The camera effects and this member's own picture with them, while any is on.
        #[cfg(calls)]
        pub(super) look: Mutex<crate::media::Look>,
        /// The shell turned "Reduce background noise" off (on by default, as the web's).
        pub(super) noisy: std::sync::atomic::AtomicBool,
        /// Knocks the host answered: their leaving the door is no withdrawal.
        answered: Mutex<HashSet<String>>,
        /// Live captions while they're on, and the room's word on meeting notes, which this
        /// room's thread hands over as the engine reports it.
        pub(super) captions: crate::captions::Live,
    }

    impl Shared {
        /// The running call's door, or `CORE_ERR_STATE`.
        pub(super) fn live(&self) -> Result<Arc<Door>, FfiError> {
            lock(&self.call)?
                .clone()
                .ok_or_else(|| FfiError::new(CORE_ERR_STATE, "no call is running"))
        }

        fn leave_call(&self) {
            if let Ok(mut c) = self.call.lock() {
                c.take();
            }
            #[cfg(calls)]
            if let Ok(mut c) = self.camera.lock() {
                c.take();
            }
            #[cfg(calls)]
            if let Ok(mut c) = self.screen.lock() {
                c.take();
            }
            #[cfg(calls)]
            if let Ok(mut c) = self.share_sound.lock() {
                c.take();
            }
            if let Ok(mut f) = self.frames.lock() {
                f.clear();
            }
            if let Ok(mut s) = self.slots.lock() {
                *s = Slots::default();
            }
        }
    }

    pub(super) fn pass_bot(origin: &str) -> Option<String> {
        cloche_net::beta_pass_bot(origin)
    }

    pub(super) fn check_pass(origin: &str, pass: &BetaPass) -> Result<i32, FfiError> {
        Ok(match cloche_net::beta_pass_active(origin, pass) {
            Ok(true) => CORE_PASS_ACTIVE,
            Ok(false) => CORE_PASS_REFUSED,
            Err(_) => CORE_PASS_UNREACHABLE,
        })
    }

    pub(super) fn answer(
        shared: &Shared,
        door: &DoorRef,
        client_id: &str,
        let_in: bool,
    ) -> Result<(), FfiError> {
        lock(&shared.answered)?.insert(client_id.to_owned());
        // A knock already answered or gone is ignored by the room.
        door.answer(
            client_id,
            if let_in {
                Answer::LetIn
            } else {
                Answer::NotNow
            },
        );
        Ok(())
    }

    fn refused(what: &str) -> FfiError {
        FfiError::new(CORE_ERR_REFUSED, format!("the room did not take {what}"))
    }

    fn took(ok: bool, what: &str) -> Result<Option<u64>, FfiError> {
        if ok {
            Ok(None)
        } else {
            Err(refused(what))
        }
    }

    fn said(r: Result<u64, NotSent>) -> Result<Option<u64>, FfiError> {
        match r {
            Ok(id) => Ok(Some(id)),
            Err(NotSent::NotInRoom) => Err(FfiError::new(CORE_ERR_STATE, "not in the room")),
            Err(NotSent::Size) => Err(refused("the message: blank or too long")),
            Err(NotSent::Gone) => Err(refused("the message: they are not in the room")),
        }
    }

    pub(super) fn rule(r: &str) -> Option<Rule> {
        match r {
            "on" => Some(Rule::On),
            "off" => Some(Rule::Off),
            "any" => Some(Rule::Any),
            _ => None,
        }
    }

    /// One room command on `door`, this shell's hosted meeting or its visit.
    pub(super) fn command(
        shared: &Shared,
        door: &DoorRef,
        cmd: Command,
    ) -> Result<Option<u64>, FfiError> {
        match cmd {
            Command::Say(body) => said(door.say(&body)),
            Command::SayTo { to, body } => said(door.say_to(&to, &body)),
            Command::Hand(up) => took(door.raise_hand(up), "the hand"),
            Command::React(emoji) => took(door.react(&emoji), "the reaction"),
            Command::Away(away) => {
                door.set_away(away);
                Ok(None)
            }
            Command::Hear(on) => {
                door.hear_room(on);
                Ok(None)
            }
            Command::Answer { id, answer } => {
                let answer = match answer {
                    0 => Answer::LetIn,
                    1 => Answer::NotNow,
                    2 => Answer::Deny,
                    _ => return Err(FfiError::new(CORE_ERR_NULL_ARG, "answer is 0, 1 or 2")),
                };
                lock(&shared.answered)?.insert(id.clone());
                took(door.answer(&id, answer), "the answer")
            }
            Command::AdmitAll => took(door.admit_all(), "letting everyone in"),
            Command::Invites { renew } => took(door.change_invites(renew), "the invite change"),
            Command::AskVerify => took(door.ask_verify(), "the ask to compare"),
            Command::EndForAll => took(door.end_for_all(), "ending the room for everyone"),
            Command::Direct {
                action,
                op,
                target,
                enabled,
            } => {
                if action.is_empty() {
                    return Err(refused("an empty directive"));
                }
                let directive = Directive {
                    action,
                    op,
                    target,
                    enabled,
                    ..Directive::default()
                };
                took(door.direct(directive), "the directive")
            }
            Command::Rules { camera, mic } => {
                let (Some(camera), Some(mic)) = (rule(&camera), rule(&mic)) else {
                    return Err(FfiError::new(
                        CORE_ERR_NULL_ARG,
                        "rules are \"on\", \"off\" or \"any\"",
                    ));
                };
                let directive = Directive {
                    action: "set_room_rules".to_owned(),
                    rules: Some(RoomRules { camera, mic }),
                    ..Directive::default()
                };
                took(door.direct(directive), "the rules")
            }
            Command::DoorNote(text) => took(door.door_note(&text), "the door note"),
            Command::ListInvites => took(door.list_invites(), "the invite list"),
            Command::RevokeInvite(id) => took(door.revoke_invite(&id), "revoking the invite"),
            Command::PeepholePreview(on) => {
                door.peephole_preview(on);
                Ok(None)
            }
            Command::PeekImage(jpeg) => {
                door.peek_image(jpeg);
                Ok(None)
            }
            Command::Notes(on) => took(door.set_notes(on), "the meeting notes switch"),
            Command::CaptureDeterrence(on) => took(
                door.set_capture_deterrence(on),
                "the capture deterrence switch",
            ),
            Command::FileShare(on) => took(door.set_file_share(on), "the file sharing switch"),
            Command::File { fid, what } => {
                let fid = fid_from_text(&fid)
                    .ok_or_else(|| FfiError::new(CORE_ERR_NULL_ARG, "not a file's id"))?;
                let ok = match what {
                    FileCommand::Answer(true) => door.accept_file(fid),
                    FileCommand::Answer(false) => door.decline_file(fid),
                    FileCommand::Cancel => door.cancel_file(fid),
                    FileCommand::Fail => door.fail_file(fid),
                    FileCommand::Push { at, mut bytes } => {
                        door.push_file(fid, at, std::mem::take(&mut *bytes))
                    }
                    FileCommand::Wrote(upto) => door.wrote_file(fid, upto),
                };
                took(ok, "the file")
            }
        }
    }

    /// See `core_file_offer`.
    pub(super) fn offer_files(door: &DoorRef, to: &str, files: &str) -> Result<String, FfiError> {
        let bad = || FfiError::new(CORE_ERR_NULL_ARG, "files is a list of name, size and mime");
        let files: Value = serde_json::from_str(files).map_err(|_| bad())?;
        let files = files
            .as_array()
            .ok_or_else(bad)?
            .iter()
            .map(|f| {
                Some(NewFile {
                    name: f["name"].as_str()?.to_owned(),
                    size: f["size"].as_u64()?,
                    mime: f["mime"].as_str().unwrap_or_default().to_owned(),
                })
            })
            .collect::<Option<Vec<_>>>()
            .filter(|f| !f.is_empty())
            .ok_or_else(bad)?;
        let fids = door
            .offer_files((!to.is_empty()).then_some(to), files)
            .ok_or_else(|| FfiError::new(CORE_ERR_STATE, "not in the room"))?;
        let ids: Vec<String> = fids.iter().map(fid_text).collect();
        Ok(json!(ids).to_string())
    }

    /// `{"type":"file…","id":…}`: what the shell shows and does about files. Bytes are base64.
    fn file_json(e: &FileEvent) -> Value {
        match e {
            FileEvent::Room { block, on, can_set } => json!({
                "type": "fileRoom", "on": on, "canSet": can_set,
                "block": block.map(|b| match b {
                    FileBlock::Fips => "fips",
                    FileBlock::OldServer => "oldServer",
                    FileBlock::NotHeard => "notHeard",
                    FileBlock::Off => "off",
                    FileBlock::GuestChat => "guestChat",
                }),
            }),
            FileEvent::NotOffered { fids, why } => json!({
                "type": "fileNotOffered",
                "ids": fids.iter().map(fid_text).collect::<Vec<_>>(),
                "why": match why {
                    FileProblem::Blocked => "blocked",
                    FileProblem::NoOne => "noOne",
                    FileProblem::OneAtATime => "oneAtATime",
                    FileProblem::TooMany => "tooMany",
                    FileProblem::TooBig(_) => "tooBig",
                    FileProblem::DropTooBig => "dropTooBig",
                    FileProblem::Waiting => "waiting",
                    FileProblem::Failed => "failed",
                },
                "max": match why {
                    FileProblem::TooBig(max) => Some(max),
                    _ => None,
                },
            }),
            FileEvent::Offered { fid } => json!({"type": "fileOffered", "id": fid_text(fid)}),
            FileEvent::Offer {
                fid,
                from,
                from_name,
                direct,
                name,
                size,
                mime,
                expires_ms,
                drop,
            } => json!({
                "type": "fileOffer", "id": fid_text(fid), "from": from, "fromName": from_name,
                "direct": direct, "name": name, "size": size, "mime": mime,
                "expiresMs": expires_ms,
                "drop": drop.map(|(id, index, count)| json!({
                    "id": fid_text(&id), "index": index, "count": count,
                })),
            }),
            FileEvent::Need { fid, at, len } => {
                json!({"type": "fileNeed", "id": fid_text(fid), "at": at, "len": len})
            }
            FileEvent::Chunk { fid, at, bytes } => {
                json!({"type": "fileChunk", "id": fid_text(fid), "at": at, "data": b64(bytes)})
            }
            FileEvent::Progress {
                fid,
                done,
                accepted,
                arrived,
                paused,
            } => json!({
                "type": "fileProgress", "id": fid_text(fid), "done": done, "accepted": accepted,
                "arrived": arrived, "paused": paused,
            }),
            FileEvent::Received { fid } => json!({"type": "fileReceived", "id": fid_text(fid)}),
            FileEvent::Sent { fid, arrived } => {
                json!({"type": "fileSent", "id": fid_text(fid), "arrived": arrived})
            }
            FileEvent::Dropped { fid, by } => {
                json!({"type": "fileDropped", "id": fid_text(fid), "by": by})
            }
            FileEvent::Failed { fid, why } => {
                json!({"type": "fileFailed", "id": fid_text(fid), "why": why.as_str()})
            }
            FileEvent::Cancelled { fid, by_sender } => {
                json!({"type": "fileCancelled", "id": fid_text(fid), "bySender": by_sender})
            }
            FileEvent::Expired { fid } => json!({"type": "fileExpired", "id": fid_text(fid)}),
            FileEvent::Withdrawn { fid } => json!({"type": "fileWithdrawn", "id": fid_text(fid)}),
            FileEvent::Closed { fid } => json!({"type": "fileClosed", "id": fid_text(fid)}),
        }
    }

    fn rule_name(r: Rule) -> &'static str {
        match r {
            Rule::On => "on",
            Rule::Off => "off",
            Rule::Any => "any",
        }
    }

    fn person_json(p: &Person) -> Value {
        let mut o = json!({
            "id": p.id, "host": p.host, "you": p.you, "hand": p.hand, "away": p.away,
        });
        if let Some(name) = &p.name {
            o["name"] = Value::String(name.clone());
        }
        if let Some(camera) = p.camera {
            o["camera"] = Value::Bool(camera);
        }
        if let Some(mic) = p.mic {
            o["mic"] = Value::Bool(mic);
        }
        if let Some(tone) = p.tone {
            o["tone"] = Value::String(tone.to_owned());
        }
        o
    }

    fn state_json(st: &RoomState) -> Value {
        json!({
            "type": "room",
            "host": st.host,
            "spotlight": st.spotlight,
            "cohosts": st.cohosts,
            "locked": st.locked,
            "guestShareOff": st.guest_share_off,
            "guestChatOff": st.guest_chat_off,
            "covered": st.covered,
            "rules": {"camera": rule_name(st.rules.camera), "mic": rule_name(st.rules.mic)},
            "speakers": st.speakers,
            "paid": st.paid,
        })
    }

    fn waiting_json(w: &Waiting) -> Value {
        use base64::Engine as _;
        let peek = match &w.peek {
            None => Value::Null,
            Some(Peephole::Unreadable) => json!({"unreadable": true}),
            Some(Peephole::Seen(p)) => {
                let mut o = json!({
                    "camera": p.camera, "mic": p.mic, "rulesMet": p.rules_met,
                    "previewOff": p.preview_off,
                });
                if let Some(image) = &p.image {
                    o["image"] =
                        Value::String(base64::engine::general_purpose::STANDARD.encode(image));
                }
                o
            }
        };
        let mut o = json!({"id": w.id, "returning": w.returning, "busy": w.busy, "peek": peek});
        if let Some(name) = &w.name {
            o["name"] = Value::String(name.clone());
        }
        o
    }

    /// A room event as the shell reads it (`CORE_VISIT_ROOM`, `CORE_HOST_ROOM`): one object
    /// whose `"type"` says which. `None` for the events the shell hears another way (people,
    /// the room code, sharing).
    pub(super) fn room_json(event: &RoomEvent) -> Option<Value> {
        Some(match event {
            RoomEvent::Message {
                key,
                from,
                from_name,
                claimed_name,
                from_host,
                body,
                ts,
                direct,
            } => json!({
                "type": "message", "key": key, "from": from, "fromName": from_name,
                "claimedName": claimed_name, "fromHost": from_host, "body": body,
                "ts": if ts.is_finite() { json!(ts) } else { Value::Null }, "direct": direct,
            }),
            RoomEvent::Reaction { from, emoji } => {
                json!({"type": "reaction", "from": from, "emoji": emoji})
            }
            RoomEvent::Delivered { id, crossed } => {
                json!({"type": "delivered", "id": id, "crossed": crossed})
            }
            RoomEvent::Refused {
                id,
                reason,
                retry_after_ms,
            } => json!({
                "type": "refused", "id": id,
                "reason": match reason {
                    Refusal::Size => "size",
                    Refusal::Rate => "rate",
                    Refusal::Gone => "gone",
                    Refusal::Off => "off",
                    Refusal::Offline => "offline",
                },
                "retryAfterMs": retry_after_ms,
            }),
            RoomEvent::VerifyAsk => json!({"type": "verify"}),
            RoomEvent::Speakers { active, recent } => {
                json!({"type": "speakers", "active": active, "recent": recent})
            }
            RoomEvent::MyShare(m) => json!({"type": "myShare", "state": match m {
                MyShare::On => "on",
                MyShare::Off => "off",
                MyShare::Full => "full",
                MyShare::Rate => "rate",
                MyShare::GuestOff => "guestOff",
                MyShare::NoMedia => "noMedia",
            }}),
            RoomEvent::Room(st) => state_json(st),
            RoomEvent::TurnedOff { camera, mic, by } => json!({
                "type": "turnedOff", "camera": camera, "mic": mic,
                "by": match by {
                    OffBy::Host => "host",
                    OffBy::Rules => "rules",
                    OffBy::Cover => "cover",
                },
            }),
            RoomEvent::Line(up) => json!({"type": "line", "up": up}),
            RoomEvent::Invite(link) => match link {
                InviteLink::Making => json!({"type": "invite", "state": "making"}),
                InviteLink::Live(l) => json!({"type": "invite", "state": "live", "link": l}),
                InviteLink::Revoked => json!({"type": "invite", "state": "revoked"}),
            },
            RoomEvent::Invites(rows) => json!({
                "type": "invites",
                "invites": rows.iter().map(|r| json!({
                    "id": r.id,
                    "status": r.status,
                    "createdAt": r.created_at,
                    "expiresAt": r.expires_at,
                    "uses": r.uses,
                    "maxUses": r.max_uses,
                    "current": r.current,
                })).collect::<Vec<_>>(),
            }),
            RoomEvent::Knocks(waiting) => json!({
                "type": "knocks",
                "waiting": waiting.iter().map(waiting_json).collect::<Vec<_>>(),
            }),
            RoomEvent::DoorNote(note) => json!({"type": "doorNote", "text": note}),
            RoomEvent::DoorCount(c) => json!({"type": "doorCount", "count": match c {
                DoorCount::JustYou => "justYou",
                DoorCount::Few => "few",
                DoorCount::Several => "several",
                DoorCount::Many => "many",
            }}),
            RoomEvent::DoorNoteRefused => json!({"type": "doorNoteRefused"}),
            // No sound device or audio service: in without sound (the mic stays off, the room
            // isn't heard). The shell may say so; one that doesn't know it ignores it.
            RoomEvent::NoSound => json!({"type": "noSound"}),
            RoomEvent::People(_) | RoomEvent::RoomCode { .. } | RoomEvent::Sharing(_) => {
                return None
            }
            // The Together (paid room) pictures and refusals: this shell shows neither yet.
            RoomEvent::SeatImage { .. } | RoomEvent::NeedsPaidRoom => return None,
            // Meeting notes: the room's paid state and the host's switch, with `lapsed` while
            // they wait for the host's word in a new epoch. Captions follow them here too.
            RoomEvent::Notes { paid, on, lapsed } => {
                json!({"type": "notes", "paid": paid, "on": on, "lapsed": lapsed})
            }
            // The host asks every device to keep the room off captures. The engine sends it only
            // on a change, and only in a paid room: off until then, and off once the visit ends.
            RoomEvent::CaptureDeterrence(on) => json!({"type": "captureDeterrence", "on": on}),
            RoomEvent::File(e) => file_json(e),
            // TODO: the host link and taking the seat back. This shell has no screen for them
            // yet, and the link carries the host pass: it would cross into a C# string that can't
            // be wiped, for nothing to read. Sent once the shell shows them.
            RoomEvent::HostLink(_) | RoomEvent::BackAsHost => return None,
        })
    }

    fn text(t: Option<&str>) -> Option<CString> {
        t.map(|t| CString::new(t.replace('\0', " ")).unwrap_or_default())
    }

    fn ptr_of(t: &Option<CString>) -> *const c_char {
        t.as_ref().map_or(ptr::null(), |t| t.as_ptr())
    }

    #[derive(Clone, Copy)]
    enum Report {
        Visit(VisitCallback),
        Host(HostCallback),
    }

    /// Hears the door and tells the shell, in this ABI's events.
    struct Teller<'a> {
        shared: &'a Shared,
        door: &'a Arc<Door>,
        report: Report,
        data: SendPtr,
        /// In the room's call (a build with calls).
        call: bool,
        in_room: bool,
        /// The shell was told it is in (admitted, or the room is open).
        told_in: bool,
        code: Option<String>,
        link: Option<String>,
        host_seen: bool,
        departed: bool,
        covered: bool,
        people: Vec<Person>,
        others: HashSet<String>,
        knocks: HashSet<String>,
    }

    impl<'a> Teller<'a> {
        fn new(shared: &'a Shared, door: &'a Arc<Door>, report: Report, data: SendPtr) -> Self {
            Self {
                shared,
                door,
                report,
                data,
                call: CALLS,
                in_room: false,
                told_in: false,
                code: None,
                link: None,
                host_seen: false,
                departed: false,
                covered: false,
                people: Vec::new(),
                others: HashSet::new(),
                knocks: HashSet::new(),
            }
        }

        fn hosting(&self) -> bool {
            matches!(self.report, Report::Host(_))
        }

        /// A visit event. Hosting has none of these.
        fn visit(&self, kind: i32, end: i32, t: Option<&str>) {
            if let Report::Visit(cb) = self.report {
                let t = text(t);
                // A panic or unwind out of the callback must not escape.
                let _ = catch_unwind(|| cb(self.data.0 as *mut c_void, kind, end, ptr_of(&t)));
            }
        }

        /// A hosting event. A visit has none of these.
        fn host(&self, kind: i32, end: i32, a: Option<&str>, b: Option<&str>) {
            if let Report::Host(cb) = self.report {
                let (a, b) = (text(a), text(b));
                let _ = catch_unwind(|| {
                    cb(
                        self.data.0 as *mut c_void,
                        kind,
                        end,
                        ptr_of(&a),
                        ptr_of(&b),
                    )
                });
            }
        }

        /// The people and the slots as the shell reads them (see `CORE_VISIT_PEOPLE`).
        fn people_json(&self) -> String {
            let people: Vec<Value> = self.people.iter().map(person_json).collect();
            let tiles: serde_json::Map<String, serde_json::Value> = self
                .shared
                .slots
                .lock()
                .map(|s| s.tiles())
                .unwrap_or_default()
                .into_iter()
                .map(|(mid, id)| (mid, serde_json::Value::String(id)))
                .collect();
            serde_json::json!({"people": people, "tiles": tiles}).to_string()
        }

        /// A room event, to a visit or a meeting alike.
        fn tell_room(&self, json: &Value) {
            let json = json.to_string();
            self.visit(CORE_VISIT_ROOM, 0, Some(&json));
            self.host(CORE_HOST_ROOM, 0, Some(&json), None);
        }

        fn tell_people(&self) {
            if !self.told_in {
                return;
            }
            let json = self.people_json();
            self.visit(CORE_VISIT_PEOPLE, 0, Some(&json));
            self.host(CORE_HOST_PEOPLE, 0, Some(&json), None);
        }

        /// Tells the shell it is in, once the room code (and, hosting, the invite link) came.
        fn arrive(&mut self) {
            if self.told_in || !self.in_room {
                return;
            }
            let Some(code) = self.code.clone() else {
                return;
            };
            if self.hosting() {
                let Some(link) = self.link.clone() else {
                    return;
                };
                self.host(CORE_HOST_OPEN, 0, Some(&link), Some(&code));
            } else {
                self.visit(CORE_VISIT_ADMITTED, 0, Some(&code));
            }
            self.told_in = true;
            if self.call {
                if let Ok(mut c) = self.shared.call.lock() {
                    *c = Some(Arc::clone(self.door));
                }
                self.visit(CORE_VISIT_MEDIA, 0, None);
                self.host(CORE_HOST_MEDIA, 0, None, None);
            }
            self.tell_people();
        }

        fn room_state(&mut self, host: Option<&str>, covered: bool) {
            if host.is_some() {
                self.host_seen = true;
            } else if self.host_seen && !self.departed && !self.hosting() {
                self.departed = true;
                self.visit(CORE_VISIT_HOST_DEPARTED, 0, None);
            }
            if covered != self.covered {
                self.covered = covered;
                self.visit(
                    if covered {
                        CORE_VISIT_COVERED
                    } else {
                        CORE_VISIT_UNCOVERED
                    },
                    0,
                    None,
                );
            }
        }

        fn people(&mut self, people: Vec<Person>) {
            let others: Vec<&str> = people
                .iter()
                .filter(|p| !p.you)
                .map(|p| p.id.as_str())
                .collect();
            if let Ok(mut s) = self.shared.slots.lock() {
                s.members(&others);
            }
            if let Ok(mut f) = self.shared.frames.lock() {
                f.retain(|label, _| {
                    let id = label.strip_suffix(".share").unwrap_or(label);
                    others.contains(&id)
                });
            }
            if self.hosting() {
                let now: HashSet<String> = others.iter().map(|&id| id.to_owned()).collect();
                for id in now.difference(&self.others) {
                    self.host(CORE_HOST_JOINED, 0, Some(id), None);
                }
                for id in self.others.difference(&now) {
                    self.host(CORE_HOST_LEFT, 0, Some(id), None);
                }
                self.others = now;
            }
            self.people = people;
            self.tell_people();
        }

        fn knocks(&mut self, waiting: &[cloche_session::Waiting]) {
            let now: HashSet<String> = waiting.iter().map(|w| w.id.clone()).collect();
            for w in waiting.iter().filter(|w| !self.knocks.contains(&w.id)) {
                self.host(
                    CORE_HOST_KNOCK,
                    0,
                    Some(&w.id),
                    Some(w.name.as_deref().unwrap_or("")),
                );
            }
            let answered = self.shared.answered.lock().map(|mut a| {
                let gone: Vec<String> = self.knocks.difference(&now).cloned().collect();
                gone.into_iter()
                    .filter(|id| !a.remove(id))
                    .collect::<Vec<_>>()
            });
            for id in answered.unwrap_or_default() {
                self.host(CORE_HOST_WITHDRAWN, 0, Some(&id), None);
            }
            self.knocks = now;
        }

        /// Out of the room: its word on notes goes back to off, and what the call kept waits
        /// for `core_notes_finish`.
        fn notes_over(&self) {
            self.shared.captions.room_over();
        }

        /// The last event: the room is over.
        fn finish(&mut self, end: Option<End>) {
            self.shared.leave_call();
            self.notes_over();
            if let Ok(mut a) = self.shared.answered.lock() {
                a.clear();
            }
            if self.hosting() {
                let (code, why) = host_end(end, self.told_in);
                self.host(CORE_HOST_ENDED, code, why, None);
            } else {
                let (code, why) = visit_end(end, self.in_room);
                self.visit(CORE_VISIT_ENDED, code, why);
            }
        }
    }

    impl Listener for Teller<'_> {
        fn step(&mut self, step: Step) {
            match step {
                Step::Knocking => self.visit(CORE_VISIT_KNOCKING, 0, None),
                Step::InRoom => {
                    self.in_room = true;
                    self.arrive();
                }
                // Sent back to the waiting room: the call ends, and the knock starts over.
                Step::Returned => {
                    self.shared.leave_call();
                    self.notes_over();
                    self.in_room = false;
                    self.told_in = false;
                    self.code = None;
                    self.people.clear();
                    self.tell_room(&json!({"type": "returned"}));
                }
                // The line dropped: the call ends, and the guest knocks once more.
                Step::Reknocking => {
                    self.shared.leave_call();
                    self.notes_over();
                    self.in_room = false;
                    self.told_in = false;
                    self.code = None;
                    self.people.clear();
                    self.tell_room(&json!({"type": "reknock"}));
                }
                Step::Connecting | Step::Joining => {}
            }
        }

        fn room(&mut self, event: RoomEvent) {
            if let Some(json) = room_json(&event) {
                self.tell_room(&json);
            }
            match event {
                RoomEvent::RoomCode { code, .. } => {
                    if self.told_in {
                        self.visit(CORE_VISIT_CODE, 0, Some(&code));
                        self.host(CORE_HOST_CODE, 0, Some(&code), None);
                    }
                    self.code = Some(code);
                    self.arrive();
                }
                RoomEvent::Invite(InviteLink::Live(link)) => {
                    self.link = Some(link);
                    self.arrive();
                }
                RoomEvent::People(people) => self.people(people),
                RoomEvent::Sharing(ids) => {
                    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
                    if let Ok(mut s) = self.shared.slots.lock() {
                        s.shares(&ids);
                    }
                    self.tell_people();
                }
                RoomEvent::Room(state) => self.room_state(state.host.as_deref(), state.covered),
                // The room's word on notes reaches captions here, so line-keeping follows the
                // engine and never the shell's say.
                RoomEvent::Notes { paid, on, lapsed } => {
                    self.shared
                        .captions
                        .heard(crate::captions::RoomNotes { paid, on, lapsed });
                }
                RoomEvent::TurnedOff {
                    mic: true,
                    by: OffBy::Host,
                    ..
                } => self.visit(CORE_VISIT_MUTED_BY_HOST, 0, None),
                RoomEvent::Knocks(waiting) if self.hosting() => self.knocks(&waiting),
                _ => {}
            }
        }
    }

    const STOPPED: &str = "the room stopped unexpectedly";

    fn visit_end(end: Option<End>, in_room: bool) -> (i32, Option<&'static str>) {
        let Some(end) = end else {
            return (CORE_END_BROKEN, Some(STOPPED));
        };
        let code = match end {
            End::Left => CORE_END_LEFT,
            End::Host(Decision::NotNow) => CORE_END_NOT_NOW,
            End::Host(Decision::Denied) => CORE_END_DENIED,
            End::Host(Decision::Password) => CORE_END_PASSWORD,
            End::Host(Decision::IncompatibleClient) => CORE_END_INCOMPATIBLE,
            End::Server(ServerOutcome::Expired) => CORE_END_EXPIRED,
            End::Server(ServerOutcome::NoHost) | End::Refused => CORE_END_NO_HOST,
            End::Server(ServerOutcome::Full) => CORE_END_FULL,
            End::Server(ServerOutcome::InviteInvalid) | End::BadInvite => CORE_END_INVITE_INVALID,
            End::Server(ServerOutcome::Locked) => CORE_END_LOCKED,
            End::Removed => CORE_END_REMOVED,
            End::Ended => CORE_END_ROOM_ENDED,
            End::Network | End::Closed if !in_room => CORE_END_UNREACHABLE,
            End::Network | End::Closed | End::OutOfStep => CORE_END_LOST,
            End::PassRequired => CORE_END_PASS_REQUIRED,
            // A guest sends no host token; kept whole for the match.
            End::HostToken(_) => return (CORE_END_BROKEN, Some(TOKEN_REFUSED)),
            End::Local => return (CORE_END_BROKEN, Some("this device could not make its keys")),
            End::Media => return (CORE_END_BROKEN, Some("the call could not start")),
        };
        (code, None)
    }

    /// No room opened: the server refused the Together token.
    const TOKEN_REFUSED: &str = "the server refused the Together token";

    fn host_end(end: Option<End>, opened: bool) -> (i32, Option<&'static str>) {
        let code = match end {
            // Ending the meeting for everyone is the host's own leaving.
            Some(End::Left | End::Ended) => CORE_END_LEFT,
            Some(End::PassRequired) => CORE_END_PASS_REQUIRED,
            Some(End::HostToken(_)) => return (CORE_END_BROKEN, Some(TOKEN_REFUSED)),
            Some(End::Network | End::Closed) if !opened => CORE_END_UNREACHABLE,
            Some(End::Network | End::Closed | End::OutOfStep) => CORE_END_LOST,
            Some(End::Local) => {
                return (CORE_END_BROKEN, Some("this device could not make its keys"))
            }
            Some(End::Media) => return (CORE_END_BROKEN, Some("the call could not start")),
            _ => return (CORE_END_BROKEN, Some(STOPPED)),
        };
        (code, None)
    }

    fn spawn(
        name: &str,
        door: &DoorRef,
        run: impl FnOnce() + Send + 'static,
    ) -> Result<Running, FfiError> {
        let thread = std::thread::Builder::new()
            .name(name.into())
            .spawn(run)
            .map_err(|e| FfiError::new(CORE_ERR_STATE, format!("spawn failed: {e}")))?;
        Ok(Running {
            door: Arc::clone(door),
            thread,
        })
    }

    pub(super) fn visit(
        held: Arc<Held>,
        name: String,
        shared: Arc<Shared>,
        cb: VisitCallback,
        data: SendPtr,
    ) -> Result<Running, FfiError> {
        let door = Arc::new(Door::new());
        let d = Arc::clone(&door);
        spawn("cloche-visit", &door, move || {
            let data = data;
            let mut teller = Teller::new(&shared, &d, Report::Visit(cb), data);
            let end = catch_unwind(AssertUnwindSafe(|| {
                enter(&d, Way::Knock(&held.link), &name, &shared, &mut teller)
            }))
            .ok();
            teller.finish(end);
        })
    }

    pub(super) fn host(
        origin: String,
        pass: Option<BetaPass>,
        name: String,
        shared: Arc<Shared>,
        cb: HostCallback,
        data: SendPtr,
    ) -> Result<Running, FfiError> {
        let door = Arc::new(Door::new());
        door.set_beta_pass(pass.map(|p| p.as_str().to_owned()));
        let d = Arc::clone(&door);
        spawn("cloche-host", &door, move || {
            let data = data;
            let mut teller = Teller::new(&shared, &d, Report::Host(cb), data);
            let end = catch_unwind(AssertUnwindSafe(|| {
                enter(&d, Way::Host(&origin), &name, &shared, &mut teller)
            }))
            .ok();
            teller.finish(end);
        })
    }

    enum Way<'a> {
        Knock(&'a str),
        Host(&'a str),
    }

    /// Into the room, and its call where this build has calls: the device's mic and speaker,
    /// the camera frames the shell sends, and every member's frames into the slots' store.
    #[cfg(calls)]
    fn enter(
        door: &Door,
        way: Way<'_>,
        name: &str,
        shared: &Shared,
        teller: &mut Teller<'_>,
    ) -> End {
        use cloche_rtc::Audio;
        use cloche_session::CallVideo;

        let camera = cloche_rtc::video_source(CAMERA_WIDTH, CAMERA_HEIGHT).ok();
        if let Ok(mut c) = shared.camera.lock() {
            c.clone_from(&camera);
        }
        let (on_camera, on_mic) = shared.devices.lock().map_or((false, false), |d| *d);
        door.set_devices(on_camera, on_mic);
        let frames = Arc::clone(&shared.frames);
        let video = CallVideo {
            camera,
            sink: Some(Box::new(move |label, frame| {
                super::media::store(&frames, label, &frame)
            })),
        };
        // The microphone's noise suppression is on unless the shell turned it off, as the
        // web's default. A machine with no sound devices still joins the call, seen and
        // seeing, with nothing to hear or send.
        let audio = if cloche_rtc::device_audio_ready() {
            Audio::Device {
                quiet: !shared.noisy.load(std::sync::atomic::Ordering::SeqCst),
            }
        } else {
            Audio::Fed(cloche_rtc::audio_source())
        };
        match way {
            Way::Knock(link) => door.enter_call(link, name, audio, video, teller),
            Way::Host(origin) => door.host_call(origin, name, audio, video, teller),
        }
    }

    #[cfg(not(calls))]
    fn enter(
        door: &Door,
        way: Way<'_>,
        name: &str,
        _shared: &Shared,
        teller: &mut Teller<'_>,
    ) -> End {
        match way {
            Way::Knock(link) => door.enter(link, name, teller),
            Way::Host(origin) => door.host(origin, name, teller),
        }
    }

    /// The camera is sent at about this size: send_nv12 fits each frame to
    /// cloche_rtc::camera_size, as libwebrtc sends a feed at the size it gets.
    #[cfg(calls)]
    const CAMERA_WIDTH: u32 = cloche_rtc::CAMERA_MAX_WIDTH;
    #[cfg(calls)]
    const CAMERA_HEIGHT: u32 = 360;

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn members_keep_their_slots() {
            let mut s = Slots::default();
            s.members(&["a", "b", "c"]);
            assert_eq!(s.label("r0v").as_deref(), Some("a"));
            assert_eq!(s.label("r2v").as_deref(), Some("c"));
            s.members(&["c", "d"]);
            assert_eq!(s.label("r0v").as_deref(), Some("d"), "the lowest free slot");
            assert_eq!(s.label("r1v"), None);
            assert_eq!(s.label("r2v").as_deref(), Some("c"), "c stays put");
            assert_eq!(s.voice("r2a"), Some("c"));
            assert_eq!(s.voice("r1a"), None);
        }

        #[test]
        fn shares_read_the_share_label() {
            let mut s = Slots::default();
            s.members(&["a"]);
            s.shares(&["a"]);
            assert_eq!(s.label("s0v").as_deref(), Some("a.share"));
            assert_eq!(s.label("s1v"), None);
            assert_eq!(
                s.tiles(),
                vec![
                    ("r0v".to_owned(), "a".to_owned()),
                    ("r0a".to_owned(), "a".to_owned()),
                    ("s0v".to_owned(), "a".to_owned()),
                ]
            );
        }

        #[test]
        fn past_the_slots_has_no_tile_and_odd_mids_none() {
            let ids: Vec<String> = (0..12).map(|i| format!("m{i}")).collect();
            let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
            let mut s = Slots::default();
            s.members(&ids);
            assert_eq!(s.label("r8v").as_deref(), Some("m8"));
            assert_eq!(s.label("r9v"), None);
            for mid in ["", "r", "rv", "r01v", "r-1v", "x0v", "r0a", "s0a"] {
                assert_eq!(s.label(mid), None, "{mid}");
            }
        }

        #[test]
        fn ends_read_as_the_shell_knows_them() {
            assert_eq!(visit_end(Some(End::Network), false).0, CORE_END_UNREACHABLE);
            assert_eq!(visit_end(Some(End::Network), true).0, CORE_END_LOST);
            assert_eq!(visit_end(Some(End::Refused), false).0, CORE_END_NO_HOST);
            assert_eq!(visit_end(None, true), (CORE_END_BROKEN, Some(STOPPED)));
            assert_eq!(host_end(Some(End::Ended), true).0, CORE_END_LEFT);
            assert_eq!(
                host_end(Some(End::PassRequired), false).0,
                CORE_END_PASS_REQUIRED
            );
            assert_eq!(host_end(Some(End::Closed), false).0, CORE_END_UNREACHABLE);
        }

        #[test]
        fn room_events_read_as_the_shell_knows_them() {
            let m = room_json(&RoomEvent::Message {
                key: "k".into(),
                from: "a".into(),
                from_name: Some("Ada".into()),
                claimed_name: None,
                from_host: true,
                body: "hi".into(),
                ts: f64::NAN,
                direct: true,
            })
            .unwrap();
            assert_eq!(m["type"], "message");
            assert_eq!(m["fromName"], "Ada");
            assert!(m["claimedName"].is_null() && m["ts"].is_null());
            assert_eq!(m["direct"], true);

            let r = room_json(&RoomEvent::Refused {
                id: 4,
                reason: Refusal::Off,
                retry_after_ms: 0,
            })
            .unwrap();
            assert_eq!(
                (r["id"].as_u64(), r["reason"].as_str()),
                (Some(4), Some("off"))
            );

            let st = RoomState {
                host: Some("h".into()),
                cohosts: vec!["c".into()],
                locked: true,
                rules: RoomRules {
                    camera: Rule::On,
                    mic: Rule::Off,
                },
                paid: true,
                ..RoomState::default()
            };
            let v = room_json(&RoomEvent::Room(st)).unwrap();
            assert_eq!(v["type"], "room");
            assert_eq!(v["paid"], true);
            assert_eq!(v["host"], "h");
            assert_eq!(v["cohosts"][0], "c");
            assert_eq!(v["locked"], true);
            assert_eq!(v["rules"]["camera"], "on");
            assert_eq!(v["rules"]["mic"], "off");

            let off = room_json(&RoomEvent::TurnedOff {
                camera: false,
                mic: true,
                by: OffBy::Rules,
            })
            .unwrap();
            assert_eq!(off["by"], "rules");

            for (link, state) in [
                (InviteLink::Making, "making"),
                (InviteLink::Revoked, "revoked"),
                (InviteLink::Live("l".into()), "live"),
            ] {
                assert_eq!(room_json(&RoomEvent::Invite(link)).unwrap()["state"], state);
            }
            let rows = room_json(&RoomEvent::Invites(vec![cloche_session::InviteRow {
                id: "i1".into(),
                status: "active".into(),
                created_at: 1_700_000_000,
                expires_at: 0,
                uses: 2,
                max_uses: 0,
                current: true,
            }]))
            .unwrap();
            assert_eq!(rows["type"], "invites");
            assert_eq!(rows["invites"][0]["id"], "i1");
            assert_eq!(rows["invites"][0]["createdAt"], 1_700_000_000);
            assert_eq!(rows["invites"][0]["current"], true);
            assert_eq!(
                room_json(&RoomEvent::DoorCount(DoorCount::Several)).unwrap()["count"],
                "several"
            );
            assert!(room_json(&RoomEvent::DoorNote(None)).unwrap()["text"].is_null());
            let notes = room_json(&RoomEvent::Notes {
                paid: true,
                on: false,
                lapsed: true,
            })
            .unwrap();
            assert_eq!(
                notes,
                json!({"type": "notes", "paid": true, "on": false, "lapsed": true})
            );
            assert_eq!(
                room_json(&RoomEvent::CaptureDeterrence(true)).unwrap(),
                json!({"type": "captureDeterrence", "on": true})
            );
            assert!(room_json(&RoomEvent::Sharing(vec![])).is_none());
            assert!(room_json(&RoomEvent::People(vec![])).is_none());
        }

        #[test]
        fn knocks_carry_the_peephole() {
            let waiting = vec![
                Waiting {
                    id: "w1".into(),
                    name: Some("Bea".into()),
                    returning: true,
                    busy: false,
                    peek: Some(Peephole::Seen(cloche_session::PeekSnapshot {
                        camera: true,
                        mic: false,
                        rules_met: true,
                        preview_off: false,
                        image: Some(vec![0xff, 0xd8, 0xff]),
                    })),
                },
                Waiting {
                    id: "w2".into(),
                    name: None,
                    returning: false,
                    busy: true,
                    peek: Some(Peephole::Unreadable),
                },
            ];
            let v = room_json(&RoomEvent::Knocks(waiting)).unwrap();
            let w = v["waiting"].as_array().unwrap();
            assert_eq!(w[0]["name"], "Bea");
            assert_eq!(w[0]["returning"], true);
            assert_eq!(w[0]["peek"]["camera"], true);
            assert_eq!(w[0]["peek"]["rulesMet"], true);
            assert_eq!(w[0]["peek"]["image"], "/9j/");
            assert!(w[1].get("name").is_none());
            assert_eq!(w[1]["busy"], true);
            assert_eq!(w[1]["peek"]["unreadable"], true);
        }

        #[test]
        fn a_person_says_their_hand_and_devices() {
            let p = Person {
                id: "a".into(),
                name: None,
                you: false,
                host: false,
                camera: Some(true),
                mic: None,
                hand: true,
                tone: Some("fig"),
                away: false,
            };
            let v = person_json(&p);
            assert_eq!(v["hand"], true);
            assert_eq!(v["camera"], true);
            assert!(v.get("mic").is_none() && v.get("name").is_none());
            assert_eq!(v["tone"], "fig");
        }

        #[test]
        fn rules_read_as_sent() {
            assert_eq!(rule("on"), Some(Rule::On));
            assert_eq!(rule("off"), Some(Rule::Off));
            assert_eq!(rule("any"), Some(Rule::Any));
            assert_eq!(rule("On"), None);
        }
    }
}

#[cfg(not(feature = "standard"))]
mod room {
    use super::*;
    use rustwinui_engine::beta::BetaPass;

    pub(super) type DoorRef = ();

    pub(super) fn cancel(_door: &DoorRef) {}

    /// Captions run in every build: their words, and notes, which no room here ever allows.
    #[derive(Default)]
    pub(super) struct Shared {
        pub(super) captions: crate::captions::Live,
    }

    const NO_ROOMS: &str = "This build cannot join or open rooms yet.";

    pub(super) fn pass_bot(_origin: &str) -> Option<String> {
        None
    }

    pub(super) fn check_pass(_origin: &str, _pass: &BetaPass) -> Result<i32, FfiError> {
        Err(FfiError::new(CORE_ERR_UNSUPPORTED, NO_ROOMS))
    }

    pub(super) fn answer(
        _shared: &Shared,
        _door: &DoorRef,
        _client_id: &str,
        _let_in: bool,
    ) -> Result<(), FfiError> {
        Err(FfiError::new(CORE_ERR_UNSUPPORTED, NO_ROOMS))
    }

    pub(super) fn command(
        _shared: &Shared,
        _door: &DoorRef,
        _cmd: Command,
    ) -> Result<Option<u64>, FfiError> {
        Err(FfiError::new(CORE_ERR_UNSUPPORTED, NO_ROOMS))
    }

    pub(super) fn offer_files(
        _door: &DoorRef,
        _to: &str,
        _files: &str,
    ) -> Result<String, FfiError> {
        Err(FfiError::new(CORE_ERR_UNSUPPORTED, NO_ROOMS))
    }

    pub(super) fn visit(
        _held: Arc<Held>,
        _name: String,
        _shared: Arc<Shared>,
        _cb: VisitCallback,
        _data: SendPtr,
    ) -> Result<Running, FfiError> {
        Err(FfiError::new(CORE_ERR_UNSUPPORTED, NO_ROOMS))
    }

    pub(super) fn host(
        _origin: String,
        _pass: Option<BetaPass>,
        _name: String,
        _shared: Arc<Shared>,
        _cb: HostCallback,
        _data: SendPtr,
    ) -> Result<Running, FfiError> {
        Err(FfiError::new(CORE_ERR_UNSUPPORTED, NO_ROOMS))
    }
}

/// Sends one camera frame, NV12 as Windows' cameras give it (a luma plane of `height` rows at
/// `stride_y`, then interleaved chroma of `height / 2` rows at `stride_uv`; width and height
/// even), on the running call's video track. The planes are copied. Returns `CORE_ERR_STATE`
/// when no call runs or the frame does not fit, `CORE_ERR_UNSUPPORTED` in builds without calls.
///
/// # Safety
/// `ctx` from `core_new`; `y` readable for `stride_y * height` bytes and `uv` for
/// `stride_uv * height / 2`.
#[no_mangle]
pub unsafe extern "C" fn core_media_send_nv12(
    ctx: *mut c_void,
    width: i32,
    height: i32,
    y: *const u8,
    stride_y: i32,
    uv: *const u8,
    stride_uv: i32,
) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        let (w, h, y, sy, uv, suv) = nv12(width, height, y, stride_y, uv, stride_uv)?;
        media::send_nv12(&ctx.room, w, h, y, sy, uv, suv)
    })
}

/// A camera frame's width, height, luma plane and its stride, chroma plane and its stride.
type Nv12<'a> = (u32, u32, &'a [u8], u32, &'a [u8], u32);

/// The camera frame's planes, checked: even sizes up to 4096, strides at least the width.
///
/// # Safety
/// As `core_media_send_nv12`'s.
unsafe fn nv12<'a>(
    width: i32,
    height: i32,
    y: *const u8,
    stride_y: i32,
    uv: *const u8,
    stride_uv: i32,
) -> Result<Nv12<'a>, FfiError> {
    if y.is_null() || uv.is_null() {
        return Err(FfiError::new(CORE_ERR_NULL_ARG, "a plane is null"));
    }
    let bad = || FfiError::new(CORE_ERR_STATE, "that frame does not fit");
    let (w, h) = (
        u32::try_from(width).map_err(|_| bad())?,
        u32::try_from(height).map_err(|_| bad())?,
    );
    let (sy, suv) = (
        u32::try_from(stride_y).map_err(|_| bad())?,
        u32::try_from(stride_uv).map_err(|_| bad())?,
    );
    if w == 0 || h == 0 || w % 2 == 1 || h % 2 == 1 || w > 4096 || h > 4096 || sy < w || suv < w {
        return Err(bad());
    }
    let y = std::slice::from_raw_parts(y, sy as usize * h as usize);
    let uv = std::slice::from_raw_parts(uv, suv as usize * (h as usize / 2));
    Ok((w, h, y, sy, uv, suv))
}

// The camera effects' switches, the bits of `core_effects_set`. Mirror them in CameraEffects.cs.
/// "Blur background".
pub const CORE_EFFECT_BLUR: u32 = 1;
/// "Auto low light".
pub const CORE_EFFECT_LOW_LIGHT: u32 = 2;
/// "Reduce grain".
pub const CORE_EFFECT_GRAIN: u32 = 4;
/// "Mirror my video": the picture the room sees is flipped.
pub const CORE_EFFECT_MIRROR: u32 = 8;
/// "Portrait light".
pub const CORE_EFFECT_LIGHT: u32 = 16;
/// Follow: me.
pub const CORE_EFFECT_FOLLOW_ME: u32 = 32;
/// Follow: group.
pub const CORE_EFFECT_FOLLOW_GROUP: u32 = 64;

/// The camera effects on, as `CORE_EFFECT_*` bits; 0 turns them all off. They run on every
/// camera frame after, sent (`core_media_send_nv12`) or only looked at while getting ready
/// (`core_effects_preview_nv12`). `CORE_ERR_UNSUPPORTED` in builds without calls.
///
/// # Safety
/// `ctx` from `core_new`.
#[no_mangle]
pub unsafe extern "C" fn core_effects_set(ctx: *mut c_void, bits: u32) -> i32 {
    guard(|| media::set_effects(&self::ctx(ctx)?.room, bits))
}

/// One camera frame while getting ready, as `core_media_send_nv12` takes it: with any effect
/// on, the effects run on it for `core_effects_self_video`. Nothing is sent. Safe from any
/// thread.
///
/// # Safety
/// As `core_media_send_nv12`'s.
#[no_mangle]
pub unsafe extern "C" fn core_effects_preview_nv12(
    ctx: *mut c_void,
    width: i32,
    height: i32,
    y: *const u8,
    stride_y: i32,
    uv: *const u8,
    stride_uv: i32,
) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        let (w, h, y, sy, uv, suv) = nv12(width, height, y, stride_y, uv, stride_uv)?;
        media::preview_nv12(&ctx.room, w, h, y, sy, uv, suv)
    })
}

/// This member's own picture with the camera effects, as the room sees it, like
/// `core_media_remote_video`: `CORE_VIDEO_NONE` while every effect is off (show the camera as
/// it is). Safe from any thread.
///
/// # Safety
/// `ctx` from `core_new`; `bgra` writable for `cap` bytes (or null with `cap` 0); the out
/// arguments writable.
#[no_mangle]
pub unsafe extern "C" fn core_effects_self_video(
    ctx: *mut c_void,
    last: u32,
    bgra: *mut u8,
    cap: usize,
    width: *mut i32,
    height: *mut i32,
    count: *mut u32,
    result: *mut i32,
) -> i32 {
    guard(|| {
        if width.is_null() || height.is_null() || count.is_null() || result.is_null() {
            return Err(FfiError::new(CORE_ERR_NULL_ARG, "an out argument is null"));
        }
        *width = 0;
        *height = 0;
        *count = last;
        *result = CORE_VIDEO_NONE;
        let ctx = self::ctx(ctx)?;
        let buf: &mut [u8] = if bgra.is_null() || cap == 0 {
            &mut []
        } else {
            std::slice::from_raw_parts_mut(bgra, cap)
        };
        let (r, w, h, n) = media::self_video(&ctx.room, last, buf)?;
        *result = r;
        *width = w;
        *height = h;
        *count = n;
        Ok(())
    })
}

/// The running call's microphone on (nonzero) or off. Off, not one audio frame leaves, from the
/// call's first. Returns `CORE_ERR_STATE` when no call runs.
///
/// # Safety
/// `ctx` from `core_new`.
#[no_mangle]
pub unsafe extern "C" fn core_media_set_mic(ctx: *mut c_void, on: u8) -> i32 {
    guard(|| media::set_mic(&self::ctx(ctx)?.room, on != 0))
}

/// The running call's camera on (nonzero) or off. Off, it sends black frames instead of a
/// frozen last one. Returns `CORE_ERR_STATE` when no call runs.
///
/// # Safety
/// `ctx` from `core_new`.
#[no_mangle]
pub unsafe extern "C" fn core_media_set_camera(ctx: *mut c_void, on: u8) -> i32 {
    guard(|| media::set_camera(&self::ctx(ctx)?.room, on != 0))
}

/// The running call's sound from the room on (nonzero) or off. Off, everyone in the room plays
/// silence; sending is unchanged. Returns `CORE_ERR_STATE` when no call runs.
///
/// # Safety
/// `ctx` from `core_new`.
#[no_mangle]
pub unsafe extern "C" fn core_media_set_speaker(ctx: *mut c_void, on: u8) -> i32 {
    guard(|| media::set_speaker(&self::ctx(ctx)?.room, on != 0))
}

/// The running call's microphone and speaker, by Windows device id (`mic`, `speaker`; null or
/// empty is the system's default). A changed device moves at once. Returns `CORE_ERR_STATE` when
/// no call runs.
///
/// # Safety
/// `ctx` from `core_new`; `mic` and `speaker` null or valid C strings.
#[no_mangle]
pub unsafe extern "C" fn core_media_set_devices(
    ctx: *mut c_void,
    mic: *const c_char,
    speaker: *const c_char,
) -> i32 {
    guard(|| {
        let mic = if mic.is_null() {
            ""
        } else {
            str_arg(mic, "mic")?
        };
        let speaker = if speaker.is_null() {
            ""
        } else {
            str_arg(speaker, "speaker")?
        };
        media::set_devices(&self::ctx(ctx)?.room, mic, speaker)
    })
}

/// The microphone's noise suppression on (nonzero, the default) or off: the web's "Reduce
/// background noise". A running call's mic changes at once; every call joined after takes it.
///
/// # Safety
/// `ctx` from `core_new`.
#[no_mangle]
pub unsafe extern "C" fn core_media_set_noise_reduction(ctx: *mut c_void, on: u8) -> i32 {
    guard(|| media::reduce_noise(&self::ctx(ctx)?.room, on != 0))
}

/// Shares this member's screen with the room, its frames `width` x `height` at first (later
/// frames may differ), sent through `core_media_send_screen`. With `sound` nonzero, the share's
/// sound goes too, sent through `core_media_send_share_sound`. The outcome comes as a `myShare`
/// room event: `on` once the server gives it a place, or why not. Returns `CORE_ERR_STATE` when
/// no call runs or the size is out of range.
///
/// # Safety
/// `ctx` from `core_new`.
#[no_mangle]
pub unsafe extern "C" fn core_media_share_start(
    ctx: *mut c_void,
    width: i32,
    height: i32,
    sound: u8,
) -> i32 {
    guard(|| {
        let bad = || FfiError::new(CORE_ERR_STATE, "that size does not fit");
        let (w, h) = (
            u32::try_from(width).map_err(|_| bad())?,
            u32::try_from(height).map_err(|_| bad())?,
        );
        if w == 0 || h == 0 || w > 8192 || h > 8192 {
            return Err(bad());
        }
        media::share_start(&self::ctx(ctx)?.room, w, h, sound != 0)
    })
}

/// Sends 10 ms of the share's sound: `count` 16-bit samples at 48 kHz, left then right
/// (`CORE_SHARE_SOUND_SAMPLES` of them). Ignored, with `CORE_ERR_STATE`, while not sharing with
/// sound or for any other count.
///
/// # Safety
/// `ctx` from `core_new`; `samples` readable for `count` samples.
#[no_mangle]
pub unsafe extern "C" fn core_media_send_share_sound(
    ctx: *mut c_void,
    samples: *const i16,
    count: i32,
) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        if samples.is_null() {
            return Err(FfiError::new(CORE_ERR_NULL_ARG, "samples is null"));
        }
        if usize::try_from(count).ok() != Some(CORE_SHARE_SOUND_SAMPLES as usize) {
            return Err(FfiError::new(CORE_ERR_STATE, "10 ms of stereo, please"));
        }
        let samples = std::slice::from_raw_parts(samples, CORE_SHARE_SOUND_SAMPLES as usize);
        media::send_share_sound(&ctx.room, samples)
    })
}

/// Sends one picture of the shared screen, BGRA8 as Windows captures it (`height` rows of
/// `stride` bytes; width and height even). Ignored, with `CORE_ERR_STATE`, while not sharing or
/// when the picture does not fit.
///
/// # Safety
/// `ctx` from `core_new`; `bgra` readable for `stride * height` bytes.
#[no_mangle]
pub unsafe extern "C" fn core_media_send_screen(
    ctx: *mut c_void,
    width: i32,
    height: i32,
    bgra: *const u8,
    stride: i32,
) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        if bgra.is_null() {
            return Err(FfiError::new(CORE_ERR_NULL_ARG, "bgra is null"));
        }
        let bad = || FfiError::new(CORE_ERR_STATE, "that picture does not fit");
        let (w, h, st) = (
            u32::try_from(width).map_err(|_| bad())?,
            u32::try_from(height).map_err(|_| bad())?,
            u32::try_from(stride).map_err(|_| bad())?,
        );
        if w == 0 || h == 0 || w % 2 == 1 || h % 2 == 1 || w > 8192 || h > 8192 || st < w * 4 {
            return Err(bad());
        }
        let bgra = std::slice::from_raw_parts(bgra, st as usize * h as usize);
        media::send_screen(&ctx.room, w, h, bgra, st)
    })
}

/// Stops sharing this member's screen; pictures sent after it are dropped. Returns
/// `CORE_ERR_STATE` when no call runs.
///
/// # Safety
/// `ctx` from `core_new`.
#[no_mangle]
pub unsafe extern "C" fn core_media_share_stop(ctx: *mut c_void) -> i32 {
    guard(|| media::share_stop(&self::ctx(ctx)?.room))
}

/// Writes the latest decoded frame of the receive slot `mid` (`r0v`, `s0v`, ...) into `bgra`
/// as rows of `width * 4` bytes (Windows' BGRA8), when it is newer than `last` (a previous
/// call's `*count`; 0 at first). Sets `*result` to a `CORE_VIDEO_*` value, and `*width`,
/// `*height` and `*count` when there is a frame. Nothing reaches the buffer that the slot's
/// decrypting hook did not authenticate.
///
/// # Safety
/// `ctx` from `core_new`; `mid` a valid C string; `bgra` writable for `cap` bytes (or null with
/// `cap` 0); `width`, `height`, `count` and `result` writable.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn core_media_remote_video(
    ctx: *mut c_void,
    mid: *const c_char,
    last: u32,
    bgra: *mut u8,
    cap: usize,
    width: *mut i32,
    height: *mut i32,
    count: *mut u32,
    result: *mut i32,
) -> i32 {
    guard(|| {
        if width.is_null() || height.is_null() || count.is_null() || result.is_null() {
            return Err(FfiError::new(CORE_ERR_NULL_ARG, "an out argument is null"));
        }
        *width = 0;
        *height = 0;
        *count = last;
        *result = CORE_VIDEO_NO_CALL;
        let ctx = self::ctx(ctx)?;
        let mid = str_arg(mid, "mid")?;
        let buf: &mut [u8] = if bgra.is_null() || cap == 0 {
            &mut []
        } else {
            std::slice::from_raw_parts_mut(bgra, cap)
        };
        let (r, w, h, n) = media::remote_video(&ctx.room, mid, last, buf)?;
        *result = r;
        *width = w;
        *height = h;
        *count = n;
        Ok(())
    })
}

/// The sound level of the running call's receive slot `mid` (`r0a`, …) for the speaking ring:
/// the RMS of its decoded audio, 0 to 1, written to `*level`; negative while that slot has no
/// audio or no call runs. Safe from any thread.
///
/// # Safety
/// `ctx` from `core_new`; `mid` a valid C string; `level` writable.
#[no_mangle]
pub unsafe extern "C" fn core_media_audio_level(
    ctx: *mut c_void,
    mid: *const c_char,
    level: *mut f32,
) -> i32 {
    guard(|| {
        if level.is_null() {
            return Err(FfiError::new(CORE_ERR_NULL_ARG, "level is null"));
        }
        *level = -1.0;
        let ctx = self::ctx(ctx)?;
        let mid = str_arg(mid, "mid")?;
        *level = media::audio_level(&ctx.room, mid)?.unwrap_or(-1.0);
        Ok(())
    })
}

/// Your microphone's sound level in the running call, for your own speaking ring: the RMS of what
/// the call sends, after gain control and noise suppression, 0 to 1, written to `*level`; negative
/// while no call runs. Safe from any thread.
///
/// # Safety
/// `ctx` from `core_new`; `level` writable.
#[no_mangle]
pub unsafe extern "C" fn core_media_mic_level(ctx: *mut c_void, level: *mut f32) -> i32 {
    guard(|| {
        if level.is_null() {
            return Err(FfiError::new(CORE_ERR_NULL_ARG, "level is null"));
        }
        *level = -1.0;
        let ctx = self::ctx(ctx)?;
        *level = media::mic_level(&ctx.room)?.unwrap_or(-1.0);
        Ok(())
    })
}

/// A shared screen's size within 1920 x 1080, its shape kept and both sides even.
#[cfg_attr(not(calls), allow(dead_code))]
fn share_fit(width: u32, height: u32) -> (u32, u32) {
    const W: u64 = 1920;
    const H: u64 = 1080;
    let (w, h) = (u64::from(width), u64::from(height));
    if w <= W && h <= H {
        return (width, height);
    }
    // The tighter of the two limits, in whole numbers.
    let (w, h) = if w * H > h * W {
        (W, h * W / w)
    } else {
        (w * H / h, H)
    };
    let even = |n: u64| u32::try_from(n.max(2) & !1).unwrap_or(2);
    (even(w), even(h))
}

#[cfg(test)]
mod share_fit_tests {
    use super::share_fit;

    #[test]
    fn a_shared_screen_fits_1080p() {
        assert_eq!(share_fit(1280, 720), (1280, 720));
        assert_eq!(share_fit(1920, 1080), (1920, 1080));
        assert_eq!(share_fit(3840, 2160), (1920, 1080));
        assert_eq!(share_fit(2880, 1920), (1620, 1080));
        assert_eq!(share_fit(3440, 1440), (1920, 802));
        assert_eq!(share_fit(1080, 2400), (486, 1080));
    }
}

// A rooms-only test build (CLOCHE_ROOMS_ONLY) links the camera effects without a call to run
// them on.
#[cfg(all(not(calls), feature = "standard", any(windows, target_os = "linux")))]
use cloche_effects as _;

/// The running call's media, over `cloche-session`'s door and `cloche-rtc`.
#[cfg(calls)]
mod media {
    use super::*;
    use std::collections::HashMap;
    use std::sync::OnceLock;
    use std::time::Instant;

    use cloche_rtc::libwebrtc::video_frame::{
        BoxVideoFrame, NV12Buffer, VideoFormatType, VideoFrame, VideoRotation,
    };

    use crate::room::{Frame, Shared};

    /// Keeps a member's newest frame as BGRA8 (libyuv's ARGB is B, G, R, A in memory).
    pub(super) fn store(
        frames: &Mutex<HashMap<String, Frame>>,
        label: &str,
        frame: &BoxVideoFrame,
    ) {
        let (w, h) = (frame.buffer.width(), frame.buffer.height());
        if w == 0 || h == 0 || w > 4096 || h > 4096 {
            return;
        }
        let Ok(mut frames) = frames.lock() else {
            return;
        };
        let f = frames.entry(label.to_owned()).or_default();
        f.bgra.resize(w as usize * h as usize * 4, 0);
        frame.buffer.to_argb(
            VideoFormatType::ARGB,
            &mut f.bgra,
            w * 4,
            w as i32,
            h as i32,
        );
        f.width = w;
        f.height = h;
        f.count = f.count.wrapping_add(1).max(1);
    }

    fn devices(room: &Shared, camera: Option<bool>, mic: Option<bool>) -> Result<(), FfiError> {
        let door = room.live()?;
        let mut d = lock(&room.devices)?;
        if let Some(on) = camera {
            d.0 = on;
        }
        if let Some(on) = mic {
            d.1 = on;
        }
        door.set_devices(d.0, d.1);
        Ok(())
    }

    pub(super) fn set_mic(room: &Shared, on: bool) -> Result<(), FfiError> {
        devices(room, None, Some(on))
    }

    pub(super) fn set_camera(room: &Shared, on: bool) -> Result<(), FfiError> {
        devices(room, Some(on), None)
    }

    pub(super) fn set_speaker(room: &Shared, on: bool) -> Result<(), FfiError> {
        room.live()?.hear_room(on);
        Ok(())
    }

    pub(super) fn set_devices(room: &Shared, mic: &str, speaker: &str) -> Result<(), FfiError> {
        room.live()?.use_audio_devices(mic, speaker);
        Ok(())
    }

    pub(super) fn reduce_noise(room: &Shared, on: bool) -> Result<(), FfiError> {
        room.noisy.store(!on, std::sync::atomic::Ordering::SeqCst);
        if let Ok(door) = room.live() {
            door.reduce_noise(on);
        }
        Ok(())
    }

    /// Microseconds on one monotonic clock, for each frame's capture time.
    fn now_us() -> i64 {
        static START: OnceLock<Instant> = OnceLock::new();
        let start = START.get_or_init(Instant::now);
        i64::try_from(start.elapsed().as_micros()).unwrap_or(i64::MAX)
    }

    /// The camera effects as the shell last set them, the engine that runs them, and this
    /// member's own picture with them (what the room sees), for the shell's self view.
    #[derive(Default)]
    pub(crate) struct Look {
        engine: cloche_effects::Engine,
        work: cloche_effects::picture::Frame,
        view: Frame,
    }

    /// Copies `height` rows of `width` bytes between strided planes.
    fn rows(
        src: &[u8],
        src_stride: usize,
        dst: &mut [u8],
        dst_stride: usize,
        width: usize,
        n: usize,
    ) {
        for r in 0..n {
            dst[r * dst_stride..][..width].copy_from_slice(&src[r * src_stride..][..width]);
        }
    }

    pub(super) fn set_effects(room: &Shared, bits: u32) -> Result<(), FfiError> {
        let mut look = lock(&room.look)?;
        look.engine.set(cloche_effects::Effects::from_bits(bits));
        if !look.engine.effects().any() {
            look.view = Frame::default();
            look.work = cloche_effects::picture::Frame::default();
        }
        Ok(())
    }

    /// With any effect on: runs them on this camera frame, keeps the result as the self view,
    /// and gives it back as NV12 to send. None while every effect is off.
    fn looked(
        room: &Shared,
        width: u32,
        height: u32,
        y: &[u8],
        stride_y: u32,
        uv: &[u8],
        stride_uv: u32,
    ) -> Result<Option<NV12Buffer>, FfiError> {
        let mut look = lock(&room.look)?;
        if !look.engine.effects().any() {
            return Ok(None);
        }
        let Look { engine, work, view } = &mut *look;
        let (w, h) = (width as usize, height as usize);
        work.width = w;
        work.height = h;
        work.y.resize(w * h, 16);
        work.uv.resize(w * h / 2, 128);
        rows(y, stride_y as usize, &mut work.y, w, w, h);
        rows(uv, stride_uv as usize, &mut work.uv, w, w, h / 2);
        engine.process(work);
        let (ow, oh) = (work.width as u32, work.height as u32);
        let mut buffer = NV12Buffer::new(ow, oh);
        {
            let (dst_sy, dst_suv) = buffer.strides();
            let (dy, duv) = buffer.data_mut();
            let ow = ow as usize;
            rows(&work.y, ow, dy, dst_sy as usize, ow, oh as usize);
            rows(&work.uv, ow, duv, dst_suv as usize, ow, oh as usize / 2);
        }
        view.bgra.resize(ow as usize * oh as usize * 4, 0);
        use cloche_rtc::libwebrtc::video_frame::native::VideoFrameBufferExt;
        buffer.to_argb(
            VideoFormatType::ARGB,
            &mut view.bgra,
            ow * 4,
            ow as i32,
            oh as i32,
        );
        view.width = ow;
        view.height = oh;
        view.count = view.count.wrapping_add(1).max(1);
        Ok(Some(buffer))
    }

    /// A camera frame while getting ready: the effects run on it for the self view; nothing is
    /// sent.
    pub(super) fn preview_nv12(
        room: &Shared,
        width: u32,
        height: u32,
        y: &[u8],
        stride_y: u32,
        uv: &[u8],
        stride_uv: u32,
    ) -> Result<(), FfiError> {
        looked(room, width, height, y, stride_y, uv, stride_uv).map(|_| ())
    }

    /// This member's own picture with the effects, newest first; `CORE_VIDEO_NONE` while every
    /// effect is off.
    pub(super) fn self_video(
        room: &Shared,
        last: u32,
        bgra: &mut [u8],
    ) -> Result<(i32, i32, i32, u32), FfiError> {
        let look = lock(&room.look)?;
        let f = &look.view;
        let dim = |n: u32| i32::try_from(n).unwrap_or(0);
        Ok(if !look.engine.effects().any() || f.count == 0 {
            (CORE_VIDEO_NONE, 0, 0, last)
        } else if f.count == last {
            (CORE_VIDEO_SAME, 0, 0, f.count)
        } else if bgra.len() < f.bgra.len() {
            (CORE_VIDEO_TOO_SMALL, dim(f.width), dim(f.height), last)
        } else {
            bgra[..f.bgra.len()].copy_from_slice(&f.bgra);
            (CORE_VIDEO_FRAME, dim(f.width), dim(f.height), f.count)
        })
    }

    pub(super) fn send_nv12(
        room: &Shared,
        width: u32,
        height: u32,
        y: &[u8],
        stride_y: u32,
        uv: &[u8],
        stride_uv: u32,
    ) -> Result<(), FfiError> {
        room.live()?;
        let camera = lock(&room.camera)?
            .clone()
            .ok_or_else(|| FfiError::new(CORE_ERR_STATE, "no call is running"))?;
        let buffer = match looked(room, width, height, y, stride_y, uv, stride_uv)? {
            Some(b) => b,
            None => {
                let mut buffer = NV12Buffer::new(width, height);
                let (dst_sy, dst_suv) = buffer.strides();
                let (dy, duv) = buffer.data_mut();
                let (w, h) = (width as usize, height as usize);
                rows(y, stride_y as usize, dy, dst_sy as usize, w, h);
                rows(uv, stride_uv as usize, duv, dst_suv as usize, w, h / 2);
                buffer
            }
        };
        // Fitted to the web's camera size: the bridge sends one layer, and a
        // web guest may never be given a bigger one.
        let buffer = cloche_rtc::fit_camera(buffer);
        let mut frame = VideoFrame::new(VideoRotation::VideoRotation0, buffer);
        frame.timestamp_us = now_us();
        camera.capture_frame(&frame);
        Ok(())
    }

    pub(super) fn share_start(
        room: &Shared,
        width: u32,
        height: u32,
        with_sound: bool,
    ) -> Result<(), FfiError> {
        let door = room.live()?;
        let screen = cloche_rtc::screen_source(width, height)
            .map_err(|e| FfiError::new(CORE_ERR_STATE, e))?;
        let sound = with_sound.then(cloche_rtc::ShareSound::new);
        *lock(&room.screen)? = Some(screen.clone());
        lock(&room.share_sound)?.clone_from(&sound);
        let asked = door.share(Some(cloche_session::Screen {
            video: screen,
            sound,
        }));
        if !asked {
            lock(&room.screen)?.take();
            lock(&room.share_sound)?.take();
            return Err(FfiError::new(CORE_ERR_STATE, "no call is running"));
        }
        Ok(())
    }

    pub(super) fn send_screen(
        room: &Shared,
        width: u32,
        height: u32,
        bgra: &[u8],
        stride: u32,
    ) -> Result<(), FfiError> {
        use cloche_rtc::libwebrtc::native::yuv_helper;
        use cloche_rtc::libwebrtc::video_frame::I420Buffer;

        let screen = lock(&room.screen)?
            .clone()
            .ok_or_else(|| FfiError::new(CORE_ERR_STATE, "not sharing"))?;
        let mut buffer = I420Buffer::new(width, height);
        let (sy, su, sv) = buffer.strides();
        let (dy, du, dv) = buffer.data_mut();
        // libyuv's "ARGB" is B, G, R, A in memory: Windows' BGRA8.
        yuv_helper::argb_to_i420(
            bgra,
            stride,
            dy,
            sy,
            du,
            su,
            dv,
            sv,
            width as i32,
            height as i32,
        );
        // At most 1920 x 1080, as the web asks of the browser's picker.
        let (w, h) = share_fit(width, height);
        if (w, h) != (width, height) {
            buffer = buffer.scale(w as i32, h as i32);
        }
        let mut frame = VideoFrame::new(VideoRotation::VideoRotation0, buffer);
        frame.timestamp_us = now_us();
        screen.capture_frame(&frame);
        Ok(())
    }

    pub(super) fn share_stop(room: &Shared) -> Result<(), FfiError> {
        let door = room.live()?;
        lock(&room.screen)?.take();
        lock(&room.share_sound)?.take();
        door.share(None);
        Ok(())
    }

    const _: () = assert!(CORE_SHARE_SOUND_SAMPLES as usize == cloche_rtc::ShareSound::FEED);

    pub(super) fn send_share_sound(room: &Shared, samples: &[i16]) -> Result<(), FfiError> {
        let sound = lock(&room.share_sound)?
            .clone()
            .ok_or_else(|| FfiError::new(CORE_ERR_STATE, "not sharing sound"))?;
        if sound.feed(samples) {
            Ok(())
        } else {
            Err(FfiError::new(CORE_ERR_STATE, "the sound did not go"))
        }
    }

    pub(super) fn audio_level(room: &Shared, mid: &str) -> Result<Option<f32>, FfiError> {
        let Some(door) = lock(&room.call)?.clone() else {
            return Ok(None);
        };
        let Some(member) = lock(&room.slots)?.voice(mid).map(str::to_owned) else {
            return Ok(None);
        };
        let level = door
            .levels()
            .into_iter()
            .find(|(id, _)| *id == member)
            .map_or(0.0, |(_, l)| l);
        Ok(Some(level as f32))
    }

    pub(super) fn mic_level(room: &Shared) -> Result<Option<f32>, FfiError> {
        let Some(door) = lock(&room.call)?.clone() else {
            return Ok(None);
        };
        Ok(Some(door.mic_level().unwrap_or(0.0) as f32))
    }

    /// Which call is running, as an id that changes when a new call starts; 0 for none.
    pub(super) fn call_id(room: &Shared) -> Result<usize, FfiError> {
        Ok(lock(&room.call)?
            .as_ref()
            .map_or(0, |door| Arc::as_ptr(door) as usize))
    }

    pub(super) fn set_captions(room: &Shared, on: bool) -> Result<(), FfiError> {
        if let Some(door) = lock(&room.call)?.clone() {
            door.set_captions(on);
        }
        Ok(())
    }

    pub(super) fn set_own_voice(room: &Shared, on: bool) -> Result<(), FfiError> {
        if let Some(door) = lock(&room.call)?.clone() {
            door.set_own_captions(on);
        }
        Ok(())
    }

    /// Whether your own voice goes to captions now: asked for, with the mic on.
    pub(super) fn own_voice(room: &Shared) -> Result<bool, FfiError> {
        Ok(lock(&room.call)?
            .as_ref()
            .is_some_and(|door| door.captions_own()))
    }

    /// The voice slot's waiting caption sound, or your own: (samples moved, their rate).
    pub(super) fn take_audio(
        room: &Shared,
        mid: &str,
        out: &mut [i16],
    ) -> Result<(usize, u32), FfiError> {
        let Some(door) = lock(&room.call)?.clone() else {
            return Ok((0, 0));
        };
        if mid == captions::OWN_SLOT {
            return Ok(door.take_own_audio(out));
        }
        let Some(member) = lock(&room.slots)?.voice(mid).map(str::to_owned) else {
            return Ok((0, 0));
        };
        Ok(door.take_audio(&member, out))
    }

    pub(super) fn remote_video(
        room: &Shared,
        mid: &str,
        last: u32,
        bgra: &mut [u8],
    ) -> Result<(i32, i32, i32, u32), FfiError> {
        if lock(&room.call)?.is_none() {
            return Ok((CORE_VIDEO_NO_CALL, 0, 0, last));
        }
        let Some(label) = lock(&room.slots)?.label(mid) else {
            return Ok((CORE_VIDEO_NONE, 0, 0, last));
        };
        let frames = lock(&room.frames)?;
        let dim = |n: u32| i32::try_from(n).unwrap_or(0);
        Ok(match frames.get(&label) {
            None => (CORE_VIDEO_NONE, 0, 0, last),
            Some(f) if f.count == last => (CORE_VIDEO_SAME, 0, 0, f.count),
            Some(f) if bgra.len() < f.bgra.len() => {
                (CORE_VIDEO_TOO_SMALL, dim(f.width), dim(f.height), last)
            }
            Some(f) => {
                bgra[..f.bgra.len()].copy_from_slice(&f.bgra);
                (CORE_VIDEO_FRAME, dim(f.width), dim(f.height), f.count)
            }
        })
    }
}

#[cfg(not(calls))]
mod media {
    use super::*;
    use crate::room::Shared;

    const NO_CALLS: &str = "This build has no calls yet.";

    pub(super) fn call_id(_room: &Shared) -> Result<usize, FfiError> {
        Ok(0)
    }

    pub(super) fn set_captions(_room: &Shared, _on: bool) -> Result<(), FfiError> {
        Ok(())
    }

    pub(super) fn set_own_voice(_room: &Shared, _on: bool) -> Result<(), FfiError> {
        Ok(())
    }

    pub(super) fn own_voice(_room: &Shared) -> Result<bool, FfiError> {
        Ok(false)
    }

    pub(super) fn take_audio(
        _room: &Shared,
        _mid: &str,
        _out: &mut [i16],
    ) -> Result<(usize, u32), FfiError> {
        Ok((0, 0))
    }

    pub(super) fn set_mic(_room: &Shared, _on: bool) -> Result<(), FfiError> {
        Err(FfiError::new(CORE_ERR_UNSUPPORTED, NO_CALLS))
    }

    pub(super) fn set_camera(_room: &Shared, _on: bool) -> Result<(), FfiError> {
        Err(FfiError::new(CORE_ERR_UNSUPPORTED, NO_CALLS))
    }

    pub(super) fn set_speaker(_room: &Shared, _on: bool) -> Result<(), FfiError> {
        Err(FfiError::new(CORE_ERR_UNSUPPORTED, NO_CALLS))
    }

    pub(super) fn set_devices(_room: &Shared, _mic: &str, _speaker: &str) -> Result<(), FfiError> {
        Err(FfiError::new(CORE_ERR_UNSUPPORTED, NO_CALLS))
    }

    pub(super) fn reduce_noise(_room: &Shared, _on: bool) -> Result<(), FfiError> {
        Err(FfiError::new(CORE_ERR_UNSUPPORTED, NO_CALLS))
    }

    pub(super) fn share_start(
        _room: &Shared,
        _width: u32,
        _height: u32,
        _sound: bool,
    ) -> Result<(), FfiError> {
        Err(FfiError::new(CORE_ERR_UNSUPPORTED, NO_CALLS))
    }

    pub(super) fn send_share_sound(_room: &Shared, _samples: &[i16]) -> Result<(), FfiError> {
        Err(FfiError::new(CORE_ERR_UNSUPPORTED, NO_CALLS))
    }

    pub(super) fn send_screen(
        _room: &Shared,
        _width: u32,
        _height: u32,
        _bgra: &[u8],
        _stride: u32,
    ) -> Result<(), FfiError> {
        Err(FfiError::new(CORE_ERR_UNSUPPORTED, NO_CALLS))
    }

    pub(super) fn share_stop(_room: &Shared) -> Result<(), FfiError> {
        Err(FfiError::new(CORE_ERR_UNSUPPORTED, NO_CALLS))
    }

    pub(super) fn send_nv12(
        _room: &Shared,
        _width: u32,
        _height: u32,
        _y: &[u8],
        _stride_y: u32,
        _uv: &[u8],
        _stride_uv: u32,
    ) -> Result<(), FfiError> {
        Err(FfiError::new(CORE_ERR_UNSUPPORTED, NO_CALLS))
    }

    pub(super) fn remote_video(
        _room: &Shared,
        _mid: &str,
        last: u32,
        _bgra: &mut [u8],
    ) -> Result<(i32, i32, i32, u32), FfiError> {
        Ok((CORE_VIDEO_NO_CALL, 0, 0, last))
    }

    pub(super) fn set_effects(_room: &Shared, _bits: u32) -> Result<(), FfiError> {
        Err(FfiError::new(CORE_ERR_UNSUPPORTED, NO_CALLS))
    }

    pub(super) fn preview_nv12(
        _room: &Shared,
        _width: u32,
        _height: u32,
        _y: &[u8],
        _stride_y: u32,
        _uv: &[u8],
        _stride_uv: u32,
    ) -> Result<(), FfiError> {
        Err(FfiError::new(CORE_ERR_UNSUPPORTED, NO_CALLS))
    }

    pub(super) fn self_video(
        _room: &Shared,
        last: u32,
        _bgra: &mut [u8],
    ) -> Result<(i32, i32, i32, u32), FfiError> {
        Ok((CORE_VIDEO_NONE, 0, 0, last))
    }

    pub(super) fn audio_level(_room: &Shared, _mid: &str) -> Result<Option<f32>, FfiError> {
        Ok(None)
    }

    pub(super) fn mic_level(_room: &Shared) -> Result<Option<f32>, FfiError> {
        Ok(None)
    }
}

/// Bit set in `core_crypto_check`'s `*status` when Windows runs CNG in FIPS mode.
pub const CORE_CRYPTO_FIPS_MODE: u8 = 1;
/// Bit set when this build's backend is a validated module (the `fips` build).
pub const CORE_CRYPTO_VALIDATED: u8 = 2;

/// Startup self-check of this build's crypto backend: known-answer tests for
/// SHA-256 (FIPS 180-2 "abc") and AES-128-GCM (GCM spec test case 2). Writes
/// `CORE_CRYPTO_*` bits to `*status`. Returns `CORE_ERR_CRYPTO` if an answer is
/// wrong or the backend fails; the app must not start then.
///
/// # Safety
/// `status` writable.
#[no_mangle]
pub unsafe extern "C" fn core_crypto_check(status: *mut u8) -> i32 {
    guard(|| {
        if status.is_null() {
            return Err(FfiError::new(CORE_ERR_NULL_ARG, "status is null"));
        }
        *status = 0;
        *status = crypto_check()?;
        Ok(())
    })
}

fn crypto_check() -> Result<u8, FfiError> {
    let p = cloche_primitives::backend();
    let fail =
        |what: &str| FfiError::new(CORE_ERR_CRYPTO, format!("crypto self-check failed: {what}"));
    cloche_primitives::self_check(p).map_err(fail)?;
    let mut status = 0;
    if p.validated() {
        status |= CORE_CRYPTO_VALIDATED;
        #[cfg(all(feature = "fips", windows))]
        if cloche_crypto::fips_mode_enabled().map_err(|_| fail("FIPS mode unreadable"))? {
            status |= CORE_CRYPTO_FIPS_MODE;
        }
    }
    Ok(status)
}

// ---------------------------------------------------------------- live captions
//
// Free in every build and every edition. Words live in memory only (see cloche-captions) and are
// wiped when captions turn off, when the call ends or changes, and when the context goes.

mod captions {
    use super::*;
    use cloche_captions::{Recognizer, Silent, Worker};
    use zeroize::Zeroize;

    /// The slot that holds your own words, from your mic or the platform recogniser.
    pub(super) use cloche_captions::OWN_SLOT;
    /// The language the room is captioned in. Moonshine's models are English only, so for now
    /// this is fixed; translation goes from here to the listener's language.
    pub(super) const ROOM_LANGUAGE: &str = "en";
    /// Half a second at 48 kHz: one take of a slot's waiting sound.
    const TAKE: usize = 24_000;

    /// The room's word on meeting notes, as the engine last reported it (`RoomEvent::Notes`).
    /// Off until a room says otherwise.
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub(super) struct RoomNotes {
        pub(super) paid: bool,
        pub(super) on: bool,
        /// Off only until the host's word in a new epoch: what was kept is held, not wiped.
        pub(super) lapsed: bool,
    }

    /// Captions while they're on, and the room's word on notes. The room's thread hands each new
    /// word over and it applies at once, so the shell can't keep a line the room doesn't allow.
    /// Where both locks are taken, `room` goes first. A poisoned lock is taken all the same, so
    /// an off always lands.
    #[derive(Default)]
    pub(super) struct Live {
        room: Mutex<RoomNotes>,
        pub(super) running: Mutex<Option<Captions>>,
    }

    fn take<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
        m.lock().unwrap_or_else(|e| e.into_inner())
    }

    impl Live {
        /// The engine's new word on notes, applied to running captions at once.
        #[cfg_attr(not(feature = "standard"), allow(dead_code))]
        pub(super) fn heard(&self, word: RoomNotes) {
            let mut room = take(&self.room);
            *room = word;
            if let Some(c) = take(&self.running).as_mut() {
                c.apply(word);
            }
        }

        /// Out of the room: the word goes back to off. What the call kept moves aside first, for
        /// `core_notes_finish`, so this doesn't wipe it.
        #[cfg_attr(not(feature = "standard"), allow(dead_code))]
        pub(super) fn room_over(&self) {
            let mut room = take(&self.room);
            *room = RoomNotes::default();
            if let Some(c) = take(&self.running).as_mut() {
                c.room_over();
            }
        }

        /// This person's part: an administrator turned notes off, and whether they want them.
        /// The room's part stays the engine's. Needs captions on.
        pub(super) fn set_mine(&self, org_off: bool, wanted: bool) -> Result<(), FfiError> {
            let room = take(&self.room);
            let mut running = take(&self.running);
            let c = running
                .as_mut()
                .ok_or_else(|| FfiError::new(CORE_ERR_STATE, "captions are off"))?;
            c.notes.org_off = org_off;
            c.notes.wanted = wanted;
            c.apply(*room);
            Ok(())
        }
    }

    pub(super) struct Captions {
        pub(super) worker: Worker<Box<dyn Recognizer>>,
        /// The call whose sound is turned on for captions; 0 for none yet.
        pub(super) call: usize,
        pub(super) room: bool,
        /// The app wants your own voice captioned too, in this call and the next.
        own: bool,
        /// Your own voice was coming in at the last pump, so its line may still be open.
        own_open: bool,
        buf: Vec<i16>,
        /// Whether this device makes meeting notes, as the app last said.
        pub(super) notes: cloche_notes::Switch,
        /// The last call's kept lines, waiting for `core_notes_finish`. Memory only; replaced
        /// when the next call ends and wiped when captions turn off.
        pub(super) ended: Option<cloche_captions::Kept>,
    }

    impl Captions {
        pub(super) fn start(runtime: &str, model_dir: &str) -> Result<Self, FfiError> {
            let (recognizer, room): (Box<dyn Recognizer>, bool) = if model_dir.is_empty() {
                (Box::new(Silent), false)
            } else {
                let m = cloche_captions::moonshine::Moonshine::load(
                    std::path::Path::new(runtime),
                    std::path::Path::new(model_dir),
                )
                .map_err(|e| FfiError::new(CORE_ERR_UNSUPPORTED, e.to_string()))?;
                (Box::new(m), true)
            };
            Ok(Self::with(recognizer, room))
        }

        pub(super) fn with(recognizer: Box<dyn Recognizer>, room: bool) -> Self {
            Self {
                worker: Worker::start(recognizer),
                call: 0,
                room,
                own: false,
                own_open: false,
                buf: vec![0; TAKE],
                notes: cloche_notes::Switch::default(),
                ended: None,
            }
        }

        /// Follows the running call: turns its caption sound on once, and wipes every caption
        /// when the call ends or a new one starts.
        pub(super) fn follow(&mut self, room: &room::Shared) -> Result<usize, FfiError> {
            let now = media::call_id(room)?;
            if now != self.call {
                if self.call != 0 {
                    self.call_ended();
                }
                if now != 0 && self.room {
                    media::set_captions(room, true)?;
                    media::set_own_voice(room, self.own)?;
                }
                self.call = now;
            }
            Ok(now)
        }

        /// Your own voice captioned too, or not. The sound stops here at once; the next pump
        /// settles the line it was in.
        pub(super) fn set_own_voice(
            &mut self,
            room: &room::Shared,
            on: bool,
        ) -> Result<(), FfiError> {
            self.own = on;
            if self.room {
                media::set_own_voice(room, on)?;
            }
            Ok(())
        }

        /// The call is over: what notes kept moves aside for `core_notes_finish`, and every
        /// caption is wiped.
        pub(super) fn call_ended(&mut self) {
            self.own_open = false;
            self.worker.sync();
            let kept = self.worker.with(|c| c.take_kept());
            self.ended = (!kept.lines.is_empty()).then_some(kept);
            self.worker.clear();
        }

        /// Applies the room's word with this person's part: keeps the call's finished lines only
        /// while this device may make notes. A lapse holds what was kept until the host's word
        /// comes back; any other off wipes it, and the last call's waiting lines too.
        fn apply(&mut self, room: RoomNotes) {
            let switch = cloche_notes::Switch {
                room_paid: room.paid,
                host_on: room.on,
                ..self.notes
            };
            self.notes = switch;
            let on = switch.may_make_notes();
            let hold = !on
                && room.lapsed
                && cloche_notes::Switch {
                    host_on: true,
                    ..switch
                }
                .may_make_notes();
            self.worker.sync();
            self.worker.with(|c| {
                if hold {
                    c.pause_keep(true);
                } else {
                    c.set_keep(on);
                }
            });
            if !on && !hold {
                self.ended = None;
            }
        }

        /// Out of the room: the call's kept lines move aside for `core_notes_finish`, and
        /// nothing more is kept.
        #[cfg_attr(not(feature = "standard"), allow(dead_code))]
        fn room_over(&mut self) {
            if self.call != 0 {
                self.call_ended();
                self.call = 0;
            }
            self.notes = cloche_notes::Switch {
                room_paid: false,
                host_on: false,
                ..self.notes
            };
            self.worker.sync();
            self.worker.with(|c| c.set_keep(false));
        }

        /// Moves the slot's waiting sound to the recogniser. Returns samples moved.
        pub(super) fn pump(&mut self, room: &room::Shared, mid: &str) -> Result<usize, FfiError> {
            if self.follow(room)? == 0 || !self.room {
                return Ok(0);
            }
            if mid == OWN_SLOT {
                let was_open = std::mem::replace(&mut self.own_open, media::own_voice(room)?);
                if was_open && !self.own_open {
                    self.worker.end(OWN_SLOT);
                }
            }
            let mut total = 0;
            loop {
                let (n, rate) = media::take_audio(room, mid, &mut self.buf)?;
                if n > 0 && rate > 0 {
                    self.worker.push(mid, &self.buf[..n], rate, 1);
                }
                self.buf[..n].zeroize();
                total += n;
                if n < self.buf.len() {
                    return Ok(total);
                }
            }
        }
    }

    impl Drop for Captions {
        fn drop(&mut self) {
            self.buf.zeroize();
        }
    }
}

/// Turns live captions on. `runtime` is the path of the ONNX Runtime library and `model_dir` the
/// folder with Moonshine's `encoder_model.onnx`, `decoder_model.onnx` and `tokenizer.json`; an
/// empty `model_dir` captions only your own words (see `core_captions_own_words`). Captions the
/// running call's sound from now on, and any call that starts later. Free in every build.
/// Already on: restarts with the new model. Fails with `CORE_ERR_UNSUPPORTED` if the model
/// can't be loaded.
///
/// # Safety
/// `ctx` from `core_new`; `runtime` and `model_dir` valid C strings.
#[no_mangle]
pub unsafe extern "C" fn core_captions_start(
    ctx: *mut c_void,
    runtime: *const c_char,
    model_dir: *const c_char,
) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        let runtime = str_arg(runtime, "runtime")?;
        let model_dir = str_arg(model_dir, "model_dir")?;
        let mut c = captions::Captions::start(runtime, model_dir)?;
        c.follow(&ctx.room)?;
        *lock(&ctx.room.captions.running)? = Some(c);
        Ok(())
    })
}

/// Turns live captions off and wipes every caption and every bit of waiting sound. Off already:
/// does nothing.
///
/// # Safety
/// `ctx` from `core_new`.
#[no_mangle]
pub unsafe extern "C" fn core_captions_stop(ctx: *mut c_void) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        let old = lock(&ctx.room.captions.running)?.take();
        if old.is_some() {
            media::set_captions(&ctx.room, false)?;
        }
        drop(old);
        Ok(())
    })
}

/// Captions your own voice too (`on` 1), or stops (0). Off at first, and off again after
/// `core_captions_stop`. While on, the call's mic, as the room hears it, waits under the slot
/// `me` for `core_captions_pump`, but only while the mic is on (`core_media_set_mic`): muting
/// stops it at once, and unmuting starts it again. Needs captions on, with a model.
///
/// # Safety
/// `ctx` from `core_new`.
#[no_mangle]
pub unsafe extern "C" fn core_captions_set_own_voice(ctx: *mut c_void, on: u8) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        let mut guard = lock(&ctx.room.captions.running)?;
        let c = guard
            .as_mut()
            .ok_or_else(|| FfiError::new(CORE_ERR_STATE, "captions are off"))?;
        c.set_own_voice(&ctx.room, on != 0)
    })
}

/// Moves the receive slot `mid`'s waiting sound, or your own (`me`), to the caption recogniser.
/// Call it for each every 100 ms or so while captions are on; it never blocks on recognition. Writes
/// how many samples moved to `*moved` (may be null). Also notices when the call ends or a new one
/// starts, and wipes the captions then.
///
/// # Safety
/// `ctx` from `core_new`; `mid` a valid C string; `moved` null or writable.
#[no_mangle]
pub unsafe extern "C" fn core_captions_pump(
    ctx: *mut c_void,
    mid: *const c_char,
    moved: *mut u32,
) -> i32 {
    guard(|| {
        if !moved.is_null() {
            *moved = 0;
        }
        let ctx = self::ctx(ctx)?;
        let mid = str_arg(mid, "mid")?;
        let mut guard = lock(&ctx.room.captions.running)?;
        let c = guard
            .as_mut()
            .ok_or_else(|| FfiError::new(CORE_ERR_STATE, "captions are off"))?;
        let n = c.pump(&ctx.room, mid)?;
        if !moved.is_null() {
            *moved = u32::try_from(n).unwrap_or(u32::MAX);
        }
        Ok(())
    })
}

/// Feeds sound to the caption recogniser directly: `len` interleaved 16-bit samples at `rate`
/// Hz with `channels` channels, captioned under `slot`. For your own words when the platform
/// recogniser isn't ready and the app reads the microphone itself.
///
/// # Safety
/// `ctx` from `core_new`; `slot` a valid C string; `pcm` readable for `len` samples.
#[no_mangle]
pub unsafe extern "C" fn core_captions_push_pcm(
    ctx: *mut c_void,
    slot: *const c_char,
    pcm: *const i16,
    len: usize,
    rate: u32,
    channels: u32,
) -> i32 {
    guard(|| {
        if pcm.is_null() && len > 0 {
            return Err(FfiError::new(CORE_ERR_NULL_ARG, "pcm is null"));
        }
        let ctx = self::ctx(ctx)?;
        let slot = str_arg(slot, "slot")?;
        let pcm = if len == 0 {
            &[][..]
        } else {
            std::slice::from_raw_parts(pcm, len)
        };
        let mut guard = lock(&ctx.room.captions.running)?;
        let c = guard
            .as_mut()
            .ok_or_else(|| FfiError::new(CORE_ERR_STATE, "captions are off"))?;
        c.worker.push(slot, pcm, rate, channels.max(1) as usize);
        Ok(())
    })
}

/// Your own words from the platform recogniser (on Windows, `Microsoft.Windows.AI.Speech`):
/// `is_final` 0 while you're still talking, 1 when the sentence is done.
///
/// # Safety
/// `ctx` from `core_new`; `text` a valid C string.
#[no_mangle]
pub unsafe extern "C" fn core_captions_own_words(
    ctx: *mut c_void,
    text: *const c_char,
    is_final: i32,
) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        let text = str_arg(text, "text")?;
        let guard = lock(&ctx.room.captions.running)?;
        let c = guard
            .as_ref()
            .ok_or_else(|| FfiError::new(CORE_ERR_STATE, "captions are off"))?;
        c.worker
            .platform_text(captions::OWN_SLOT, text, is_final != 0);
        Ok(())
    })
}

/// Ends the slot's open caption line now (they left, or the slot went quiet for good).
///
/// # Safety
/// `ctx` from `core_new`; `slot` a valid C string.
#[no_mangle]
pub unsafe extern "C" fn core_captions_end_slot(ctx: *mut c_void, slot: *const c_char) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        let slot = str_arg(slot, "slot")?;
        let guard = lock(&ctx.room.captions.running)?;
        if let Some(c) = guard.as_ref() {
            c.worker.end(slot);
        }
        Ok(())
    })
}

/// The captions' version: it changes whenever any line does, and when they're wiped. Poll it
/// and read the lines only when it moves. Written to `*version`; 0 while captions are off.
///
/// # Safety
/// `ctx` from `core_new`; `version` writable.
#[no_mangle]
pub unsafe extern "C" fn core_captions_version(ctx: *mut c_void, version: *mut u64) -> i32 {
    guard(|| {
        if version.is_null() {
            return Err(FfiError::new(CORE_ERR_NULL_ARG, "version is null"));
        }
        *version = 0;
        let ctx = self::ctx(ctx)?;
        if let Some(c) = lock(&ctx.room.captions.running)?.as_ref() {
            *version = c.worker.version();
        }
        Ok(())
    })
}

/// Translates finished lines from the room into `language` (a two- or three-letter code such as
/// `es`), with the Firefox Translations pair models under `models_root` (one folder per pair,
/// named like `en-es`, see cloche-captions' `translate` module). Pairs are chained through
/// English when there is no direct one. An empty `language`, or the room's own language, turns
/// translation off. Lines already shown lose their old translation. Translations are made on
/// this device, kept next to their line in memory and wiped with it. Free in every build.
/// Fails with `CORE_ERR_STATE` while captions are off and `CORE_ERR_UNSUPPORTED` when the
/// models for that language aren't on the device or can't be loaded (translation is then off).
///
/// # Safety
/// `ctx` from `core_new`; `language` and `models_root` valid C strings.
#[no_mangle]
pub unsafe extern "C" fn core_captions_set_language(
    ctx: *mut c_void,
    language: *const c_char,
    models_root: *const c_char,
) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        let language = str_arg(language, "language")?;
        let models_root = str_arg(models_root, "models_root")?;
        if lock(&ctx.room.captions.running)?.is_none() {
            return Err(FfiError::new(CORE_ERR_STATE, "captions are off"));
        }
        // Load outside the lock: a model takes a moment, and captions keep flowing meanwhile.
        let translator: Result<Option<Box<dyn cloche_captions::Translator>>, FfiError> =
            if language.is_empty() || language == captions::ROOM_LANGUAGE {
                Ok(None)
            } else {
                cloche_captions::translate::Bergamot::open(
                    std::path::Path::new(models_root),
                    captions::ROOM_LANGUAGE,
                    language,
                )
                .map(|b| b.map(|b| Box::new(b) as Box<dyn cloche_captions::Translator>))
                .map_err(|e| FfiError::new(CORE_ERR_UNSUPPORTED, e.to_string()))
            };
        let guard = lock(&ctx.room.captions.running)?;
        let c = guard
            .as_ref()
            .ok_or_else(|| FfiError::new(CORE_ERR_STATE, "captions are off"))?;
        match translator {
            Ok(t) => {
                c.worker.set_translator(t);
                Ok(())
            }
            Err(e) => {
                c.worker.set_translator(None);
                Err(e)
            }
        }
    })
}

// ---------------------------------------------------------------- meeting notes
//
// Part of the paid pass. Made only on this device, from the captions' finished lines held in
// memory, and only while the room is paid, the host has notes on, no organisation has turned them
// off and this person wants them. Shown once when the call ends, then wiped.

/// The small local model that writes the notes: Qwen3.5-4B (Apache-2.0) through llama.cpp, on
/// the CPU, in strict-JSON mode: held to the notes' JSON Schema while it decodes. `model_dir`
/// holds its one GGUF file. `runtime` isn't used by this runner. Tests use a stand-in.
fn notes_model(
    runtime: &str,
    model_dir: &str,
) -> Result<Box<dyn cloche_notes::Generator>, FfiError> {
    #[cfg(test)]
    if model_dir == "test:words" {
        return Ok(Box::new(tests::WordsModel));
    }
    let _ = runtime;
    cloche_notes::qwen::Qwen::open(std::path::Path::new(model_dir))
        .map(|q| Box::new(q) as Box<dyn cloche_notes::Generator>)
        .map_err(|e| FfiError::new(CORE_ERR_UNSUPPORTED, e.to_string()))
}

/// This person's part in whether this device makes meeting notes: `org_off` that an
/// administrator turned them off for the organisation, `wanted` that this person wants a summary.
/// Each is 0 or 1. The room's part (paid, and the host's switch) is the engine's own word, which
/// the shell can't change: notes are kept only when the room and this person both allow them.
/// Turning notes off wipes what was kept. Needs captions on.
///
/// # Safety
/// `ctx` from `core_new`.
#[no_mangle]
pub unsafe extern "C" fn core_notes_set(ctx: *mut c_void, org_off: i32, wanted: i32) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        ctx.room.captions.set_mine(org_off != 0, wanted != 0)
    })
}

/// Host of a paid room: meeting notes on (nonzero) or off. The room hears it sealed in the
/// host's next state. The engine ignores it in a free room or from anyone but the host; the
/// room's `notes` event says how things stand.
///
/// # Safety
/// `ctx` from `core_new`.
#[no_mangle]
pub unsafe extern "C" fn core_set_room_notes(ctx: *mut c_void, on: i32) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        room_command(ctx, Command::Notes(on != 0)).map(drop)
    })
}

/// Host of a paid room: ask every device to keep the room off screen captures (nonzero), or stop
/// asking. The room hears it sealed in the host's next state. The engine ignores it in a free
/// room or from anyone but the host; the room's `captureDeterrence` event says how it stands.
///
/// # Safety
/// `ctx` from `core_new`.
#[no_mangle]
pub unsafe extern "C" fn core_set_capture_deterrence(ctx: *mut c_void, on: i32) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        room_command(ctx, Command::CaptureDeterrence(on != 0)).map(drop)
    })
}

/// Host: file sharing on (nonzero) or off. It starts off, in every room, and each app keeps it off
/// until the host's says otherwise. The room's `fileRoom` event says how it stands, and whether
/// this member may set it. A FIPS build has no file sharing.
///
/// # Safety
/// `ctx` from `core_new`.
#[no_mangle]
pub unsafe extern "C" fn core_set_file_share(ctx: *mut c_void, on: i32) -> i32 {
    guard(|| {
        let ctx = self::ctx(ctx)?;
        room_command(ctx, Command::FileShare(on != 0)).map(drop)
    })
}

/// Offers files to the room, or to the member `to` alone (null for the room). `files` is a JSON
/// list of `{"name":"…","size":123,"mime":"…"}`; `*out_ids` gets a JSON list of their ids, in
/// order. Free it with `core_string_free`. What happens to them comes as the room's `file…`
/// events, `fileNotOffered` first when they can't go. The engine reads no file: it asks for the
/// bytes with `fileNeed`.
///
/// # Safety
/// `ctx` from `core_new`; `to` null or a valid C string; `files` a valid C string; `out_ids`
/// writable.
#[no_mangle]
pub unsafe extern "C" fn core_file_offer(
    ctx: *mut c_void,
    to: *const c_char,
    files: *const c_char,
    out_ids: *mut *mut c_char,
) -> i32 {
    guard(|| {
        if out_ids.is_null() {
            return Err(FfiError::new(CORE_ERR_NULL_ARG, "out_ids is null"));
        }
        *out_ids = ptr::null_mut();
        let ctx = self::ctx(ctx)?;
        let to = opt_str(to, "to")?;
        let files = str_arg(files, "files")?;
        let ids = with_door(ctx, |door| room::offer_files(door, to, files))?;
        *out_ids = CString::new(ids)
            .map_err(|_| FfiError::new(CORE_ERR_STATE, "the ids held a NUL"))?
            .into_raw();
        Ok(())
    })
}

/// Says yes (nonzero) or no to the offer `id`. Have the place it is written to ready first.
///
/// # Safety
/// `ctx` from `core_new`; `id` a valid C string.
#[no_mangle]
pub unsafe extern "C" fn core_file_answer(ctx: *mut c_void, id: *const c_char, yes: i32) -> i32 {
    guard(|| file_command(ctx, id, FileCommand::Answer(yes != 0)))
}

/// Ends the transfer `id`, on either side. A sender ends it for everyone.
///
/// # Safety
/// `ctx` from `core_new`; `id` a valid C string.
#[no_mangle]
pub unsafe extern "C" fn core_file_cancel(ctx: *mut c_void, id: *const c_char) -> i32 {
    guard(|| file_command(ctx, id, FileCommand::Cancel))
}

/// The bytes a `fileNeed` asked for, at `at`. They are copied, and the copy is wiped once sealed.
/// Null `bytes`: the file could not be read, or changed on disk, and the transfer ends.
///
/// # Safety
/// `ctx` from `core_new`; `id` a valid C string; `bytes` null or `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn core_file_push(
    ctx: *mut c_void,
    id: *const c_char,
    at: u32,
    bytes: *const u8,
    len: usize,
) -> i32 {
    guard(|| {
        let what = if bytes.is_null() {
            FileCommand::Fail
        } else if len > rustwinui_engine::files::CHUNK_BYTES {
            return Err(FfiError::new(CORE_ERR_REFUSED, "more than a chunk"));
        } else {
            let bytes = Zeroizing::new(std::slice::from_raw_parts(bytes, len).to_vec());
            FileCommand::Push { at, bytes }
        };
        file_command(ctx, id, what)
    })
}

/// Every byte of `id` before `upto` is written: the sender waits for this. `ok` 0: it could not be
/// written, and the transfer ends.
///
/// # Safety
/// `ctx` from `core_new`; `id` a valid C string.
#[no_mangle]
pub unsafe extern "C" fn core_file_wrote(
    ctx: *mut c_void,
    id: *const c_char,
    upto: u32,
    ok: i32,
) -> i32 {
    guard(|| {
        let what = if ok == 0 {
            FileCommand::Fail
        } else {
            FileCommand::Wrote(upto)
        };
        file_command(ctx, id, what)
    })
}

unsafe fn file_command(
    ctx: *mut c_void,
    id: *const c_char,
    what: FileCommand,
) -> Result<(), FfiError> {
    let ctx = self::ctx(ctx)?;
    let fid = str_arg(id, "id")?.to_owned();
    room_command(ctx, Command::File { fid, what }).map(drop)
}

/// Writes the notes on the call that just ended, once, then wipes the words they were made from,
/// whether or not this succeeds. `names` is a JSON object from slots to the names shown
/// (`{"r0a":"Ana"}`), `you` this person's own name, `runtime` and `model_dir` where the notes
/// model is. `*out` gets
/// `{"notes":{"points":["…"],"tasks":[{"who":"…","task":"…","quote":"…","quote_found":true}]},"partial":false}`,
/// or `{"notes":null}` when nothing was said. `points` are what was discussed and decided;
/// each task has who will do it and the words where it was said, and `quote_found` is false when
/// those words aren't in the transcript word for word (the task is kept all the same). Exact
/// duplicates are already removed. `partial` means part of the call isn't covered. Free with `core_string_free` and keep
/// nothing. Call it before `core_captions_stop`, which wipes waiting notes. Fails with
/// `CORE_ERR_STATE` when there are no notes waiting (not on, already taken,
/// or the call hasn't ended) and `CORE_ERR_UNSUPPORTED` when the model can't run.
///
/// # Safety
/// `ctx` from `core_new`; `names`, `you`, `runtime` and `model_dir` valid C strings; `out`
/// writable.
#[no_mangle]
pub unsafe extern "C" fn core_notes_finish(
    ctx: *mut c_void,
    names: *const c_char,
    you: *const c_char,
    runtime: *const c_char,
    model_dir: *const c_char,
    out: *mut *mut c_char,
) -> i32 {
    guard(|| {
        if out.is_null() {
            return Err(FfiError::new(CORE_ERR_NULL_ARG, "out is null"));
        }
        *out = ptr::null_mut();
        let ctx = self::ctx(ctx)?;
        let names = str_arg(names, "names")?;
        let you = str_arg(you, "you")?;
        let runtime = str_arg(runtime, "runtime")?;
        let model_dir = str_arg(model_dir, "model_dir")?;
        let kept = {
            let mut guard = lock(&ctx.room.captions.running)?;
            let c = guard
                .as_mut()
                .ok_or_else(|| FfiError::new(CORE_ERR_STATE, "captions are off"))?;
            // The call may have ended since the last pump noticed.
            if c.ended.is_none() {
                c.follow(&ctx.room)?;
            }
            c.ended
                .take()
                .ok_or_else(|| FfiError::new(CORE_ERR_STATE, "no notes are waiting"))?
        };
        // From here the words are this call's alone: they're wiped when it returns.
        let names: std::collections::HashMap<String, String> =
            serde_json::from_str(names).unwrap_or_default();
        let transcript = cloche_notes::Transcript::build(kept, &names, you);
        let model = notes_model(runtime, model_dir)?;
        let mut once = cloche_notes::Once::new(
            cloche_notes::Summarizer::new(model)
                .summarize(&transcript)
                .map_err(|e| FfiError::new(CORE_ERR_UNSUPPORTED, e.to_string()))?,
        );
        drop(transcript);
        let json = zeroize::Zeroizing::new(match once.take() {
            Some(n) => {
                let body = n.to_json();
                format!(r#"{{"notes":{},"partial":{}}}"#, body.as_str(), n.partial)
            }
            None => serde_json::json!({ "notes": null }).to_string(),
        });
        *out = CString::new(json.as_bytes())
            .map_err(|_| FfiError::new(CORE_ERR_STATE, "notes held a NUL"))?
            .into_raw();
        Ok(())
    })
}

/// Writes the caption lines whose `seq` is at least `from` to `*out` as JSON:
/// `{"version":n,"lines":[{"seq":1,"slot":"r0a","text":"…","final":true},…]}`, oldest first.
/// A final line from the room carries `"translated":"…"` too while translation is on.
/// Pass 0 for every line (the log is capped at 300 lines). A line that ended blank is gone from
/// the list, so read from 0 to see removals. Slots are receive slots (`r0a`, …) or `me`; the app
/// maps them to names. Free with `core_string_free`, and drop the text when the view closes.
///
/// # Safety
/// `ctx` from `core_new`; `out` writable.
#[no_mangle]
pub unsafe extern "C" fn core_captions_lines(
    ctx: *mut c_void,
    from: u64,
    out: *mut *mut c_char,
) -> i32 {
    guard(|| {
        if out.is_null() {
            return Err(FfiError::new(CORE_ERR_NULL_ARG, "out is null"));
        }
        *out = ptr::null_mut();
        let ctx = self::ctx(ctx)?;
        let guard = lock(&ctx.room.captions.running)?;
        let c = guard
            .as_ref()
            .ok_or_else(|| FfiError::new(CORE_ERR_STATE, "captions are off"))?;
        let json = c.worker.json_since(from);
        *out = CString::new(json.as_bytes())
            .map_err(|_| FfiError::new(CORE_ERR_STATE, "caption text held a NUL"))?
            .into_raw();
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn qr_codes_take_printable_ascii() {
        let link = "https://getcloche.app/r/abcDEF123#v1.AAAA.BBBB";
        let m = super::qr_modules(link).ok().unwrap();
        let side = (m.len() as f64).sqrt() as usize;
        assert_eq!(side * side, m.len());
        assert!(side >= 21 && (side - 17).is_multiple_of(4));
        // The finder pattern's corner is dark, and the code is deterministic.
        assert_eq!(m[0], 1);
        assert_eq!(super::qr_modules(link).ok().unwrap(), m);
        assert!(super::qr_modules("").is_err());
        assert!(super::qr_modules("has space").is_err());
        assert!(super::qr_modules("caf\u{e9}").is_err());
    }

    use super::*;
    use std::sync::atomic::AtomicU64;

    fn captions_json(c: *mut c_void) -> String {
        unsafe {
            let mut out = ptr::null_mut();
            assert_eq!(core_captions_lines(c, 0, &mut out), CORE_OK);
            let json = CStr::from_ptr(out).to_str().unwrap().to_owned();
            core_string_free(out);
            json
        }
    }

    #[test]
    fn captions_own_words_then_off_wipes_them() {
        unsafe {
            let c = core_new();
            let empty = CString::new("").unwrap();
            assert_eq!(
                core_captions_start(c, empty.as_ptr(), empty.as_ptr()),
                CORE_OK
            );
            let mut v0 = 0;
            assert_eq!(core_captions_version(c, &mut v0), CORE_OK);
            let partial = CString::new("good morn").unwrap();
            let done = CString::new("good morning, everyone").unwrap();
            assert_eq!(core_captions_own_words(c, partial.as_ptr(), 0), CORE_OK);
            assert_eq!(core_captions_own_words(c, done.as_ptr(), 1), CORE_OK);
            // The worker handles messages in order; wait for it.
            let mut json = String::new();
            for _ in 0..200 {
                json = captions_json(c);
                if json.contains("everyone") {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(json.contains("\"slot\":\"me\""), "{json}");
            assert!(
                json.contains("\"text\":\"good morning, everyone\""),
                "{json}"
            );
            assert!(json.contains("\"final\":true"));
            assert!(!json.contains("good morn\""));
            let mut v1 = 0;
            assert_eq!(core_captions_version(c, &mut v1), CORE_OK);
            assert!(v1 > v0);

            // No call: nothing to pump, and it says so without failing.
            let mid = CString::new("r0a").unwrap();
            let mut moved = 7;
            assert_eq!(core_captions_pump(c, mid.as_ptr(), &mut moved), CORE_OK);
            assert_eq!(moved, 0);

            assert_eq!(core_captions_stop(c), CORE_OK);
            let mut out = ptr::null_mut();
            assert_eq!(core_captions_lines(c, 0, &mut out), CORE_ERR_STATE);
            assert!(out.is_null());
            let mut v = 9;
            assert_eq!(core_captions_version(c, &mut v), CORE_OK);
            assert_eq!(v, 0);
            assert_eq!(core_captions_stop(c), CORE_OK);
            core_free(c);
        }
    }

    #[test]
    fn captions_need_to_be_on() {
        unsafe {
            let c = core_new();
            let text = CString::new("hi").unwrap();
            assert_eq!(core_captions_own_words(c, text.as_ptr(), 1), CORE_ERR_STATE);
            let mid = CString::new("r0a").unwrap();
            assert_eq!(
                core_captions_pump(c, mid.as_ptr(), ptr::null_mut()),
                CORE_ERR_STATE
            );
            let pcm = [0i16; 4];
            assert_eq!(
                core_captions_push_pcm(c, mid.as_ptr(), pcm.as_ptr(), 4, 48_000, 1),
                CORE_ERR_STATE
            );
            core_free(c);
        }
    }

    #[test]
    fn captions_report_a_missing_model() {
        unsafe {
            let c = core_new();
            let lib = CString::new("/nowhere/onnxruntime.so").unwrap();
            let dir = CString::new("/nowhere/moonshine").unwrap();
            assert_eq!(
                core_captions_start(c, lib.as_ptr(), dir.as_ptr()),
                CORE_ERR_UNSUPPORTED
            );
            let mut out = ptr::null_mut();
            assert_eq!(core_captions_lines(c, 0, &mut out), CORE_ERR_STATE);
            core_free(c);
        }
    }

    #[test]
    fn captions_language_needs_captions_and_models() {
        unsafe {
            let c = core_new();
            let es = CString::new("es").unwrap();
            let en = CString::new("en").unwrap();
            let bad = CString::new("../es").unwrap();
            let none = CString::new("").unwrap();
            let root = CString::new("/nowhere/translation").unwrap();
            assert_eq!(
                core_captions_set_language(c, es.as_ptr(), root.as_ptr()),
                CORE_ERR_STATE
            );
            assert_eq!(
                core_captions_start(c, none.as_ptr(), none.as_ptr()),
                CORE_OK
            );
            assert_eq!(
                core_captions_set_language(c, es.as_ptr(), root.as_ptr()),
                CORE_ERR_UNSUPPORTED
            );
            assert_eq!(
                core_captions_set_language(c, bad.as_ptr(), root.as_ptr()),
                CORE_ERR_UNSUPPORTED
            );
            // Off, or the room's own language: nothing to load.
            assert_eq!(
                core_captions_set_language(c, none.as_ptr(), root.as_ptr()),
                CORE_OK
            );
            assert_eq!(
                core_captions_set_language(c, en.as_ptr(), root.as_ptr()),
                CORE_OK
            );
            assert_eq!(core_captions_stop(c), CORE_OK);
            core_free(c);
        }
    }

    /// Stand-in notes model: a token per word, and it answers in the notes' JSON with how many
    /// lines it read.
    pub(super) struct WordsModel;

    impl cloche_notes::Generator for WordsModel {
        fn context_tokens(&self) -> usize {
            8192
        }
        fn count_tokens(&self, text: &str) -> usize {
            text.split_whitespace().count()
        }
        fn generate_json(
            &mut self,
            prompt: &str,
            schema: &str,
            _max_new: usize,
        ) -> Result<String, cloche_notes::Error> {
            assert_eq!(schema, cloche_notes::summary::NOTES_SCHEMA);
            let said = prompt
                .lines()
                .filter(|l| l.starts_with("Ana: ") || l.starts_with("Pat: "))
                .count();
            Ok(format!(
                r#"{{"points":["{said} lines; Ana {}"],"tasks":[{{"who":"Pat","task":"write it up","quote":"I'll write it up"}},{{"who":"Pat","task":"write it up","quote":"I'll write it up"}}]}}"#,
                prompt.contains("Ana: we ship friday")
            ))
        }
    }

    fn notes_finish(c: *mut c_void, model: &str) -> (i32, String) {
        let names = CString::new(r#"{"r0a":"Ana"}"#).unwrap();
        let you = CString::new("Pat").unwrap();
        let rt = CString::new("").unwrap();
        let dir = CString::new(model).unwrap();
        let mut out = ptr::null_mut();
        unsafe {
            let rc = core_notes_finish(
                c,
                names.as_ptr(),
                you.as_ptr(),
                rt.as_ptr(),
                dir.as_ptr(),
                &mut out,
            );
            let s = if out.is_null() {
                String::new()
            } else {
                let s = CStr::from_ptr(out).to_string_lossy().into_owned();
                core_string_free(out);
                s
            };
            (rc, s)
        }
    }

    /// Says a line from the room and one of your own, and ends the call, the way pump would.
    fn say_and_end(c: *mut c_void) {
        say(c, "r0a", "we ship friday");
        say(c, captions::OWN_SLOT, "I'll write it up");
        let ctx = unsafe { &*(c as *mut CoreCtx) };
        ctx.room
            .captions
            .running
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .call_ended();
    }

    /// One finished line in the call, from `slot`.
    fn say(c: *mut c_void, slot: &str, text: &str) {
        let ctx = unsafe { &*(c as *mut CoreCtx) };
        let guard = ctx.room.captions.running.lock().unwrap();
        guard
            .as_ref()
            .unwrap()
            .worker
            .platform_text(slot, text, true);
    }

    /// The room's word on notes, as the engine would hand it over.
    fn room_says(c: *mut c_void, paid: bool, on: bool, lapsed: bool) {
        let ctx = unsafe { &*(c as *mut CoreCtx) };
        ctx.room
            .captions
            .heard(captions::RoomNotes { paid, on, lapsed });
    }

    #[test]
    fn notes_are_made_only_when_every_part_allows_and_shown_once() {
        unsafe {
            let c = core_new();
            let none = CString::new("").unwrap();
            assert_eq!(core_notes_set(c, 0, 1), CORE_ERR_STATE, "captions are off");
            assert_eq!(
                core_captions_start(c, none.as_ptr(), none.as_ptr()),
                CORE_OK
            );

            // A free room: nothing kept, nothing to finish.
            assert_eq!(core_notes_set(c, 0, 1), CORE_OK);
            say_and_end(c);
            assert_eq!(notes_finish(c, "test:words").0, CORE_ERR_STATE);

            // The organisation turned notes off.
            room_says(c, true, true, false);
            assert_eq!(core_notes_set(c, 1, 1), CORE_OK);
            say_and_end(c);
            assert_eq!(notes_finish(c, "test:words").0, CORE_ERR_STATE);

            // Paid room, host on, wanted: notes once.
            assert_eq!(core_notes_set(c, 0, 1), CORE_OK);
            say_and_end(c);
            let (rc, json) = notes_finish(c, "test:words");
            assert_eq!(rc, CORE_OK);
            assert!(json.contains(r#""points":["2 lines; Ana true"]"#), "{json}");
            assert_eq!(json.matches(r#""task":"write it up""#).count(), 1, "{json}");
            assert!(json.contains(r#""quote_found":true"#), "{json}");
            assert!(json.contains(r#""partial":false"#), "{json}");
            assert_eq!(
                notes_finish(c, "test:words").0,
                CORE_ERR_STATE,
                "shown once"
            );

            // The host turns notes off: what was kept goes.
            say_and_end(c);
            room_says(c, true, false, false);
            assert_eq!(notes_finish(c, "test:words").0, CORE_ERR_STATE);

            // No model installed: refused, and the words are gone all the same.
            room_says(c, true, true, false);
            say_and_end(c);
            assert_eq!(notes_finish(c, "/nowhere/qwen").0, CORE_ERR_UNSUPPORTED);
            assert_eq!(notes_finish(c, "test:words").0, CORE_ERR_STATE);

            // Captions off wipes waiting notes too.
            say_and_end(c);
            assert_eq!(core_captions_stop(c), CORE_OK);
            assert_eq!(
                core_captions_start(c, none.as_ptr(), none.as_ptr()),
                CORE_OK
            );
            assert_eq!(notes_finish(c, "test:words").0, CORE_ERR_STATE);
            core_free(c);
        }
    }

    #[test]
    fn the_shell_cannot_keep_lines_the_room_does_not_allow() {
        unsafe {
            let c = core_new();
            let none = CString::new("").unwrap();
            assert_eq!(
                core_captions_start(c, none.as_ptr(), none.as_ptr()),
                CORE_OK
            );
            // The shell says yes to everything it still can; the engine says unpaid.
            assert_eq!(core_notes_set(c, 0, 1), CORE_OK);
            room_says(c, false, false, false);
            say_and_end(c);
            assert_eq!(notes_finish(c, "test:words").0, CORE_ERR_STATE, "unpaid");
            // Paid, but the host's switch is off.
            room_says(c, true, false, false);
            assert_eq!(core_notes_set(c, 0, 1), CORE_OK);
            say_and_end(c);
            assert_eq!(notes_finish(c, "test:words").0, CORE_ERR_STATE, "host off");
            // A word that says on without paid is still no.
            room_says(c, false, true, false);
            say_and_end(c);
            assert_eq!(
                notes_finish(c, "test:words").0,
                CORE_ERR_STATE,
                "on, unpaid"
            );
            // The host turns them off mid-call: keeping stops there, and what was kept goes.
            room_says(c, true, true, false);
            say(c, "r0a", "before");
            room_says(c, true, false, false);
            say_and_end(c);
            assert_eq!(
                notes_finish(c, "test:words").0,
                CORE_ERR_STATE,
                "off mid-call"
            );
            core_free(c);
        }
    }

    #[test]
    fn a_lapse_holds_what_was_kept_and_leaving_the_room_keeps_it_for_the_notes() {
        unsafe {
            let c = core_new();
            let none = CString::new("").unwrap();
            assert_eq!(
                core_captions_start(c, none.as_ptr(), none.as_ptr()),
                CORE_OK
            );
            room_says(c, true, true, false);
            assert_eq!(core_notes_set(c, 0, 1), CORE_OK);
            say(c, "r0a", "kept before the commit");
            // Someone joined: the epoch moved, and the host hasn't said it again yet.
            room_says(c, true, false, true);
            say(c, "r0a", "said in the gap");
            room_says(c, true, true, false);
            say_and_end(c);
            let (rc, json) = notes_finish(c, "test:words");
            assert_eq!(rc, CORE_OK);
            assert!(json.contains(r#""3 lines; Ana true""#), "{json}");

            // A lapse that turns into the host's off wipes what it held.
            say(c, "r0a", "held");
            room_says(c, true, false, true);
            room_says(c, true, false, false);
            say_and_end(c);
            assert_eq!(notes_finish(c, "test:words").0, CORE_ERR_STATE);

            // A lapse doesn't hold for a person who didn't want notes.
            room_says(c, true, true, false);
            assert_eq!(core_notes_set(c, 0, 0), CORE_OK);
            room_says(c, true, false, true);
            say_and_end(c);
            assert_eq!(notes_finish(c, "test:words").0, CORE_ERR_STATE);

            // Out of the room: the word goes off, but the call's lines still wait for the notes.
            room_says(c, true, true, false);
            assert_eq!(core_notes_set(c, 0, 1), CORE_OK);
            say_and_end(c);
            let ctx = &*(c as *mut CoreCtx);
            ctx.room.captions.room_over();
            assert_eq!(notes_finish(c, "test:words").0, CORE_OK);
            // And nothing is kept after it.
            say_and_end(c);
            assert_eq!(notes_finish(c, "test:words").0, CORE_ERR_STATE);
            core_free(c);
        }
    }

    /// Says that it heard something, whatever it was.
    #[cfg(calls)]
    struct Hears;

    #[cfg(calls)]
    impl cloche_captions::Recognizer for Hears {
        fn transcribe(&mut self, _pcm: &[f32]) -> Result<String, cloche_captions::Error> {
            Ok("words".into())
        }
    }

    /// Your own voice is captioned while the shell asks for it and the mic is on. Muting, or the
    /// shell asking no more, stops it at once and settles the line you were saying.
    #[cfg(calls)]
    #[test]
    fn your_own_voice_is_captioned_only_while_asked_for_with_the_mic_on() {
        unsafe {
            let c = core_new();
            assert_eq!(core_captions_set_own_voice(c, 1), CORE_ERR_STATE, "off");
            let ctx = &*(c as *mut CoreCtx);
            let door = std::sync::Arc::new(cloche_session::Door::new());
            *ctx.room.call.lock().unwrap() = Some(door.clone());
            let start = || {
                *ctx.room.captions.running.lock().unwrap() =
                    Some(captions::Captions::with(Box::new(Hears), true));
            };
            let me = CString::new(captions::OWN_SLOT).unwrap();
            let pump = || assert_eq!(core_captions_pump(c, me.as_ptr(), ptr::null_mut()), CORE_OK);
            let settle = || {
                let running = ctx.room.captions.running.lock().unwrap();
                running.as_ref().unwrap().worker.sync();
            };
            let speak = || {
                // A moment of quiet, then more than a second of voice: a live line, not yet done.
                let mut pcm = vec![0i16; 4_800];
                pcm.extend((0..20_000).map(|i| ((f64::from(i) * 0.09).sin() * 9_000.0) as i16));
                assert_eq!(
                    core_captions_push_pcm(c, me.as_ptr(), pcm.as_ptr(), pcm.len(), 16_000, 1),
                    CORE_OK
                );
                settle();
            };

            assert_eq!(core_media_set_mic(c, 1), CORE_OK);
            start();
            pump();
            assert!(!door.captions_own(), "nobody asked");

            let stops: [(&str, unsafe extern "C" fn(*mut c_void, u8) -> i32); 2] = [
                ("the mic", core_media_set_mic),
                ("your own voice", core_captions_set_own_voice),
            ];
            assert_eq!(core_captions_set_own_voice(c, 1), CORE_OK);
            for (i, (what, set)) in stops.into_iter().enumerate() {
                assert!(door.captions_own(), "before {what} goes off");
                pump();
                speak();
                let json = captions_json(c);
                assert!(json.contains("\"final\":false"), "still talking: {json}");
                assert_eq!(set(c, 0), CORE_OK);
                assert!(!door.captions_own(), "{what} off");
                pump();
                settle();
                let json = captions_json(c);
                assert!(!json.contains("\"final\":false"), "{what} off: {json}");
                assert_eq!(json.matches("\"slot\":\"me\"").count(), i + 1, "{json}");
                assert_eq!(set(c, 1), CORE_OK);
            }

            // Captions off, then on again: your voice waits until it's asked for once more.
            assert_eq!(core_captions_stop(c), CORE_OK);
            assert!(!door.captions_own(), "captions off");
            start();
            pump();
            assert!(!door.captions_own(), "a new start doesn't carry it over");

            // The next call goes on with what this one had, and the first one's words are gone.
            assert_eq!(core_captions_set_own_voice(c, 1), CORE_OK);
            speak();
            let next = std::sync::Arc::new(cloche_session::Door::new());
            next.set_devices(false, true);
            *ctx.room.call.lock().unwrap() = Some(next.clone());
            pump();
            settle();
            assert!(next.captions_own());
            assert!(!captions_json(c).contains("words"));
            core_free(c);
        }
    }

    #[test]
    fn captions_survive_freeing_the_context_while_on() {
        unsafe {
            let c = core_new();
            let empty = CString::new("").unwrap();
            assert_eq!(
                core_captions_start(c, empty.as_ptr(), empty.as_ptr()),
                CORE_OK
            );
            let mid = CString::new("r0a").unwrap();
            let pcm = vec![1000i16; 4800];
            assert_eq!(
                core_captions_push_pcm(c, mid.as_ptr(), pcm.as_ptr(), pcm.len(), 48_000, 1),
                CORE_OK
            );
            core_free(c);
        }
    }

    #[test]
    fn create_free_many_times() {
        for _ in 0..10_000 {
            let c = core_new();
            assert!(!c.is_null());
            unsafe { core_free(c) };
        }
    }

    #[test]
    fn greet_round_trip() {
        unsafe {
            let c = core_new();
            let name = CString::new("Ada").unwrap();
            let mut out = ptr::null_mut();
            assert_eq!(core_greet(c, name.as_ptr(), &mut out), CORE_OK);
            assert_eq!(
                CStr::from_ptr(out).to_str().unwrap(),
                "Hello, Ada, from Rust!"
            );
            core_string_free(out);
            core_free(c);
        }
    }

    #[test]
    fn null_args_give_errors_not_crashes() {
        unsafe {
            let mut out = ptr::null_mut();
            assert_eq!(
                core_greet(ptr::null_mut(), ptr::null(), &mut out),
                CORE_ERR_NULL_ARG
            );
            let msg = CStr::from_ptr(core_last_error()).to_str().unwrap();
            assert_eq!(msg, "ctx is null");
            let mut n = 0;
            assert_eq!(core_increment(ptr::null_mut(), &mut n), CORE_ERR_NULL_ARG);
        }
    }

    #[test]
    fn panics_are_caught() {
        assert_eq!(guard(|| panic!("boom")), CORE_ERR_PANIC);
    }

    extern "C" fn count_tick(data: *mut c_void, _n: u64) {
        let hits = unsafe { &*(data as *const AtomicU64) };
        hits.fetch_add(1, Ordering::SeqCst);
    }

    #[test]
    fn ticker_fires_then_stops() {
        let hits = AtomicU64::new(0);
        unsafe {
            let c = core_new();
            let data = &hits as *const AtomicU64 as *mut c_void;
            assert_eq!(core_ticker_start(c, 5, count_tick, data), CORE_OK);
            std::thread::sleep(Duration::from_millis(100));
            assert_eq!(core_ticker_stop(c), CORE_OK);
            let after_stop = hits.load(Ordering::SeqCst);
            assert!(after_stop > 0);
            std::thread::sleep(Duration::from_millis(30));
            assert_eq!(hits.load(Ordering::SeqCst), after_stop);
            core_free(c);
        }
    }

    #[test]
    fn invite_round_trip_and_errors() {
        unsafe {
            let c = core_new();
            let good = CString::new(
                "https://getcloche.app/AbCdEfGhIjKlMnOpQrStUv#v1.0123456789abcdefghij_-.ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopq.4A7W87FGG5KS0X6TS8Y0EAWNCKP",
            )
            .unwrap();
            let mut out = ptr::null_mut();
            assert_eq!(core_invite_room(c, &mut out), CORE_ERR_STATE);

            assert_eq!(core_invite_set(c, good.as_ptr()), CORE_OK);
            assert_eq!(core_invite_origin(c, &mut out), CORE_OK);
            assert_eq!(
                CStr::from_ptr(out).to_str().unwrap(),
                "https://getcloche.app"
            );
            core_string_free(out);
            assert_eq!(core_invite_room(c, &mut out), CORE_OK);
            assert_eq!(
                CStr::from_ptr(out).to_str().unwrap(),
                "AbCdEfGhIjKlMnOpQrStUv"
            );
            core_string_free(out);

            let bad =
                CString::new("https://getcloche.app/AbCdEfGhIjKlMnOpQrStUv#v1.short").unwrap();
            assert_eq!(core_invite_set(c, bad.as_ptr()), CORE_ERR_INVALID_INVITE);
            let msg = CStr::from_ptr(core_last_error()).to_str().unwrap();
            assert!(msg.contains("invite code"), "{msg}");
            // A failed set drops the earlier invite (fail closed).
            assert_eq!(core_invite_room(c, &mut out), CORE_ERR_STATE);

            assert_eq!(core_invite_set(c, good.as_ptr()), CORE_OK);
            assert_eq!(core_invite_clear(c), CORE_OK);
            assert_eq!(core_invite_room(c, &mut out), CORE_ERR_STATE);
            core_free(c);
        }
    }

    #[test]
    fn room_link_asks_for_the_password() {
        unsafe {
            let c = core_new();
            let mut out = ptr::null_mut();
            let pw = |text: &str| {
                let t = CString::new(text).unwrap();
                core_invite_password(c, t.as_ptr())
            };
            let last = || {
                CStr::from_ptr(core_last_error())
                    .to_str()
                    .unwrap()
                    .to_owned()
            };
            // Nothing to complete yet.
            assert_eq!(pw("4A7W87FGG5KS0X6TS8Y0EAWNCKP"), CORE_ERR_STATE);

            let room = CString::new("https://getcloche.app/AbCdEfGhIjKlMnOpQrStUv").unwrap();
            assert_eq!(core_invite_set(c, room.as_ptr()), CORE_ERR_NEEDS_PASSWORD);
            assert_eq!(last(), GATE_PROMPT);
            assert_eq!(core_invite_room(c, &mut out), CORE_ERR_STATE);

            // A mistyped key fails its check and the door stays open for another try.
            assert_eq!(pw("4A7W87FGG5KS0X6TS8Y0EAWNCKQ"), CORE_ERR_INVALID_INVITE);
            assert_eq!(last(), GATE_RETRY);
            // The room key alone is no invite.
            assert_eq!(pw("4A7W87FGG5KS0X6TS8Y0EAWNCKP"), CORE_ERR_INVALID_INVITE);
            assert!(last().contains("invite code"));
            // The whole invite code lets them in.
            assert_eq!(
                pw("#v1.0123456789abcdefghij_-.ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopq.00041061050R3GG28A1C60T3GF6"),
                CORE_OK
            );
            assert_eq!(core_invite_room(c, &mut out), CORE_OK);
            assert_eq!(
                CStr::from_ptr(out).to_str().unwrap(),
                "AbCdEfGhIjKlMnOpQrStUv"
            );
            core_string_free(out);

            // Turned down for its key: the key alone, retyped, keeps the invite code.
            assert_eq!(pw("4A7W87FGG5KS0X6TS8Y0EAWNCKP"), CORE_OK);
            {
                let held = lock(&super::ctx(c).ok().unwrap().invite).ok().unwrap();
                let held = held.as_ref().unwrap();
                assert_eq!(held.invite.invite_id(), "0123456789abcdefghij_-");
                assert!(held.link.ends_with(".4A7W87FGG5KS0X6TS8Y0EAWNCKP"));
            }

            // A full invite closes the door; clear forgets a waiting room link.
            assert_eq!(core_invite_set(c, room.as_ptr()), CORE_ERR_NEEDS_PASSWORD);
            assert_eq!(core_invite_clear(c), CORE_OK);
            assert_eq!(pw("4A7W87FGG5KS0X6TS8Y0EAWNCKP"), CORE_ERR_STATE);
            core_free(c);
        }
    }

    #[test]
    fn crypto_check_passes() {
        unsafe {
            let mut status = 0xffu8;
            assert_eq!(core_crypto_check(&mut status), CORE_OK);
            let validated = status & CORE_CRYPTO_VALIDATED != 0;
            assert_eq!(validated, cloche_primitives::backend().validated());
            assert!(
                validated || status & CORE_CRYPTO_FIPS_MODE == 0,
                "FIPS mode only on a validated backend"
            );
            assert_eq!(core_crypto_check(ptr::null_mut()), CORE_ERR_NULL_ARG);
        }
    }
}
