//! The guest's way into a room, end to end, for every native shell.
//!
//! [`Door::enter`] runs the whole path the e2e tests prove against a real
//! meet-signal (`rust/net/tests/admit_e2e.rs`): parse the invite, connect,
//! store a KeyPackage, knock, read the answer, check the Welcome with its
//! `admitAuth`, join the group, run the post-join checks, store a fresh
//! KeyPackage and announce `ready`. It blocks the calling thread and reports
//! each [`Step`]; [`Door::cancel`] from any thread ends it.
//!
//! In the room it follows the host's commits in the Delivery Service's order
//! (app.js `onMlsCommit`): a commit the Welcome already covers is skipped, a
//! gap ends the session, each commit passes the room policy before it merges,
//! and a host handover is the policy's handoff rule.
//!
//! [`Door::host`] opens a room instead and keeps it (`host.rs`): the invite
//! link, the knocks with their names, the host's answers, and the departures
//! it commits out of the group.
//!
//! With the `media` feature, [`Door::enter_call`] also joins the call through
//! the bridge (`call.rs`): each committed epoch's key goes into the media
//! authority, and each offer is answered. With a video sink it asks the bridge
//! for every other member's camera and names each frame by its member.
#![forbid(unsafe_code)]

mod call;
mod directives;
mod door;
pub mod files;
mod host;
mod room_talk;
pub mod seat_image;
mod speakers;
pub mod talk;

use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use cloche_mls::Applied;
pub use cloche_net::TokenRefusal;
use cloche_net::{
    create_room, upload_key_package, Bridge, NetError, Signal, DOOR_REFUSED, ROOM_FULL,
};
use rustwinui_engine::admission::Decision;
use rustwinui_engine::guest::{
    check_welcome, new_client_id, post_join_check, prepare_knock, read_outcome, KnockAnswer,
    ServerOutcome, WelcomeVerdict,
};
use rustwinui_engine::invite::{host_link_for, parse_invite, parse_room_link};
pub use rustwinui_engine::invite::{is_host_link, parse_host_link, HostLink, HostLinkText};
use rustwinui_engine::protocol::{
    b64, unb64_vec, Message, CODE_NEEDS_PAID_ROOM, TYPE_ANSWER, TYPE_BRIDGE_TOKEN, TYPE_CHAT,
    TYPE_CHAT_REFUSED, TYPE_DIRECT, TYPE_DIRECT_REFUSED, TYPE_DOOR_COUNT, TYPE_DOOR_NOTE,
    TYPE_FILE, TYPE_FILE_REFUSED, TYPE_HOST_DEPARTED, TYPE_HOST_DIRECTIVE, TYPE_INVITE_CREATED,
    TYPE_INVITE_LIST_RESP, TYPE_INVITE_REVOKED, TYPE_INVITE_ROTATED, TYPE_KNOCK,
    TYPE_KNOCK_WITHDRAWN, TYPE_LEAVE, TYPE_MEDIA_JOIN, TYPE_MEETING_ENDED, TYPE_MEMBER_JOINED,
    TYPE_MEMBER_LEFT, TYPE_MLS_COMMIT, TYPE_MLS_WELCOME, TYPE_OFFER, TYPE_OUTCOME, TYPE_PAGE,
    TYPE_PAGE_MAP, TYPE_PEEK, TYPE_READY, TYPE_RETURNED, TYPE_ROOM_RULES, TYPE_SEAT_IMAGE,
    TYPE_SEAT_IMAGE_REFUSED, TYPE_SHARE_START, TYPE_SHARE_STATE, TYPE_SHARE_STOP,
};

#[cfg(feature = "media")]
pub use call::MemberSink;
pub use call::{CallAudio, CallVideo, Screen};
use call::{Feeds, Heard, Joined};
pub use directives::RoomState;
use directives::{Applied as Directed, Directives};
pub use door::DoorCount;
use door::{GuestDoor, Showing};
use files::{FileAsk, FileId, NewFile, Rest};
pub use host::{Answer, InviteLink, InviteRow, Peephole, Waiting};
use host::{Answered, Host, HostAsk, Knocks};
use room_talk::{Io, Say, Talk};
pub use room_talk::{MyShare, OffBy, Person, Refusal, RoomEvent};
pub use rustwinui_engine::admission::{PeekSnapshot, MAX_PEEK_IMAGE};
pub use rustwinui_engine::protocol::Directive;
pub use rustwinui_engine::protocol::{RoomRules, Rule};
pub use seat_image::{ImageKind, SeatImage, Unfit};

/// How often a blocked wait looks at the cancel flag.
const POLL: Duration = Duration::from_millis(250);
/// How long the room listens for the shell's file bytes before it looks at
/// the line again.
const SHELL_WAIT: Duration = Duration::from_millis(10);
/// How long a host whose line dropped tries for its seat: the server may take
/// 50 s to notice the drop (`pingPeriod` and `pongWait`), then holds the seat
/// for 45 s (`hostGrace`).
const RECLAIM: Duration = Duration::from_secs(95);
/// Between two tries.
const RECLAIM_EVERY: Duration = Duration::from_secs(1);
/// A line back for less than this counts towards [`MAX_RECLAIMS`].
const STEADY: Duration = Duration::from_secs(30);
/// Drops in a row the host comes back from.
const MAX_RECLAIMS: u32 = 5;
/// meet-signal refuseHostHere: a host link while the host's line is up.
const HOST_HERE: &str = "host-here";
/// meet-signal closeMeetingEnded.
const MEETING_ENDED: &str = "meeting-ended";
/// How often the call's voice levels are read for the active speaker. The
/// web reads every 150 ms; the room loop wakes at least every [`POLL`].
const SPEAKER_TICK: Duration = Duration::from_millis(200);
/// Largest Welcome or commit accepted, as the e2e tests and the web client.
const MAX_MLS: usize = 1 << 20;
/// The server answers one bridge-token request a second; the margin covers
/// clock skew (app.js BRIDGE_TOKEN_SPACING_MS).
const BRIDGE_TOKEN_SPACING: Duration = Duration::from_millis(1100);
/// Bridge channels that fail to open, in a row, before asking stops.
const BRIDGE_MAX_FAILURES: u32 = 5;
/// Cameras asked of the bridge: one page plus the stage, as the web's
/// default page (app.js POOL_CAMERA_SOURCES).
const POOL_CAMERA_SOURCES: usize = 9;
const POOL_CAMERA_HEIGHT: u32 = 720;
/// Shares asked of the bridge, and their height (app.js POOL_SHARE_SOURCES,
/// POOL_SHARE_HEIGHT).
const POOL_SHARE_SOURCES: usize = 2;
const POOL_SHARE_HEIGHT: u32 = 1080;

/// What a room's meta says before the knock (the web's RoomGate).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Meta {
    /// The room is open, with its rules for cameras and mics, if any.
    Open(Option<RoomRules>),
    /// No such room: it ended, or never was.
    Missing,
    /// The server could not be reached, or answered oddly.
    Offline,
    /// The link is neither an invite nor a room link.
    BadLink,
}

/// Reads the meta of the room `link` names, an invite or a bare room link.
/// Blocks on the network.
pub fn room_meta(link: &str) -> Meta {
    let (origin, room) = match parse_invite(link) {
        Ok(invite) => (invite.origin().to_owned(), invite.room_id().to_owned()),
        Err(_) => match parse_room_link(link) {
            Ok(room) => room,
            Err(_) => return Meta::BadLink,
        },
    };
    match cloche_net::room_rules(&origin, &room) {
        Ok(rules) => Meta::Open(rules),
        Err(NetError::Http(404)) => Meta::Missing,
        Err(_) => Meta::Offline,
    }
}

/// Where the guest is on the way in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Reaching the server.
    Connecting,
    /// The knock is sent; waiting for the host.
    Knocking,
    /// Let in: joining the group.
    Joining,
    /// In the room.
    InRoom,
    /// A moderator sent this member back to the waiting room; it knocks
    /// again (app.js `guestReturnedToWaiting`), and the steps start over.
    Returned,
    /// The line dropped after the knock went out, in the room or at the
    /// door: the call ends and the guest knocks once more, as someone new
    /// (app.js `guestDropped`). The host lets them in again.
    Reknocking,
}

/// Automatic knocks after a dropped line, per visit (guest.ts
/// `MAX_AUTOMATIC_REKNOCKS`); the next drop ends the visit.
const MAX_REKNOCKS: u32 = 1;

/// How [`Door::enter`] ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// The guest left (cancel), before or after getting in.
    Left,
    /// The host answered, and the tag proves it.
    Host(Decision),
    /// The server ended the knock.
    Server(ServerOutcome),
    /// The link is not a Cloche invite.
    BadInvite,
    /// The Welcome joined a group that is not this room's, or whose host is no
    /// member. The group is discarded: to the guest this means "no host".
    Refused,
    /// The host removed the guest from the group.
    Removed,
    /// The guest lost the room's commit order (a gap, or a commit it could not
    /// process): this session cannot recover, so the guest must knock again.
    OutOfStep,
    /// The server closed the connection.
    Closed,
    /// The network or the server failed.
    Network,
    /// The device could not make the guest's keys.
    Local,
    /// The call could not start, its bridge connection failed, or its media
    /// key could not be installed or is spent.
    Media,
    /// The host ended the meeting for all.
    Ended,
    /// The server is in private beta, and opening a room needs a beta pass
    /// ([`Door::set_beta_pass`]) it did not get or no longer takes.
    PassRequired,
    /// The server opened no room for the host token ([`Door::set_host_token`]),
    /// and why. No free room opens in its place.
    HostToken(TokenRefusal),
}

/// Hears a door's steps and, once in the room, what happens there. Any
/// `FnMut(Step)` is a listener that ignores the room.
pub trait Listener {
    fn step(&mut self, step: Step);
    fn room(&mut self, _event: RoomEvent) {}
}

impl<F: FnMut(Step)> Listener for F {
    fn step(&mut self, step: Step) {
        self(step)
    }
}

/// The wall clock in ms, as a message's `ts`.
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Why [`Door::say`] sent nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotSent {
    /// Not in the room (yet, or any more).
    NotInRoom,
    /// Blank, or too long to seal.
    Size,
    /// The person it was for is not in the room.
    Gone,
}

const CAMERA: u8 = 1;
const MIC: u8 = 2;
/// Stepped out of the call's sound (`Door::set_away`).
const AWAY: u8 = 4;

/// What a co-host may direct (meet-signal directive.go `moderationAction`;
/// the knock answers go through [`Door::answer`]).
const CO_HOST_ACTIONS: &[&str] = &[
    "mute_participant",
    "mute_all",
    "kick_participant",
    "send_to_waiting",
    "disable_guest_share",
    "disable_guest_chat",
    "cover_all",
];

/// One guest's attempt to get into one room.
#[derive(Debug, Default)]
pub struct Door {
    cancelled: AtomicBool,
    opened: AtomicU64,
    /// In the room and ready: what the shell says goes out.
    talking: AtomicBool,
    /// What the shell asked to say, sealed by the room's thread.
    outbox: Mutex<Vec<Say>>,
    next_id: AtomicU64,
    /// The camera and mic as the shell last set them.
    devices: AtomicU8,
    /// The running call has no sound device: the mic stays off.
    no_sound: AtomicBool,
    /// The room's sound is silenced (`hear_room(false)`).
    deaf: AtomicBool,
    name: Mutex<String>,
    /// The seat tone this member says in the room (one of `talk::TONES`).
    tone: Mutex<Option<&'static str>>,
    /// The shell's last share request, not yet taken by the room's thread:
    /// a screen to share, or `None` to stop.
    share: Mutex<Option<Option<Screen>>>,
    /// Hosting a room: the host's asks go out.
    hosting: AtomicBool,
    /// A co-host while the host is seated: its moderation asks go out.
    moderating: AtomicBool,
    /// What the shell asked of the host, done by the room's thread.
    asks: Mutex<Vec<HostAsk>>,
    /// The return pass a moderator's send to the waiting room gave this
    /// member, for its next knock.
    returned: Mutex<Option<String>>,
    /// The beta pass a host opens rooms with, on a server in private beta.
    beta_pass: Mutex<Option<String>>,
    /// The blind ClocheToken a host opens a paid room with (Together).
    host_token: Mutex<Option<String>>,
    /// This member's seat picture, shown in paid rooms (Together).
    seat_image: Mutex<Option<SeatImage>>,
    /// The peephole shows status only (app.js `setPeepholePreview`).
    preview_off: AtomicBool,
    /// The shell's latest small JPEG of the camera, for the peephole.
    peek_image: Mutex<Option<Vec<u8>>>,
    /// A peek goes out at once: the preview was turned off or on.
    peek_now: AtomicBool,
    /// The mic and speaker the shell chose, by its device ids (empty: the
    /// system's default), and how many times it chose.
    audio_devices: Mutex<(String, String)>,
    audio_devices_set: AtomicU64,
    /// The mic's noise suppression as the shell last set it: 0 not set (the
    /// call keeps what it was made with), 1 off, 2 on.
    reduce_noise: AtomicU8,
    /// The call's latest voice levels: each heard member's, and this
    /// member's own mic.
    levels: Mutex<Vec<(String, f64)>>,
    mic_level: Mutex<Option<f64>>,
    /// The members' voices, and this member's own, while live captions are on.
    heard: Arc<Heard>,
    /// What the shell asked and brought about files, done by the room's
    /// thread, and the wake-up that says there is something.
    file_asks: Mutex<Vec<FileAsk>>,
    file_asked: Condvar,
}

/// The way into a room: a knock with an invite link, or a new room on a
/// server's origin.
#[derive(Clone, Copy)]
enum Way<'a> {
    Knock(&'a str),
    Host(&'a str),
    HostAgain(&'a HostLink),
}

impl Door {
    pub fn new() -> Self {
        Self::default()
    }

    /// Ends [`Door::enter`] at its next check, from any thread.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    /// Media frames opened so far in this room's call: other members heard.
    pub fn frames_opened(&self) -> u64 {
        self.opened.load(Ordering::SeqCst)
    }

    /// The beta pass [`Door::host`] opens its room with, or none. It goes to
    /// the server only with the request that opens the room.
    pub fn set_beta_pass(&self, pass: Option<String>) {
        *self.beta_pass.lock().unwrap_or_else(|e| e.into_inner()) = pass;
    }

    /// The host token [`Door::host`] opens a paid room with, or none for a
    /// free room. It goes to the server only with the request that opens the
    /// room, and is spent there: set a fresh one before each room.
    pub fn set_host_token(&self, token: Option<String>) {
        *self.host_token.lock().unwrap_or_else(|e| e.into_inner()) = token;
    }

    /// This member's seat picture, or `None` for none: a PNG, JPEG or GIF the
    /// shell has re-encoded, so no metadata goes with it. Checked against
    /// [`seat_image::check`]'s caps, as every member checks what it receives.
    /// Shown only in a paid room ([`RoomState::paid`]); set it before
    /// getting in, or in the room, where everyone sees the change.
    pub fn set_seat_image(&self, image: Option<&[u8]>) -> Result<(), Unfit> {
        let image = image.map(seat_image::check).transpose()?;
        *self.seat_image.lock().unwrap_or_else(|e| e.into_inner()) = image.clone();
        self.queue(Say::SeatImage(image));
        Ok(())
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    fn outbox(&self) -> MutexGuard<'_, Vec<Say>> {
        self.outbox.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn queue(&self, say: Say) -> bool {
        if !self.talking.load(Ordering::SeqCst) {
            return false;
        }
        self.outbox().push(say);
        true
    }

    /// Says `body` to the whole room, under this member's name. The answer is
    /// the message's id, which [`RoomEvent::Delivered`] and
    /// [`RoomEvent::Refused`] name; the shell shows the message as sent.
    pub fn say(&self, body: &str) -> Result<u64, NotSent> {
        if !self.talking.load(Ordering::SeqCst) {
            return Err(NotSent::NotInRoom);
        }
        let body = talk::neutralise_body(body);
        let name = talk::neutralise_name(&self.name.lock().unwrap_or_else(|e| e.into_inner()));
        let key = new_client_id(cloche_primitives::backend()).map_err(|_| NotSent::NotInRoom)?;
        let bytes = talk::message(&key, now_ms(), &body, Some(&name)).ok_or(NotSent::Size)?;
        let id = self.next_id.fetch_add(1, Ordering::SeqCst) + 1;
        if self.queue(Say::Message { id, bytes }) {
            Ok(id)
        } else {
            Err(NotSent::NotInRoom)
        }
    }

    /// Says `body` to the member `to` alone, through the pair the two make
    /// on the first message. The answer is the message's id, which
    /// [`RoomEvent::Refused`] names if it does not go out.
    pub fn say_to(&self, to: &str, body: &str) -> Result<u64, NotSent> {
        if !self.talking.load(Ordering::SeqCst) {
            return Err(NotSent::NotInRoom);
        }
        if to.is_empty() {
            return Err(NotSent::Gone);
        }
        let body = talk::neutralise_body(body);
        let key = new_client_id(cloche_primitives::backend()).map_err(|_| NotSent::NotInRoom)?;
        // The room's envelope without a name: the pair knows who.
        let bytes = talk::message(&key, now_ms(), &body, None).ok_or(NotSent::Size)?;
        let id = self.next_id.fetch_add(1, Ordering::SeqCst) + 1;
        let to = to.to_owned();
        if self.queue(Say::Direct { id, to, bytes }) {
            Ok(id)
        } else {
            Err(NotSent::NotInRoom)
        }
    }

    /// Raises or lowers this member's hand. False when not in the room.
    pub fn raise_hand(&self, raised: bool) -> bool {
        self.queue(Say::Hand(raised))
    }

    /// Host of a paid room: meeting notes on or off. The room hears it sealed
    /// in the host's state, said again now, and [`RoomEvent::Notes`] tells
    /// the shell. Anyone else's, or a free room's, changes nothing. False
    /// when not in the room.
    pub fn set_notes(&self, on: bool) -> bool {
        self.queue(Say::Notes(on))
    }

    /// Host of a paid room: ask every device to keep the room off screen
    /// captures, or stop asking. The room hears it as it hears the meeting
    /// notes switch, and [`RoomEvent::CaptureDeterrence`] tells the shell.
    /// Anyone else's, or a free room's, changes nothing. False when not in
    /// the room.
    pub fn set_capture_deterrence(&self, on: bool) -> bool {
        self.queue(Say::CaptureDeterrence(on))
    }

    fn file_asks(&self) -> MutexGuard<'_, Vec<FileAsk>> {
        self.file_asks.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn ask_file(&self, ask: FileAsk) -> bool {
        if !self.talking.load(Ordering::SeqCst) {
            return false;
        }
        self.file_asks().push(ask);
        self.file_asked.notify_one();
        true
    }

    /// Host, in any room: file sharing on or off. The room hears it sealed in
    /// the host's state, and [`files::FileEvent::Room`] tells the shell.
    /// Anyone else's changes nothing. False when not in the room.
    pub fn set_file_share(&self, on: bool) -> bool {
        self.ask_file(FileAsk::Share(on))
    }

    /// Offers files to the room, or to the member `to` alone: several at once
    /// only in a paid room. The answer names each, in order; what happens to
    /// them comes as [`files::FileEvent`]s, [`files::FileEvent::NotOffered`]
    /// first when they can't go. None when not in the room.
    pub fn offer_files(&self, to: Option<&str>, files: Vec<NewFile>) -> Option<Vec<FileId>> {
        let p = cloche_primitives::backend();
        let named: Vec<(FileId, NewFile)> = files
            .into_iter()
            .map(|f| rustwinui_engine::files::random_id(p).map(|fid| (fid, f)))
            .collect::<Result<_, _>>()
            .ok()?;
        let fids = named.iter().map(|(fid, _)| *fid).collect();
        let to = to.map(str::to_owned);
        self.ask_file(FileAsk::Offer { to, files: named })
            .then_some(fids)
    }

    /// Says yes to an offer: have the place it goes to ready first.
    pub fn accept_file(&self, fid: FileId) -> bool {
        self.ask_file(FileAsk::Accept(fid))
    }

    pub fn decline_file(&self, fid: FileId) -> bool {
        self.ask_file(FileAsk::Decline(fid))
    }

    /// Ends a transfer, on either side. A sender ends it for everyone.
    pub fn cancel_file(&self, fid: FileId) -> bool {
        self.ask_file(FileAsk::Cancel(fid))
    }

    /// The bytes a [`files::FileEvent::Need`] asked for. Wiped once sealed.
    pub fn push_file(&self, fid: FileId, at: u32, bytes: Vec<u8>) -> bool {
        let bytes = zeroize::Zeroizing::new(bytes);
        self.ask_file(FileAsk::Push { fid, at, bytes })
    }

    /// Every byte before `upto` is written.
    pub fn wrote_file(&self, fid: FileId, upto: u32) -> bool {
        self.ask_file(FileAsk::Wrote { fid, upto })
    }

    /// The shell could not read or write the file, or it changed on disk.
    pub fn fail_file(&self, fid: FileId) -> bool {
        self.ask_file(FileAsk::Fail(fid))
    }

    /// One of [`talk::REACTIONS`]; false for any other, or when not in the room.
    pub fn react(&self, emoji: &str) -> bool {
        match talk::REACTIONS.iter().find(|r| **r == emoji) {
            Some(r) => self.queue(Say::Reaction(r)),
            None => false,
        }
    }

    /// The seat tone the room shows for this member while its camera rests:
    /// one of `talk::TONES`, anything else none. Set before [`Door::enter`] or
    /// [`Door::host`]: the room hears it on getting in.
    pub fn set_tone(&self, tone: &str) {
        *self.tone.lock().unwrap_or_else(|e| e.into_inner()) = talk::known_tone(tone);
    }

    /// The camera and mic as they are now; the room hears of a change.
    /// Set before [`Door::enter`] too: the room hears them on getting in.
    pub fn set_devices(&self, camera: bool, mic: bool) {
        let mic = mic && !self.no_sound.load(Ordering::SeqCst);
        self.heard.set_mic(mic);
        let bits = if camera { CAMERA } else { 0 } | if mic { MIC } else { 0 };
        // One swap, keeping set_away's bit, so no reader sees a half-made state.
        let mut before = self.devices.load(Ordering::SeqCst);
        while let Err(now) = self.devices.compare_exchange_weak(
            before,
            before & AWAY | bits,
            Ordering::SeqCst,
            Ordering::SeqCst,
        ) {
            before = now;
        }
        if before & (CAMERA | MIC) != bits {
            self.queue(Say::Devices);
        }
    }

    /// The call's mic and speaker, by the platform's device ids (Windows: the
    /// device-interface path); empty is the system's communications default.
    /// Takes effect at once in a running call, and on every join after.
    /// Only for a call with `Audio::Device`.
    pub fn use_audio_devices(&self, mic: &str, speaker: &str) {
        *self.audio_devices.lock().unwrap_or_else(|e| e.into_inner()) =
            (mic.to_owned(), speaker.to_owned());
        self.audio_devices_set.fetch_add(1, Ordering::SeqCst);
    }

    /// The mic's noise suppression in a running call, at once, and in every
    /// call this door joins after ("Reduce background noise"). Only for a
    /// call with `Audio::Device`.
    pub fn reduce_noise(&self, on: bool) {
        self.reduce_noise
            .store(if on { 2 } else { 1 }, Ordering::SeqCst);
    }

    /// Each heard member's voice level in the running call, 0 to 1, from the
    /// latest reading (every speaker tick); empty outside a call.
    pub fn levels(&self) -> Vec<(String, f64)> {
        self.levels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// This member's own voice level in the running call, 0 to 1, as sent;
    /// `None` outside a call or before the first two readings.
    pub fn mic_level(&self) -> Option<f64> {
        *self.mic_level.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Steps out of the call's sound, or back in (app.js `setComputerAudio`):
    /// the room hears it with this member's state (`audio: false`). The shell
    /// rests the mic ([`Door::set_devices`]) and silences the room
    /// ([`Door::hear_room`]) itself. Set before [`Door::enter`] too.
    pub fn set_away(&self, away: bool) {
        let before = if away {
            self.devices.fetch_or(AWAY, Ordering::SeqCst)
        } else {
            self.devices.fetch_and(!AWAY, Ordering::SeqCst)
        };
        if (before & AWAY != 0) != away {
            self.queue(Say::Devices);
        }
    }

    /// Plays the room's sound, or silences it while this member's room is
    /// covered (app.js `coverChanged`). On by default.
    pub fn hear_room(&self, on: bool) {
        self.deaf.store(!on, Ordering::SeqCst);
    }

    /// Live captions on or off, at once and in every call after. While on,
    /// each heard member's decoded voice (mono, at most two seconds) waits
    /// for [`Door::take_audio`]; off wipes it. Off at first.
    pub fn set_captions(&self, on: bool) {
        self.heard.set(on);
    }

    /// Moves `member`'s waiting voice into `out` (mono, 16-bit) and wipes it
    /// here: (samples moved, their rate). `(0, 0)` while captions are off or
    /// for a member not heard.
    pub fn take_audio(&self, member: &str, out: &mut [i16]) -> (usize, u32) {
        self.heard.take(member, out)
    }

    /// Asks for this member's own voice for captions too, or stops. It waits
    /// for [`Door::take_own_audio`] only while captions are on and the mic is
    /// on: any of the three off wipes it at once. Off at first.
    pub fn set_own_captions(&self, on: bool) {
        self.heard.set_own(on);
    }

    /// Whether this member's own voice goes to captions now.
    pub fn captions_own(&self) -> bool {
        self.heard.own()
    }

    /// Moves this member's own waiting voice into `out`, as
    /// [`Door::take_audio`].
    pub fn take_own_audio(&self, out: &mut [i16]) -> (usize, u32) {
        self.heard.take_own(out)
    }

    /// Shares `screen` (its frames from `cloche_rtc::screen_source`, and
    /// any sound) with the room, or, with `None`, stops. The outcome comes as [`RoomEvent::MyShare`].
    /// False outside a room's call.
    pub fn share(&self, screen: Option<Screen>) -> bool {
        if !self.talking.load(Ordering::SeqCst) {
            return false;
        }
        *self.share.lock().unwrap_or_else(|e| e.into_inner()) = Some(screen);
        true
    }

    /// While waiting, lets the host and co-hosts see the camera through
    /// the peephole (the default), or only whether the camera and mic are
    /// on. A peek with the change goes out at once.
    pub fn peephole_preview(&self, on: bool) {
        self.preview_off.store(!on, Ordering::SeqCst);
        self.peek_now.store(true, Ordering::SeqCst);
    }

    /// The camera's picture for the peephole: a small JPEG (the web's is
    /// 160x120, mirrored), at most [`MAX_PEEK_IMAGE`] bytes; a bigger one
    /// is dropped. `None` when there is none.
    pub fn peek_image(&self, jpeg: Option<Vec<u8>>) {
        *self.peek_image.lock().unwrap_or_else(|e| e.into_inner()) =
            jpeg.filter(|j| !j.is_empty() && j.len() <= MAX_PEEK_IMAGE);
    }

    /// Host: the note everyone waiting at the door sees (app.js
    /// `sendDoorNote`), cut to 280 characters; blank takes it down. The
    /// server's copy comes back as [`RoomEvent::DoorNote`]. False when not
    /// hosting.
    pub fn door_note(&self, text: &str) -> bool {
        self.is_hosting() && self.ask(HostAsk::Note(text.to_owned()))
    }

    /// Host: a fresh invite link in place of every one before it (app.js
    /// `hostRotateInvite`), or, not to `renew`, none until the next
    /// (`hostRevokeAllInvites`). Either turns away everyone at the door. The
    /// link comes as [`RoomEvent::Invite`]. False when not hosting.
    pub fn change_invites(&self, renew: bool) -> bool {
        self.is_hosting() && self.ask(HostAsk::Invites { renew })
    }

    /// Host: every invite the room holds, as [`RoomEvent::Invites`], and
    /// again after each change. False when not hosting.
    pub fn list_invites(&self) -> bool {
        self.is_hosting() && self.ask(HostAsk::ListInvites)
    }

    /// Host: the one invite `id` stops working; whoever waits with it is
    /// turned away. The list comes again after. False when not hosting.
    pub fn revoke_invite(&self, id: &str) -> bool {
        self.is_hosting() && !id.is_empty() && self.ask(HostAsk::RevokeInvite(id.to_owned()))
    }

    /// Host: asks everyone to compare the room code aloud (app.js
    /// `askVerify`), which they hear as [`RoomEvent::VerifyAsk`]. False when
    /// not hosting.
    pub fn ask_verify(&self) -> bool {
        self.is_hosting() && self.queue(Say::VerifyAsk)
    }

    fn returned(&self) -> MutexGuard<'_, Option<String>> {
        self.returned.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn asks(&self) -> MutexGuard<'_, Vec<HostAsk>> {
        self.asks.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn ask(&self, ask: HostAsk) -> bool {
        if !self.hosting.load(Ordering::SeqCst) && !self.moderating.load(Ordering::SeqCst) {
            return false;
        }
        self.asks().push(ask);
        true
    }

    /// Hosting a room, as opposed to a co-host's say.
    fn is_hosting(&self) -> bool {
        self.hosting.load(Ordering::SeqCst)
    }

    /// Answers the knock of `id` (a [`Waiting`]'s id). A co-host asks the
    /// host to (app.js `cohostKnock`), and has no Not now. False when this
    /// member is neither the host nor a co-host.
    pub fn answer(&self, id: &str, answer: Answer) -> bool {
        if id.is_empty() || (answer == Answer::NotNow && !self.is_hosting()) {
            return false;
        }
        self.ask(HostAsk::Answer(id.to_owned(), answer))
    }

    /// Lets everyone waiting in, one after another (app.js `admitAll`); a
    /// co-host asks the host to. False as [`Door::answer`] is.
    pub fn admit_all(&self) -> bool {
        self.ask(HostAsk::AdmitAll)
    }

    /// Sends a directive to the room (app.js `sendDirective`). A co-host
    /// sends only what the server lets a co-host do (directive.go
    /// `moderationAction`). False when this member may not send it.
    pub fn direct(&self, directive: Directive) -> bool {
        if !self.is_hosting() && !CO_HOST_ACTIONS.contains(&directive.action.as_str()) {
            return false;
        }
        self.ask(HostAsk::Direct(directive))
    }

    /// Host: ends the meeting for everyone; the room ends with [`End::Ended`].
    pub fn end_for_all(&self) -> bool {
        self.direct(Directive {
            action: "end_meeting".to_owned(),
            ..Directive::default()
        })
    }

    fn devices(&self) -> (bool, bool) {
        let bits = self.devices.load(Ordering::SeqCst);
        (bits & CAMERA != 0, bits & MIC != 0)
    }

    fn away(&self) -> bool {
        self.devices.load(Ordering::SeqCst) & AWAY != 0
    }

    /// Knocks on the room `link` names, as `display_name`, and stays in the room
    /// once let in. Blocks until it ends; `on_step` hears each step.
    pub fn enter(&self, link: &str, display_name: &str, listener: &mut dyn Listener) -> End {
        match self.run(Way::Knock(link), display_name, None, listener) {
            Ok(end) | Err(end) => end,
        }
    }

    /// Opens a new room on the server at `origin` and hosts it as
    /// `display_name` until the host leaves or ends it. The invite link
    /// comes as [`RoomEvent::Invite`], each knock as [`RoomEvent::Knocks`].
    pub fn host(&self, origin: &str, display_name: &str, listener: &mut dyn Listener) -> End {
        match self.run(Way::Host(origin), display_name, None, listener) {
            Ok(end) | Err(end) => end,
        }
    }

    /// As [`Door::host`], in the room's call as [`Door::enter_call`] is.
    pub fn host_call(
        &self,
        origin: &str,
        display_name: &str,
        audio: CallAudio,
        video: CallVideo,
        listener: &mut dyn Listener,
    ) -> End {
        match self.run(
            Way::Host(origin),
            display_name,
            Some((audio, video)),
            listener,
        ) {
            Ok(end) | Err(end) => end,
        }
    }

    /// As [`Door::host_again_call`], without the call.
    pub fn host_again(
        &self,
        link: &HostLink,
        display_name: &str,
        listener: &mut dyn Listener,
    ) -> End {
        match self.run(Way::HostAgain(link), display_name, None, listener) {
            Ok(end) | Err(end) => end,
        }
    }

    /// Opens the room of a host link as its host again (host reclaim), in
    /// the room's call as [`Door::host_call`] is. With nobody left in the
    /// group the host takes the seat and starts it afresh; with people in
    /// it, [`RoomEvent::BackAsHost`] comes instead, and the only say is
    /// [`Door::end_for_all`]. A room that has ended ends with
    /// [`ServerOutcome::NoHost`].
    pub fn host_again_call(
        &self,
        link: &HostLink,
        display_name: &str,
        audio: CallAudio,
        video: CallVideo,
        listener: &mut dyn Listener,
    ) -> End {
        match self.run(
            Way::HostAgain(link),
            display_name,
            Some((audio, video)),
            listener,
        ) {
            Ok(end) | Err(end) => end,
        }
    }

    /// As [`Door::enter`], and once in the room joins the call, sending
    /// `audio` and `video`'s camera, and showing the room's cameras to
    /// `video`'s sink (feature `media`).
    pub fn enter_call(
        &self,
        link: &str,
        display_name: &str,
        audio: CallAudio,
        video: CallVideo,
        listener: &mut dyn Listener,
    ) -> End {
        match self.run(
            Way::Knock(link),
            display_name,
            Some((audio, video)),
            listener,
        ) {
            Ok(end) | Err(end) => end,
        }
    }

    fn run(
        &self,
        way: Way<'_>,
        display_name: &str,
        call: Option<(CallAudio, CallVideo)>,
        listener: &mut dyn Listener,
    ) -> Result<End, End> {
        *self.name.lock().unwrap_or_else(|e| e.into_inner()) = display_name.to_owned();
        self.outbox().clear();
        self.file_asks().clear();
        self.asks().clear();
        self.returned().take();
        self.peek_now.store(false, Ordering::SeqCst);
        let feeds = call.map(|(audio, video)| Feeds::new(audio, video));
        let end = match way {
            Way::Knock(link) => {
                let mut pass = String::new();
                let mut reknocks = 0;
                loop {
                    let mut knocked = false;
                    let end = self.walk(
                        link,
                        display_name,
                        feeds.as_ref(),
                        (&pass, &mut knocked),
                        listener,
                    );
                    self.talking.store(false, Ordering::SeqCst);
                    self.outbox().clear();
                    self.file_asks().clear();
                    let returned = self.returned().take();
                    // Sent back to the waiting room: the server closed the
                    // socket after the pass, and the guest knocks again.
                    match returned {
                        Some(p)
                            if matches!(end, Ok(End::Closed) | Err(End::Closed))
                                && !self.is_cancelled() =>
                        {
                            listener.step(Step::Returned);
                            pass = p;
                        }
                        // The line dropped once the knock was out: one more
                        // knock, with a new id and keys; the pass was spent.
                        None if knocked
                            && reknocks < MAX_REKNOCKS
                            && dropped_line(end)
                            && !self.is_cancelled() =>
                        {
                            reknocks += 1;
                            listener.step(Step::Reknocking);
                            pass.clear();
                        }
                        _ => break end,
                    }
                }
            }
            Way::Host(origin) => {
                self.walk_host(origin, None, display_name, feeds.as_ref(), listener)
            }
            Way::HostAgain(link) => self.walk_host(
                link.origin(),
                Some(link),
                display_name,
                feeds.as_ref(),
                listener,
            ),
        };
        self.talking.store(false, Ordering::SeqCst);
        self.hosting.store(false, Ordering::SeqCst);
        self.moderating.store(false, Ordering::SeqCst);
        self.outbox().clear();
        self.file_asks().clear();
        self.asks().clear();
        self.levels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        *self.mic_level.lock().unwrap_or_else(|e| e.into_inner()) = None;
        // The visit's picture goes with it; the shell sets one before the next.
        self.peek_image(None);
        end
    }

    /// The host's way in (app.js `joinAsHost`): a new room, its creator's
    /// connection, the group, the first invite, then the room. With `again`,
    /// the room of a host link instead (host reclaim): the seat of a host who
    /// is gone, with nobody left in the group, or the pass door when people
    /// are still in the room.
    fn walk_host(
        &self,
        origin: &str,
        again: Option<&HostLink>,
        display_name: &str,
        call: Option<&Feeds>,
        listener: &mut dyn Listener,
    ) -> Result<End, End> {
        let p = cloche_primitives::backend();
        let origin = origin.trim_end_matches('/');
        if self.is_cancelled() {
            return Ok(End::Left);
        }
        listener.step(Step::Connecting);
        let client_id = new_client_id(p).map_err(|_| End::Local)?;
        let (room_id, secret, creator, mut signal, joined) = match again {
            Some(link) => {
                let (signal, joined) = self.take_seat(origin, link, &client_id)?;
                if joined.host_pass {
                    return self.pass_door(signal, listener);
                }
                (
                    link.room_id().to_owned(),
                    *link.room_secret(),
                    link.pass().to_owned(),
                    signal,
                    joined,
                )
            }
            None => {
                let room_id = new_client_id(p).map_err(|_| End::Local)?;
                let pass = self
                    .beta_pass
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                // Spent on this room whatever happens: a token opens one room.
                let token = self
                    .host_token
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take();
                let creator = create_room(origin, &room_id, pass.as_deref(), token.as_deref())
                    .map_err(net_end)?;
                let mut secret = [0u8; 16];
                p.random(&mut secret).map_err(|_| End::Local)?;
                let (signal, joined) =
                    Signal::connect(origin, &room_id, &client_id, Some(&creator))
                        .map_err(net_end)?;
                (room_id, secret, creator, signal, joined)
            }
        };
        let result = (|| {
            let mut mls = cloche_mls::Client::new(client_id.as_bytes()).map_err(|_| End::Local)?;
            let kp = mls.key_package().map_err(|_| End::Local)?;
            upload_key_package(origin, &room_id, &joined.token, &client_id, &kp)
                .map_err(net_end)?;
            mls.create_group(room_id.as_bytes())
                .map_err(|_| End::Local)?;
            signal.send(&Message::of(TYPE_READY)).map_err(net_end)?;
            let mut host = Host::new(origin, &room_id, &joined.token, secret);
            host.create_invite(&mut |m| signal.send(m).map_err(net_end))?;
            let mut knocks = Knocks::new(p, &secret, &room_id)?;
            let mut directives = Directives::new(&client_id);
            directives.set_paid(joined.paid);
            if let Some(s) = joined.directives.as_ref() {
                directives.snapshot(s);
            }
            let mut room = Room::new(room_id.as_bytes().to_vec(), joined.seq, &client_id);
            listener.step(Step::InRoom);
            self.hosting.store(true, Ordering::SeqCst);
            listener.room(RoomEvent::HostLink(host_link_for(
                origin, &room_id, &secret, &creator,
            )));
            let mut talk = Talk::new(room.group_id.clone(), &client_id, display_name)
                .with_tone(*self.tone.lock().unwrap_or_else(|e| e.into_inner()))
                .with_files(joined.files, directives.state().paid)
                .with_seat(
                    directives.state().paid,
                    self.seat_image
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone(),
                );
            // The answer to a reclaim, until the host has taken its seat with it.
            let mut back: Option<Message> = None;
            let (mut token, mut drops) = (joined.token.clone(), 0);
            loop {
                let since = Instant::now();
                let returning = back.is_some();
                let mut seated = !returning;
                let result = (|| {
                    if let Some(joined) = back.take() {
                        self.reseat(
                            (origin, &room_id, &client_id, &joined),
                            (&mut signal, &mut mls),
                            (
                                &mut room,
                                &mut talk,
                                &mut directives,
                                &mut knocks,
                                &mut host,
                            ),
                            listener,
                        )?;
                        seated = true;
                    }
                    let mut joined = match call.map(Feeds::take) {
                        Some((audio, video)) => {
                            let j = Joined::start(p, &mut mls, &room.group_id, audio, video)
                                .map_err(|()| End::Media)?;
                            self.found_sound(&j, listener);
                            signal
                                .send(&Message::of(TYPE_MEDIA_JOIN))
                                .map_err(net_end)?;
                            Some(j)
                        }
                        None => None,
                    };
                    if returning {
                        listener.room(RoomEvent::Line(true));
                    }
                    let result = self.in_room(
                        &client_id,
                        &mut signal,
                        &mut mls,
                        (
                            &mut room,
                            &mut talk,
                            &mut directives,
                            &mut knocks,
                            Some(&mut host),
                        ),
                        (joined.as_mut(), Pool::new(origin)),
                        listener,
                    );
                    if let Some(j) = joined {
                        j.close();
                    }
                    result
                })();
                // The line dropped, or took the call with it: the seat is the
                // host's for a while yet (app.js `hostDropped`).
                let dropped = match result {
                    Err(End::Network | End::Closed) => signal.is_lost() || !seated,
                    // Only a call that was up once: one the network never
                    // let start would not start again either.
                    Err(End::Media) => {
                        self.opened.load(Ordering::SeqCst) > 0 || since.elapsed() >= 2 * STEADY
                    }
                    _ => false,
                };
                if since.elapsed() >= STEADY {
                    drops = 0;
                }
                drops += 1;
                if !dropped || drops > MAX_RECLAIMS || self.is_cancelled() {
                    return result;
                }
                self.talking.store(false, Ordering::SeqCst);
                self.opened.store(0, Ordering::SeqCst);
                listener.room(RoomEvent::Line(false));
                signal.hang_up();
                let (line, joined) = self.reclaim(origin, &room_id, &client_id, &token)?;
                signal = line;
                joined.token.clone_into(&mut token);
                back = Some(joined);
            }
        })();
        // Said on purpose, the seat ends at once; a drop would hold it.
        if matches!(result, Ok(End::Left)) {
            let _ = signal.send(&Message::of(TYPE_LEAVE));
        }
        signal.hang_up();
        result
    }

    /// Presents a host link's pass (`LegacyCallRoute` host reclaim). While
    /// the server still holds the old line it answers `host-here`, so that is
    /// tried again for as long as a dropped line's seat can be held.
    fn take_seat(
        &self,
        origin: &str,
        link: &HostLink,
        client_id: &str,
    ) -> Result<(Signal, Message), End> {
        let until = Instant::now() + RECLAIM;
        loop {
            if self.is_cancelled() {
                return Err(End::Left);
            }
            match Signal::connect(origin, link.room_id(), client_id, Some(link.pass())) {
                Ok(seat) => return Ok(seat),
                Err(NetError::Closed(r)) if r == HOST_HERE && Instant::now() < until => {}
                // The room ended, or its pass is not this one.
                Err(NetError::Http(404)) => return Err(End::Server(ServerOutcome::NoHost)),
                Err(NetError::Closed(r)) if r == "no-host" => {
                    return Err(End::Server(ServerOutcome::NoHost))
                }
                Err(e) => return Err(net_end(e)),
            }
            let next = Instant::now() + RECLAIM_EVERY;
            while Instant::now() < next && !self.is_cancelled() {
                std::thread::sleep(POLL);
            }
        }
    }

    /// The pass door (`HostPassDoor`): people are still in the room, and the
    /// group's keys left with the host's old line, so this connection stays
    /// outside it. It can only end the meeting for all; leaving keeps the
    /// room open.
    fn pass_door(&self, mut signal: Signal, listener: &mut dyn Listener) -> Result<End, End> {
        self.hosting.store(true, Ordering::SeqCst);
        listener.room(RoomEvent::BackAsHost);
        let result = loop {
            if self.is_cancelled() {
                break Ok(End::Left);
            }
            let asks = std::mem::take(&mut *self.asks());
            let mut sent = Ok(());
            for ask in asks {
                if let HostAsk::Direct(d) = ask {
                    if d.action == "end_meeting" {
                        sent = signal.send(&Message {
                            directive: Some(d),
                            ..Message::of(TYPE_HOST_DIRECTIVE)
                        });
                    }
                }
            }
            if let Err(e) = sent {
                break Err(net_end(e));
            }
            match signal.recv(POLL) {
                Ok(m) if m.kind == TYPE_MEETING_ENDED => break Ok(End::Ended),
                Ok(_) | Err(NetError::Timeout) => {}
                Err(NetError::Closed(r)) if r == MEETING_ENDED => break Ok(End::Ended),
                Err(e) => break Err(net_end(e)),
            }
        };
        if matches!(result, Ok(End::Left)) {
            let _ = signal.send(&Message::of(TYPE_LEAVE));
        }
        signal.hang_up();
        result
    }

    /// Takes the host's seat back after its line dropped, inside the
    /// server's grace window.
    fn reclaim(
        &self,
        origin: &str,
        room_id: &str,
        client_id: &str,
        token: &str,
    ) -> Result<(Signal, Message), End> {
        let until = Instant::now() + RECLAIM;
        loop {
            if self.is_cancelled() {
                return Err(End::Left);
            }
            match Signal::reclaim(origin, room_id, client_id, token) {
                Ok((signal, joined)) if !joined.members.is_empty() => return Ok((signal, joined)),
                // Let in as a stranger: the seat is gone.
                Ok((signal, _)) => {
                    signal.close();
                    return Err(End::Network);
                }
                // The room ended, or the grace is over.
                Err(NetError::Http(404)) => return Err(End::Network),
                Err(NetError::Closed(r)) if r == "no-host" => return Err(End::Network),
                // No network yet, or the server still holds the old line.
                Err(_) => {}
            }
            if Instant::now() >= until {
                return Err(End::Network);
            }
            let next = Instant::now() + RECLAIM_EVERY;
            while Instant::now() < next && !self.is_cancelled() {
                std::thread::sleep(POLL);
            }
        }
    }

    /// The host back in its seat with the group it kept (app.js
    /// `handleHostMessage` `joined`): what the server missed is sent again,
    /// and those who left meanwhile are committed out.
    fn reseat(
        &self,
        (origin, room_id, client_id, joined): (&str, &str, &str, &Message),
        (signal, mls): (&mut Signal, &mut cloche_mls::Client),
        (room, talk, directives, knocks, host): (
            &mut Room,
            &mut Talk,
            &mut Directives,
            &mut Knocks,
            &mut Host,
        ),
        listener: &mut dyn Listener,
    ) -> Result<(), End> {
        let kp = mls.key_package().map_err(|_| End::Local)?;
        upload_key_package(origin, room_id, &joined.token, client_id, &kp).map_err(net_end)?;
        signal.send(&Message::of(TYPE_READY)).map_err(net_end)?;
        for data in room.reclaimed(joined.seq)? {
            signal
                .send(&Message {
                    data,
                    ..Message::of(TYPE_MLS_COMMIT)
                })
                .map_err(net_end)?;
        }
        if let Some(s) = joined.directives.as_ref() {
            directives.snapshot(s);
        }
        let gone: Vec<String> = mls
            .members(&room.group_id)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|m| String::from_utf8(m.identity).ok())
            .filter(|id| !joined.members.contains(id) && !joined.admitting.contains(id))
            .filter(|id| id != client_id)
            .collect();
        for id in gone {
            host.remove(mls, &mut |m| host_send(room, signal, m), &id)?;
            knocks.never_in(&id);
        }
        // The server says the open knocks and the live shares again.
        knocks.clear();
        listener.room(RoomEvent::Sharing(Vec::new()));
        listener.room(RoomEvent::MyShare(MyShare::Off));
        talk.reclaimed(&mut |e| listener.room(e));
        talk.files_line_back(joined.files);
        let link = host.reclaimed(&mut |m| signal.send(m).map_err(net_end), &joined.token)?;
        if let Some(link) = link {
            listener.room(RoomEvent::Invite(link));
        }
        Ok(())
    }

    fn walk(
        &self,
        link: &str,
        display_name: &str,
        call: Option<&Feeds>,
        (return_pass, knocked): (&str, &mut bool),
        listener: &mut dyn Listener,
    ) -> Result<End, End> {
        let p = cloche_primitives::backend();
        let invite = parse_invite(link).map_err(|_| End::BadInvite)?;
        if self.is_cancelled() {
            return Ok(End::Left);
        }

        listener.step(Step::Connecting);
        let client_id = new_client_id(p).map_err(|_| End::Local)?;
        // The guest shows its invite, and any return pass, at the door
        // (meet-signal's door check, cloche e42a65c).
        let door = invite.payload();
        let (mut signal, joined) = Signal::visit(
            invite.origin(),
            invite.room_id(),
            &client_id,
            &door,
            return_pass,
        )
        .map_err(net_end)?;
        let mut mls = cloche_mls::Client::new(client_id.as_bytes()).map_err(|_| End::Local)?;
        let kp = mls.key_package().map_err(|_| End::Local)?;
        let store = |kp: &[u8]| {
            upload_key_package(
                invite.origin(),
                invite.room_id(),
                &joined.token,
                &client_id,
                kp,
            )
            .map_err(net_end)
        };
        let result = (|| {
            store(&kp)?;
            let (mut knock, pending) =
                prepare_knock(p, &invite, &client_id, &kp, display_name).map_err(|_| End::Local)?;
            if let Some(k) = knock.knock.as_mut() {
                return_pass.clone_into(&mut k.return_pass);
            }
            signal.send(&knock).map_err(net_end)?;
            *knocked = true;
            listener.step(Step::Knocking);
            let mut door = GuestDoor::new(
                p,
                (invite.room_secret(), invite.room_id()),
                &client_id,
                &knock,
                joined.rules,
            )?;

            // The host-held room state: `joined`'s, then the Welcome's. Paid
            // is the server's alone.
            let mut directives = Directives::new(&client_id);
            directives.set_paid(joined.paid);
            if let Some(s) = joined.directives.as_ref() {
                directives.snapshot(s);
            }
            // The door: wait for the host's answer or a Welcome that proves
            // it, with a peek through the peephole every 2 s meanwhile.
            let mut room = loop {
                if self.is_cancelled() {
                    return Ok(End::Left);
                }
                if self.peek_now.swap(false, Ordering::SeqCst) || door.due() {
                    if let Some(peek) = self.peek(p, &mut door) {
                        signal.send(&peek).map_err(net_end)?;
                    }
                }
                let m = match signal.recv(POLL) {
                    Ok(m) => m,
                    Err(NetError::Timeout) => continue,
                    Err(e) => return Err(net_end(e)),
                };
                match m.kind.as_str() {
                    TYPE_DOOR_NOTE => listener.room(RoomEvent::DoorNote(door.note(p, &m))),
                    TYPE_DOOR_COUNT => {
                        if let Some(count) = DoorCount::parse(&m.door_count) {
                            listener.room(RoomEvent::DoorCount(count));
                        }
                    }
                    TYPE_ROOM_RULES => door.on_rules(&m),
                    TYPE_OUTCOME => {
                        match m.outcome.as_ref().map(|o| read_outcome(p, &pending, o)) {
                            Some(KnockAnswer::Host(d)) => return Ok(End::Host(d)),
                            Some(KnockAnswer::Server(s)) => return Ok(End::Server(s)),
                            Some(KnockAnswer::Ignore) | None => {}
                        }
                    }
                    TYPE_MLS_WELCOME => {
                        let Some(welcome) = unb64_vec(&m.data, MAX_MLS) else {
                            continue;
                        };
                        if check_welcome(p, &pending, m.admit.as_ref(), &welcome)
                            != WelcomeVerdict::Join
                        {
                            continue;
                        }
                        listener.step(Step::Joining);
                        let group = mls.join_from_welcome(&welcome).map_err(|_| End::Refused)?;
                        post_join_check(
                            invite.room_id(),
                            &group.group_id,
                            &group.latch_host_key,
                            &group.member_signature_keys,
                        )
                        .map_err(|_| End::Refused)?;
                        // The Welcome carries the commit order it is current at
                        // (guest.ts onAdmitted); without one, `joined`'s stands.
                        let seq = if m.seq > 0 { m.seq } else { joined.seq };
                        if let Some(s) = m.directives.as_ref() {
                            directives.snapshot(s);
                        }
                        let mut room = Room::new(group.group_id, seq, &client_id);
                        // The roster comes with the Welcome; the admin hint only
                        // with `joined`'s and the member-joined and -left that follow.
                        let roster = if m.members.is_empty() {
                            &joined.members
                        } else {
                            &m.members
                        };
                        room.present = roster.iter().cloned().collect();
                        room.admin.clone_from(&joined.admin);
                        break room;
                    }
                    _ => {}
                }
            };

            // The host's fetch used up the first package; the server refuses
            // `ready` without one (app.js joinedFromWelcome).
            store(&mls.key_package().map_err(|_| End::Local)?)?;
            signal.send(&Message::of(TYPE_READY)).map_err(net_end)?;
            listener.step(Step::InRoom);

            let files = joined.files;
            // The call (app.js startMedia): this epoch's key first, then the endpoint.
            let mut joined = match call.map(Feeds::take) {
                Some((audio, video)) => {
                    let j = Joined::start(p, &mut mls, &room.group_id, audio, video)
                        .map_err(|()| End::Media)?;
                    self.found_sound(&j, listener);
                    signal
                        .send(&Message::of(TYPE_MEDIA_JOIN))
                        .map_err(net_end)?;
                    Some(j)
                }
                None => None,
            };
            let mut talk = Talk::new(room.group_id.clone(), &client_id, display_name)
                .with_tone(*self.tone.lock().unwrap_or_else(|e| e.into_inner()))
                .with_files(files, directives.state().paid)
                .with_seat(
                    directives.state().paid,
                    self.seat_image
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone(),
                );
            // Made co-host, this member keeps the door too.
            let mut knocks = Knocks::new(p, invite.room_secret(), invite.room_id())?;
            let result = self.in_room(
                &client_id,
                &mut signal,
                &mut mls,
                (&mut room, &mut talk, &mut directives, &mut knocks, None),
                (joined.as_mut(), Pool::new(invite.origin())),
                listener,
            );
            if let Some(j) = joined {
                j.close();
            }
            result
        })();
        signal.close();
        result
    }

    /// In the room until the member leaves, is removed, or the server closes.
    /// A host (`host`) also keeps the door (`knocks`) and commits departures;
    /// a co-host keeps the door and asks the host to answer.
    fn in_room(
        &self,
        client_id: &str,
        signal: &mut Signal,
        mls: &mut cloche_mls::Client,
        (room, talk, directives, knocks, mut host): (
            &mut Room,
            &mut Talk,
            &mut Directives,
            &mut Knocks,
            Option<&mut Host>,
        ),
        (mut joined, mut pool): (Option<&mut Joined>, Pool),
        listener: &mut dyn Listener,
    ) -> Result<End, End> {
        let p = cloche_primitives::backend();
        // The talk's view of the session, for one call. A guest's chat is
        // dropped while guest chat is off (app.js onChat textOff).
        macro_rules! io {
            () => {
                &mut Io {
                    mls: &mut *mls,
                    send: &mut |m: &Message| signal.send(m).map_err(net_end),
                    devices: self.devices(),
                    away: self.away(),
                    silenced: &|id| directives.drops_chat_from(id),
                    event: &mut |e| match &e {
                        RoomEvent::Message { from, .. } if directives.drops_chat_from(from) => {}
                        _ => listener.room(e),
                    },
                }
            };
        }
        listener.room(RoomEvent::Room(directives.state()));
        self.follow_rules(directives, client_id, false, listener);
        talk.start(io!());
        self.talking.store(true, Ordering::SeqCst);
        let wants_video = joined.as_ref().is_some_and(|j| j.wants_video());
        // Who to ask the bridge for: the roster changes only with a commit.
        let group_id = room.group_id.clone();
        let ask = |mls: &cloche_mls::Client, sharers: &[String]| {
            let members: Vec<String> = mls
                .members(&group_id)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|m| String::from_utf8(m.identity).ok())
                .collect();
            bridge_constraints(&members, sharers, client_id)
        };
        // Who holds a share slot, in the order the server granted them.
        let mut sharers: Vec<String> = Vec::new();
        if wants_video {
            pool.constraints = Some(ask(mls, &sharers));
        }
        // The group moved to a new epoch, by another's commit or the host's
        // own: its media key, the talk, the roles and the bridge follow.
        macro_rules! epoch {
            ($removal:expr) => {{
                if let Some(j) = joined.as_mut() {
                    j.install(mls, &room.group_id, $removal)
                        .map_err(|()| End::Media)?;
                }
                talk.on_epoch(io!());
                // A co-host's role ends with its seat.
                let here: Vec<String> = mls
                    .members(&room.group_id)
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|m| String::from_utf8(m.identity).ok())
                    .collect();
                if directives.keep_members(&here) {
                    listener.room(RoomEvent::Room(directives.state()));
                }
                if wants_video {
                    pool.constraints = Some(ask(mls, &sharers));
                }
            }};
        }
        // The host's answer to a knock, asked by the shell or relayed from a
        // co-host: a Let in moves the group to a new epoch.
        // A guest admin removes, in one commit, the host whose seat has ended
        // and anyone else already gone (ruling k, app.js guestRemoveDeparted).
        macro_rules! remove_departed {
            () => {{
                let gone = match mls.latch_host(&room.group_id) {
                    Ok((key, _)) => {
                        room.departed(&key, &mls.members(&room.group_id).unwrap_or_default())
                    }
                    Err(_) => Vec::new(),
                };
                if !gone.is_empty() {
                    let commit = mls
                        .remove_members(&room.group_id, &gone)
                        .map_err(|_| End::Local)?;
                    host_send(
                        room,
                        signal,
                        &Message {
                            data: b64(&commit),
                            ..Message::of(TYPE_MLS_COMMIT)
                        },
                    )?;
                    epoch!(true);
                }
            }};
        }
        macro_rules! answer {
            ($h:expr, $id:expr, $a:expr) => {{
                let mut send = |m: &Message| host_send(room, signal, m);
                if let Answered::LetIn = $h.answer(p, mls, &mut send, (&mut *knocks, $id), $a)? {
                    epoch!(false);
                    talk.vouch(io!(), &$h.names);
                }
                listener.room(RoomEvent::Knocks(knocks.waiting()));
            }};
        }
        // A guest's co-host role, while the host is seated, gives it the
        // door and the moderation asks; losing it takes both away.
        macro_rules! roles {
            () => {{
                let on = host.is_none()
                    && directives.state().host.is_some()
                    && directives.is_moderator(client_id);
                if self.moderating.swap(on, Ordering::SeqCst) && !on {
                    self.asks().clear();
                    if knocks.clear() {
                        listener.room(RoomEvent::Knocks(knocks.waiting()));
                    }
                }
            }};
        }
        roles!();
        if host.is_some() {
            listener.room(RoomEvent::Knocks(knocks.waiting()));
        }
        // Who is speaking, read from the call's levels every SPEAKER_TICK.
        let mut speakers = speakers::Speakers::default();
        let started = Instant::now();
        let mut heard_at = started;
        // The shell's device choice this call has taken (0: none yet).
        let mut devices_used = 0;
        // Polled, not only woken by messages: the call's health and counts
        // change while signaling is quiet.
        let result = loop {
            if self.is_cancelled() {
                break Ok(End::Left);
            }
            let said = std::mem::take(&mut *self.outbox());
            let talked = said
                .into_iter()
                .try_for_each(|say| talk.say(io!(), say))
                .and_then(|()| {
                    let asks = std::mem::take(&mut *self.file_asks());
                    asks.into_iter().for_each(|ask| talk.ask_file(ask));
                    talk.tick(io!())
                });
            if let Err(e) = talked {
                break Err(e);
            }
            let asks = std::mem::take(&mut *self.asks());
            for ask in asks {
                let relay = |action: &str, target: &str| Directive {
                    action: action.to_owned(),
                    target: target.to_owned(),
                    ..Directive::default()
                };
                let directive = match (ask, host.as_deref_mut()) {
                    // A Let in waits for a change of the invites to settle.
                    (ask @ (HostAsk::Answer(_, Answer::LetIn) | HostAsk::AdmitAll), Some(h))
                        if !h.invites_settled() =>
                    {
                        self.asks().push(ask);
                        continue;
                    }
                    (HostAsk::Invites { renew }, Some(h)) => {
                        let mut send = |m: &Message| signal.send(m).map_err(net_end);
                        if let Some(link) = h.change_invites(&mut send, renew)? {
                            listener.room(RoomEvent::Invite(link));
                        }
                        continue;
                    }
                    (HostAsk::Invites { .. }, None) => continue,
                    (HostAsk::ListInvites, Some(h)) => {
                        let mut send = |m: &Message| signal.send(m).map_err(net_end);
                        h.list_invites(&mut send)?;
                        continue;
                    }
                    (HostAsk::RevokeInvite(id), Some(h)) => {
                        let mut send = |m: &Message| signal.send(m).map_err(net_end);
                        if !h.revoke_invite(&mut send, &id)? {
                            // An earlier change is on its way: once it settles.
                            self.asks().push(HostAsk::RevokeInvite(id));
                        }
                        continue;
                    }
                    (HostAsk::ListInvites | HostAsk::RevokeInvite(_), None) => continue,
                    (HostAsk::Direct(d), _) => d,
                    (HostAsk::Note(text), Some(_)) => {
                        let Some(note) = knocks.seal_note(p, &text) else {
                            continue;
                        };
                        Directive {
                            action: "door_note".to_owned(),
                            note,
                            ..Directive::default()
                        }
                    }
                    (HostAsk::Note(_), None) => continue,
                    (HostAsk::Answer(id, a), Some(h)) => {
                        answer!(h, &id, a);
                        continue;
                    }
                    (HostAsk::AdmitAll, Some(h)) => {
                        for id in knocks.ids() {
                            answer!(h, &id, Answer::LetIn);
                        }
                        continue;
                    }
                    // A co-host's answer goes to the host, whose own Let in
                    // or Not today follows (directive.go relayAnswerLocked).
                    (HostAsk::Answer(id, a), None) => {
                        if !knocks.relayed(&id) {
                            continue;
                        }
                        listener.room(RoomEvent::Knocks(knocks.waiting()));
                        let action = if a == Answer::LetIn {
                            "admit_guest"
                        } else {
                            "deny_guest"
                        };
                        relay(action, &id)
                    }
                    (HostAsk::AdmitAll, None) => {
                        if !knocks.relayed("") {
                            continue;
                        }
                        listener.room(RoomEvent::Knocks(knocks.waiting()));
                        relay("admit_all", "")
                    }
                };
                signal
                    .send(&Message {
                        directive: Some(directive),
                        ..Message::of(TYPE_HOST_DIRECTIVE)
                    })
                    .map_err(net_end)?;
            }
            if knocks.free(None) {
                listener.room(RoomEvent::Knocks(knocks.waiting()));
            }
            if let Some(j) = joined.as_mut() {
                let (camera, mic) = self.devices();
                j.send(mic, camera);
                j.hear_room(!self.deaf.load(Ordering::SeqCst));
                j.listen(&self.heard);
                let chosen = self.audio_devices_set.load(Ordering::SeqCst);
                if chosen != devices_used {
                    devices_used = chosen;
                    let (mic, speaker) = self
                        .audio_devices
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone();
                    j.use_devices(&mic, &speaker);
                }
                match self.reduce_noise.load(Ordering::SeqCst) {
                    0 => {}
                    n => j.reduce_noise(n == 2),
                }
            }
            let asked = self.share.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let (Some(ask), Some(j)) = (asked, joined.as_mut()) {
                let on = ask.is_some();
                let sent = match j.share(ask) {
                    // The share goes on the sender first, then the slot is
                    // asked for (app.js sendShare); share-stop is never refused.
                    Ok(()) => signal
                        .send(&Message::of(if on {
                            TYPE_SHARE_START
                        } else {
                            TYPE_SHARE_STOP
                        }))
                        .map_err(net_end),
                    Err(()) => {
                        listener.room(RoomEvent::MyShare(MyShare::NoMedia));
                        Ok(())
                    }
                };
                if let Err(e) = sent {
                    break Err(e);
                }
                if !on {
                    listener.room(RoomEvent::MyShare(MyShare::Off));
                }
            }
            if let Some(j) = joined.as_mut() {
                if j.failed() {
                    break Err(End::Media);
                }
                self.opened.store(j.opened(), Ordering::SeqCst);
                if let Err(e) = pool.tick(signal) {
                    break Err(e);
                }
                if heard_at.elapsed() >= SPEAKER_TICK {
                    heard_at = Instant::now();
                    let now = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                    let levels = j.levels();
                    let speaking = speakers.tick(&levels, now);
                    *self.levels.lock().unwrap_or_else(|e| e.into_inner()) = levels;
                    let mine = j.mic_level();
                    if mine.is_some() {
                        *self.mic_level.lock().unwrap_or_else(|e| e.into_inner()) = mine;
                    }
                    if let Some((active, recent)) = speaking {
                        listener.room(RoomEvent::Speakers { active, recent });
                    }
                }
            }
            let wait = match talk.file_rest() {
                Rest::Idle => POLL,
                Rest::For(ms) => POLL.min(Duration::from_millis(ms)),
                // The shell has file bytes to bring: whichever comes first,
                // those or a message.
                Rest::Shell => {
                    let asks = self.file_asks();
                    let _ = self
                        .file_asked
                        .wait_timeout_while(asks, SHELL_WAIT, |a| a.is_empty());
                    Duration::ZERO
                }
            };
            let m = match signal.recv(wait) {
                Ok(m) => m,
                Err(NetError::Timeout) => continue,
                // A pooled request refused for its timing is dropped and
                // asked again later, never an end (app.js poolRefused).
                Err(NetError::Server { error, .. }) if error.starts_with("page ") => continue,
                // A share-start refused: the share comes off the sender and
                // the call goes on (app.js shareRefused). no-media-slot is
                // a share refusal only while a share is in hand.
                Err(NetError::Server { code, .. })
                    if MyShare::refusal(&code).is_some()
                        && (code != "no-media-slot"
                            || joined.as_ref().is_some_and(|j| j.sharing_screen())) =>
                {
                    if let Some(j) = joined.as_mut() {
                        let _ = j.share(None);
                    }
                    if let Some(refusal) = MyShare::refusal(&code) {
                        listener.room(RoomEvent::MyShare(refusal));
                    }
                    continue;
                }
                Err(NetError::Server { error, .. }) if error.starts_with("bridge-token ") => {
                    pool.want = pool.bridge.is_none();
                    continue;
                }
                // The host's Add is out but no Welcome will follow: the leaf
                // goes (app.js hostWelcomeRefused).
                Err(NetError::Server {
                    code, client_id, ..
                }) if host.is_some() && (code == "room-full" || code == "welcome-target-gone") => {
                    if let Some(h) = host.as_deref_mut() {
                        let mut send = |m: &Message| host_send(room, signal, m);
                        if h.remove(mls, &mut send, &client_id)? {
                            epoch!(true);
                        }
                    }
                    continue;
                }
                // A directive the server refused (app.js directiveRefused):
                // a co-host's refused answer frees its row.
                Err(NetError::Server {
                    code, client_id, ..
                }) if matches!(
                    code.as_str(),
                    "spotlight-full" | "directive-target" | "not-moderator" | "waiting-full"
                ) =>
                {
                    if knocks.free(Some(&client_id)) {
                        listener.room(RoomEvent::Knocks(knocks.waiting()));
                    }
                    continue;
                }
                // A Together action in a free room: room rules, Let speak or
                // a seat picture. The room goes on; the shell says why.
                Err(NetError::Server { code, .. }) if code == CODE_NEEDS_PAID_ROOM => {
                    listener.room(RoomEvent::NeedsPaidRoom);
                    continue;
                }
                // The host's notes came too fast: the room goes on (app.js
                // directiveRefused).
                Err(NetError::Server { code, .. }) if code == "door-note-rate" => {
                    listener.room(RoomEvent::DoorNoteRefused);
                    continue;
                }
                Err(e) => break Err(net_end(e)),
            };
            match m.kind.as_str() {
                TYPE_MLS_COMMIT => {
                    if let Some(removal) = room.on_commit(mls, &m)? {
                        epoch!(removal);
                    }
                }
                TYPE_MEETING_ENDED => break Ok(End::Ended),
                // The socket closes next; the guest knocks again with it.
                TYPE_RETURNED if host.is_none() && !m.return_pass.is_empty() => {
                    *self.returned() = Some(m.return_pass.clone());
                }
                TYPE_KNOCK => {
                    let door = host.is_some() || self.moderating.load(Ordering::SeqCst);
                    if door && knocks.on_knock(p, &m) {
                        listener.room(RoomEvent::Knocks(knocks.waiting()));
                    }
                }
                TYPE_KNOCK_WITHDRAWN => {
                    if knocks.withdrawn(&m) {
                        listener.room(RoomEvent::Knocks(knocks.waiting()));
                    }
                }
                // The peephole: the host's and a co-host's (app.js onPeek).
                TYPE_PEEK => {
                    let door = host.is_some() || self.moderating.load(Ordering::SeqCst);
                    if door && knocks.on_peek(p, &m) {
                        listener.room(RoomEvent::Knocks(knocks.waiting()));
                    }
                }
                // The host's note, as the server now holds it.
                TYPE_DOOR_NOTE if host.is_some() => {
                    listener.room(RoomEvent::DoorNote(knocks.note(p, &m)));
                }
                TYPE_INVITE_LIST_RESP => {
                    if let Some(h) = host.as_deref() {
                        listener.room(RoomEvent::Invites(h.invite_rows(&m)));
                    }
                }
                TYPE_INVITE_CREATED | TYPE_INVITE_REVOKED | TYPE_INVITE_ROTATED => {
                    if let Some(h) = host.as_deref_mut() {
                        let mut send = |m: &Message| signal.send(m).map_err(net_end);
                        if let Some(link) = h.on_invite(&mut send, &m)? {
                            listener.room(RoomEvent::Invite(link));
                        }
                    }
                }
                // The names go out once the newcomer is a member to read them.
                TYPE_MEMBER_JOINED => {
                    if let Some(h) = host.as_deref() {
                        talk.vouch(io!(), &h.names);
                    } else {
                        room.present.insert(m.client_id.clone());
                        if !m.admin.is_empty() {
                            room.admin.clone_from(&m.admin);
                        }
                    }
                }
                // Departures are host-committed Removes (spec 3.6).
                TYPE_MEMBER_LEFT => {
                    if let Some(h) = host.as_deref_mut() {
                        let mut send = |m: &Message| host_send(room, signal, m);
                        if h.remove(mls, &mut send, &m.client_id)? {
                            epoch!(true);
                            talk.vouch(io!(), &h.names);
                        }
                    } else {
                        room.present.remove(&m.client_id);
                        if !m.admin.is_empty() {
                            room.admin.clone_from(&m.admin);
                        }
                        remove_departed!();
                    }
                }
                TYPE_OFFER => {
                    if let Some(j) = joined.as_mut() {
                        let sdp = j.answer(&m.sdp).map_err(|()| End::Media)?;
                        let answer = Message {
                            sdp,
                            ..Message::of(TYPE_ANSWER)
                        };
                        signal.send(&answer).map_err(net_end)?;
                    }
                }
                TYPE_BRIDGE_TOKEN if joined.is_some() => pool.on_token(signal, &m.token)?,
                TYPE_CHAT => talk.on_chat(io!(), &m),
                TYPE_CHAT_REFUSED => talk.on_refused(io!(), &m),
                TYPE_SEAT_IMAGE => talk.on_seat_image(io!(), &m),
                TYPE_SEAT_IMAGE_REFUSED => talk.on_seat_refused(&m),
                TYPE_DIRECT => talk.on_direct(io!(), &m)?,
                TYPE_DIRECT_REFUSED => talk.on_direct_refused(io!(), &m),
                TYPE_FILE => talk.on_file(io!(), &m)?,
                TYPE_FILE_REFUSED => talk.on_file_refused(&m),
                TYPE_PAGE_MAP => {
                    if let Some(j) = joined.as_mut() {
                        j.page_map(&m.slots, client_id);
                    }
                }
                TYPE_HOST_DIRECTIVE => {
                    let Some(d) = m.directive.as_ref() else {
                        continue;
                    };
                    // A co-host's answer to a knock, relayed: the host acts
                    // through its own Let in or Not today (app.js relayedAnswer).
                    if host.is_some() && m.from != client_id && directives.is_moderator(&m.from) {
                        let ask = |a| HostAsk::Answer(d.target.clone(), a);
                        match d.action.as_str() {
                            "admit_guest" => self.asks().push(ask(Answer::LetIn)),
                            "deny_guest" => self.asks().push(ask(Answer::Deny)),
                            "admit_all" => self.asks().push(HostAsk::AdmitAll),
                            _ => {}
                        }
                    }
                    let was_covered = directives.state().covered;
                    match directives.directive(&m.from, d) {
                        Directed::MuteMe => self.turn_off(false, true, OffBy::Host, listener),
                        Directed::Changed => {
                            listener.room(RoomEvent::Room(directives.state()));
                            let covered = directives.state().covered && !was_covered;
                            self.follow_rules(directives, client_id, covered, listener);
                            roles!();
                        }
                        Directed::Nothing => {}
                    }
                }
                TYPE_HOST_DEPARTED => {
                    if directives.host_departed() {
                        listener.room(RoomEvent::Room(directives.state()));
                        roles!();
                    }
                    if host.is_none() {
                        room.host_gone = true;
                        remove_departed!();
                    }
                }
                TYPE_SHARE_STATE if member_id(&m.client_id) => {
                    let id = &m.client_id;
                    let was = sharers.clone();
                    sharers.retain(|s| s != id);
                    if m.sharing == Some(true) {
                        sharers.push(id.clone());
                    }
                    if id == client_id {
                        if m.sharing == Some(true) {
                            listener.room(RoomEvent::MyShare(MyShare::On));
                        } else if joined.as_ref().is_some_and(|j| j.sharing_screen()) {
                            // The server freed the slot unasked: no share-stop.
                            if let Some(j) = joined.as_mut() {
                                let _ = j.share(None);
                            }
                            listener.room(RoomEvent::MyShare(MyShare::Off));
                        }
                    }
                    if sharers != was {
                        if let Some(j) = joined.as_mut() {
                            j.sharing(&sharers);
                        }
                        if wants_video {
                            pool.constraints = Some(ask(mls, &sharers));
                        }
                        let others = sharers
                            .iter()
                            .filter(|s| *s != client_id)
                            .cloned()
                            .collect();
                        listener.room(RoomEvent::Sharing(others));
                    }
                }
                _ => {}
            }
        };
        if let Some(bridge) = pool.bridge.take() {
            bridge.close();
        }
        result
    }

    /// Turns off what the room's rules hold off (app.js `applyRules`), and,
    /// when the room was just `covered`, the camera and the mic. The host and
    /// co-hosts are not bound by the rules; a guest the host let speak may
    /// keep the mic on. A rule that asks for something on only asks: the
    /// session never turns a camera or mic on.
    fn follow_rules(
        &self,
        directives: &Directives,
        client_id: &str,
        covered: bool,
        listener: &mut dyn Listener,
    ) {
        if covered {
            self.turn_off(true, true, OffBy::Cover, listener);
            return;
        }
        if directives.is_moderator(client_id) {
            return;
        }
        let s = directives.state();
        let speaker = s.speakers.iter().any(|id| id == client_id);
        self.turn_off(
            s.rules.camera == Rule::Off,
            s.rules.mic == Rule::Off && !speaker,
            OffBy::Rules,
            listener,
        );
    }

    /// After a call starts: with no sound device the mic goes off and stays
    /// off for this call, and the shell hears why.
    fn found_sound(&self, joined: &Joined, listener: &mut dyn Listener) {
        let none = joined.no_sound();
        self.no_sound.store(none, Ordering::SeqCst);
        if none {
            let (camera, _) = self.devices();
            self.set_devices(camera, false);
            listener.room(RoomEvent::NoSound);
        }
    }

    /// Turns the camera and the mic off where asked and on now, and tells
    /// the shell which it turned off.
    fn turn_off(&self, camera: bool, mic: bool, by: OffBy, listener: &mut dyn Listener) {
        let (camera_on, mic_on) = self.devices();
        let (camera, mic) = (camera && camera_on, mic && mic_on);
        if camera || mic {
            self.set_devices(camera_on && !camera, mic_on && !mic);
            listener.room(RoomEvent::TurnedOff { camera, mic, by });
        }
    }

    /// This guest's next peek through the peephole (app.js `sendPeek`).
    fn peek(&self, p: &dyn cloche_primitives::Primitives, door: &mut GuestDoor) -> Option<Message> {
        let (camera, mic) = self.devices();
        let preview_off = self.preview_off.load(Ordering::SeqCst);
        let image = if camera && !preview_off {
            self.peek_image
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        } else {
            None
        };
        door.peek(
            p,
            &Showing {
                camera,
                mic,
                preview_off,
                image: image.as_deref(),
            },
        )
    }
}

/// The receiver's bridge channel (app.js `openBridge`, `askBridgeToken`).
/// meet-signal fills a pooled offer's receive slots from the source maps it
/// reads on this channel, so without it no one is heard.
struct Pool {
    origin: String,
    bridge: Option<Bridge>,
    page_sent: bool,
    /// A token is wanted: the channel closed, or a request was refused.
    want: bool,
    asked_at: Option<Instant>,
    failures: u32,
    /// The ReceiverVideoConstraints to keep on the channel, and the last sent
    /// on this one. None asks for no video: the bridge sends none until asked.
    constraints: Option<String>,
    sent: Option<String>,
}

impl Pool {
    fn new(origin: &str) -> Self {
        Self {
            origin: origin.to_owned(),
            bridge: None,
            page_sent: false,
            want: false,
            asked_at: None,
            failures: 0,
            constraints: None,
            sent: None,
        }
    }

    /// A token arrived: say the page size once, then open the channel unless
    /// one is open.
    fn on_token(&mut self, signal: &mut Signal, token: &str) -> Result<(), End> {
        self.asked_at = Some(Instant::now());
        if !self.page_sent {
            self.page_sent = true;
            signal.send(&Message::of(TYPE_PAGE)).map_err(net_end)?;
        }
        if self.bridge.is_some() || token.is_empty() {
            return Ok(());
        }
        match Bridge::open(&self.origin, token) {
            Ok(bridge) => {
                self.bridge = Some(bridge);
                self.failures = 0;
                self.sent = None;
            }
            Err(_) => {
                self.failures += 1;
                self.want = true;
            }
        }
        Ok(())
    }

    /// Keeps the channel read and its constraints current, and asks for a
    /// token when one is wanted.
    fn tick(&mut self, signal: &mut Signal) -> Result<(), End> {
        if let Some(bridge) = self.bridge.as_mut() {
            let stale = self.constraints.is_some() && self.sent != self.constraints;
            let sent = match &self.constraints {
                Some(c) if stale => bridge.send(c).is_ok(),
                _ => true,
            };
            if sent && stale {
                self.sent = self.constraints.clone();
            }
            if !sent || bridge.drain().is_err() {
                self.bridge = None;
                self.want = true;
            }
        }
        let spaced = self
            .asked_at
            .is_none_or(|t| t.elapsed() >= BRIDGE_TOKEN_SPACING);
        if self.want && spaced && self.failures < BRIDGE_MAX_FAILURES {
            self.want = false;
            self.asked_at = Some(Instant::now());
            signal
                .send(&Message::of(TYPE_BRIDGE_TOKEN))
                .map_err(net_end)?;
        }
        Ok(())
    }
}

/// A member's client id as the bridge names its sources (app.js
/// `bridgeConstraints`).
fn member_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// ReceiverVideoConstraints (app.js `bridgeConstraints`): every source off by
/// default, then the camera of each other member, in roster order, up to one
/// page. A native shell has no tile layout yet, so every camera is on show.
fn bridge_constraints(members: &[String], sharers: &[String], self_id: &str) -> String {
    let mut cameras: Vec<&str> = Vec::new();
    for id in members {
        if id != self_id && member_id(id) && !cameras.contains(&id.as_str()) {
            cameras.push(id);
        }
    }
    let mut constraints: Vec<String> = cameras
        .iter()
        .take(POOL_CAMERA_SOURCES)
        .map(|id| format!(r#""{id}-v0":{{"maxHeight":{POOL_CAMERA_HEIGHT}}}"#))
        .collect();
    // Only a member's share: a slot holder no longer in the group is no one's.
    constraints.extend(
        sharers
            .iter()
            .filter(|id| cameras.contains(&id.as_str()))
            .take(POOL_SHARE_SOURCES)
            .map(|id| format!(r#""{id}-v1":{{"maxHeight":{POOL_SHARE_HEIGHT}}}"#)),
    );
    format!(
        r#"{{"colibriClass":"ReceiverVideoConstraints","defaultConstraints":{{"maxHeight":0}},"constraints":{{{}}}}}"#,
        constraints.join(",")
    )
}

/// What a pooled receive video mid shows (app.js `tileLabel`): its owner's
/// camera, or `<owner>.share` on a share mid. None for any other mid, for
/// this member's own, and for an owner that is not a member id.
#[cfg_attr(not(feature = "media"), allow(dead_code))]
fn video_label(mid: &str, owner: &str, self_id: &str) -> Option<String> {
    let digits = |n: &str| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
    let index = mid.strip_suffix('v')?;
    if owner == self_id || !member_id(owner) {
        return None;
    }
    if index.strip_prefix('r').is_some_and(digits) {
        Some(owner.to_owned())
    } else if index.strip_prefix('s').is_some_and(digits) {
        Some(format!("{owner}.share"))
    } else {
        None
    }
}

/// The member on a pooled receive audio mid (`r<n>a`), as app.js
/// `tileLabel` names an audio tile. Share sound (`s<n>a`) is no one's voice.
#[cfg_attr(not(feature = "media"), allow(dead_code))]
fn voice_label(mid: &str, owner: &str, self_id: &str) -> Option<String> {
    let index = mid.strip_suffix('a')?.strip_prefix('r')?;
    let digits = !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit());
    (digits && owner != self_id && member_id(owner)).then(|| owner.to_owned())
}

/// Where a commit's sequence number falls against the last one applied.
#[derive(Debug, PartialEq, Eq)]
enum Order {
    /// Already covered (by the Welcome or an earlier commit): skip it.
    Seen,
    Next,
    /// A gap, or no valid number at all.
    Gap,
}

fn order(last: u64, seq: u64) -> Order {
    if seq == 0 {
        Order::Gap
    } else if seq <= last {
        Order::Seen
    } else if last.checked_add(1) == Some(seq) {
        Order::Next
    } else {
        Order::Gap
    }
}

/// The guest's place in the room's commit order (app.js `applyCommit`).
struct Room {
    group_id: Vec<u8>,
    last_seq: u64,
    /// Senders whose commit the policy refused. They merged it on their own
    /// side, so their later traffic fails here and is dropped instead of
    /// ending the session; the envelope's `from` names them.
    forked: HashSet<String>,
    /// This member: the host's own commits come back merged already.
    own: String,
    /// The host's own commits the server has not echoed yet, oldest first.
    sent: VecDeque<String>,
    /// A guest's view of who the server has in the room (app.js
    /// `state.members`), the server's admin hint, and whether the host's seat
    /// has ended: what a guest needs to remove a host who left (ruling k).
    present: HashSet<String>,
    admin: String,
    host_gone: bool,
}

/// The host's send: a commit is kept until the server echoes it, as the group
/// here has moved on with it already.
fn host_send(room: &mut Room, signal: &mut Signal, m: &Message) -> Result<(), End> {
    if m.kind == TYPE_MLS_COMMIT {
        room.sent.push_back(m.data.clone());
    }
    signal.send(m).map_err(net_end)
}

impl Room {
    fn new(group_id: Vec<u8>, last_seq: u64, own: &str) -> Self {
        Self {
            group_id,
            last_seq,
            forked: HashSet::new(),
            own: own.to_owned(),
            sent: VecDeque::new(),
            present: HashSet::new(),
            admin: String::new(),
            host_gone: false,
        }
    }

    /// The leaves a guest admin removes once the host's seat has ended (app.js
    /// `guestRemoveDeparted`): every leaf but its own whose member the server
    /// no longer has. Nothing while the host is still in the group and its
    /// seat holds: a bare member-left never removes the host.
    fn departed(&self, host_key: &[u8], members: &[cloche_mls::Member]) -> Vec<u32> {
        if self.admin != self.own {
            return Vec::new();
        }
        let host_here = members.iter().any(|m| m.signature_key == host_key);
        if !self.host_gone && host_here {
            return Vec::new();
        }
        members
            .iter()
            .filter(|m| {
                let id = String::from_utf8_lossy(&m.identity);
                id != self.own && !self.present.contains(id.as_ref())
            })
            .map(|m| m.index)
            .collect()
    }

    /// The host is back, and the server has ordered commits up to `seq`. Only
    /// the host commits while its seat is held, so those past `last_seq` are
    /// its own. The rest of what it sent never arrived: the answer, to send
    /// again in the same order, or the room would stay an epoch behind it.
    fn reclaimed(&mut self, seq: u64) -> Result<Vec<String>, End> {
        let arrived = seq
            .checked_sub(self.last_seq)
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| *n <= self.sent.len())
            .ok_or(End::OutOfStep)?;
        self.sent.drain(..arrived);
        self.last_seq = seq;
        Ok(self.sent.iter().cloned().collect())
    }

    /// Applies the next commit. `Some(removal)` when the group moved to a new
    /// epoch, whose media key must be installed.
    fn on_commit(
        &mut self,
        mls: &mut cloche_mls::Client,
        m: &Message,
    ) -> Result<Option<bool>, End> {
        match order(self.last_seq, m.seq) {
            Order::Seen => return Ok(None),
            Order::Gap => return Err(End::OutOfStep),
            Order::Next => {}
        }
        if m.from == self.own {
            self.last_seq = m.seq;
            self.sent.pop_front();
            return Ok(None);
        }
        let data = unb64_vec(&m.data, MAX_MLS).ok_or(End::OutOfStep)?;
        let applied = mls.apply_commit(&self.group_id, &data);
        self.last_seq = m.seq;
        match applied {
            Ok(Applied::Done) => Ok(None),
            Ok(Applied::Merged { removal }) => Ok(Some(removal)),
            Ok(Applied::Refused(_)) => {
                self.forked.insert(m.from.clone());
                Ok(None)
            }
            Ok(Applied::Removed) => Err(End::Removed),
            Err(_) if self.forked.contains(&m.from) => Ok(None),
            Err(_) => Err(End::OutOfStep),
        }
    }
}

/// A visit that ended because the line went, not by anyone's word: the
/// network failed, or the server closed it with no reason the guest is told.
fn dropped_line(end: Result<End, End>) -> bool {
    matches!(end, Err(End::Network | End::Closed) | Ok(End::Closed))
}

fn net_end(e: NetError) -> End {
    match e {
        // A moderator's See them out (meet-signal closeRemoved).
        NetError::Closed(r) if r == "removed-by-host" => End::Removed,
        // The door refused the guest's invite or return pass: the same end
        // as a knock the server refused for it, as app.js shows one card.
        NetError::Closed(r) if r == DOOR_REFUSED => End::Server(ServerOutcome::InviteInvalid),
        // Every seat is taken (meet-signal refuseTaken), still so after the
        // door's retries: the same end as a knock the server answered full,
        // so the guest is told the room is full, not that the line dropped.
        NetError::Closed(r) if r == ROOM_FULL => End::Server(ServerOutcome::Full),
        NetError::Closed(_) => End::Closed,
        NetError::PassRequired => End::PassRequired,
        NetError::TokenRefused(r) => End::HostToken(r),
        _ => End::Network,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_lost_line_knocks_again() {
        assert!(dropped_line(Err(End::Network)));
        assert!(dropped_line(Err(End::Closed)));
        assert!(dropped_line(Ok(End::Closed)));
        for end in [
            End::Left,
            End::Removed,
            End::Ended,
            End::Media,
            End::OutOfStep,
            End::Server(ServerOutcome::Full),
            End::Host(Decision::NotNow),
        ] {
            assert!(!dropped_line(Ok(end)), "{end:?}");
            assert!(!dropped_line(Err(end)), "{end:?}");
        }
    }

    #[test]
    fn a_guest_admin_removes_the_departed_host_only_once_its_seat_ends() {
        let leaf = |index: u32, id: &str, key: u8| cloche_mls::Member {
            index,
            identity: id.as_bytes().to_vec(),
            signature_key: vec![key; 32],
        };
        let members = vec![
            leaf(0, "h", 1),
            leaf(1, "me", 2),
            leaf(2, "b", 3),
            leaf(3, "c", 4),
        ];
        let mut room = Room::new(b"r".to_vec(), 4, "me");
        room.present = ["me", "b"].map(String::from).into_iter().collect();
        // Not the admin: never.
        room.admin = "b".into();
        room.host_gone = true;
        assert!(room.departed(&[1; 32], &members).is_empty());
        // The admin, but the host's seat still holds and its leaf is here.
        room.admin = "me".into();
        room.host_gone = false;
        assert!(room.departed(&[1; 32], &members).is_empty());
        // The seat ended: the host and everyone else gone, never this member.
        room.host_gone = true;
        assert_eq!(room.departed(&[1; 32], &members), vec![0, 3]);
        // The host's leaf already left the group: the rest gone still go.
        let without_host = members[1..].to_vec();
        room.host_gone = false;
        assert_eq!(room.departed(&[1; 32], &without_host), vec![3]);
    }

    #[test]
    fn a_full_room_ends_as_full_and_other_closes_as_closed() {
        let closed = |r: &str| net_end(NetError::Closed(r.into()));
        assert_eq!(closed(ROOM_FULL), End::Server(ServerOutcome::Full));
        assert_eq!(
            closed(DOOR_REFUSED),
            End::Server(ServerOutcome::InviteInvalid)
        );
        assert_eq!(closed("removed-by-host"), End::Removed);
        assert_eq!(closed("something else"), End::Closed);
    }

    #[test]
    fn a_returning_host_sends_again_only_the_commits_that_never_arrived() {
        let mut room = Room::new(b"r".to_vec(), 4, "h");
        let sent = |room: &mut Room| room.sent.extend(["a", "b", "c"].map(str::to_owned));
        sent(&mut room);
        assert_eq!(room.reclaimed(5), Ok(vec!["b".into(), "c".into()]));
        assert_eq!((room.last_seq, room.sent.len()), (5, 2));
        // Their echoes come as ever.
        let echo = |seq| Message {
            from: "h".into(),
            seq,
            ..Message::of(TYPE_MLS_COMMIT)
        };
        let mut mls = cloche_mls::Client::new(b"h").unwrap();
        assert_eq!(room.on_commit(&mut mls, &echo(6)), Ok(None));
        assert_eq!(room.on_commit(&mut mls, &echo(7)), Ok(None));
        assert!(room.sent.is_empty());
        assert_eq!(room.reclaimed(7), Ok(vec![]));
        // More than the host sent, or fewer than it saw: not this room's order.
        assert_eq!(room.reclaimed(8), Err(End::OutOfStep));
        assert_eq!(room.reclaimed(6), Err(End::OutOfStep));
    }

    #[test]
    fn a_call_without_sound_keeps_the_mic_off() {
        let d = Door::new();
        d.no_sound.store(true, Ordering::SeqCst);
        d.set_devices(true, true);
        assert_eq!(d.devices(), (true, false));
        d.no_sound.store(false, Ordering::SeqCst);
        d.set_devices(true, true);
        assert_eq!(d.devices(), (true, true));
    }

    #[test]
    fn a_co_host_asks_only_what_a_co_host_may() {
        let d = Door::new();
        let act = |action: &str| Directive {
            action: action.to_owned(),
            target: "g".to_owned(),
            ..Directive::default()
        };
        assert!(!d.direct(act("mute_participant")), "a guest asks nothing");
        assert!(!d.admit_all());
        d.moderating.store(true, Ordering::SeqCst);
        assert!(d.direct(act("mute_participant")));
        assert!(d.direct(act("send_to_waiting")));
        assert!(!d.direct(act("lock_room")), "the host's alone");
        assert!(!d.end_for_all());
        assert!(d.answer("g", Answer::LetIn));
        assert!(
            !d.answer("g", Answer::NotNow),
            "Not now is the host's alone"
        );
        assert!(!d.answer("", Answer::Deny));
        assert!(d.admit_all());
        d.moderating.store(false, Ordering::SeqCst);
        d.hosting.store(true, Ordering::SeqCst);
        assert!(d.direct(act("lock_room")));
        assert!(d.answer("g", Answer::NotNow));
        assert_eq!(d.asks().len(), 6);
    }

    #[test]
    fn commits_run_in_the_delivery_services_order() {
        assert_eq!(order(4, 3), Order::Seen, "the Welcome covers it");
        assert_eq!(order(4, 4), Order::Seen);
        assert_eq!(order(4, 5), Order::Next);
        assert_eq!(order(4, 6), Order::Gap);
        assert_eq!(order(0, 1), Order::Next);
        assert_eq!(order(4, 0), Order::Gap, "no number is not a number");
        assert_eq!(order(u64::MAX, u64::MAX), Order::Seen);
    }

    #[test]
    fn constraints_ask_for_each_other_camera_as_the_web() {
        let members: Vec<String> = ["me", "a", "b", "a", "bad id", ""]
            .map(String::from)
            .to_vec();
        assert_eq!(
            bridge_constraints(&members, &[], "me"),
            r#"{"colibriClass":"ReceiverVideoConstraints","defaultConstraints":{"maxHeight":0},"constraints":{"a-v0":{"maxHeight":720},"b-v0":{"maxHeight":720}}}"#
        );
        assert_eq!(
            bridge_constraints(&["me".into()], &[], "me"),
            r#"{"colibriClass":"ReceiverVideoConstraints","defaultConstraints":{"maxHeight":0},"constraints":{}}"#
        );
        let many: Vec<String> = (0..12).map(|i| format!("m{i}")).collect();
        assert_eq!(
            bridge_constraints(&many, &[], "me").matches("-v0").count(),
            POOL_CAMERA_SOURCES
        );
    }

    #[test]
    fn constraints_ask_for_two_members_shares_at_1080() {
        let members: Vec<String> = ["me", "a", "b", "c"].map(String::from).to_vec();
        let sharers: Vec<String> = ["gone", "me", "c", "a", "b"].map(String::from).to_vec();
        let asked = bridge_constraints(&members, &sharers, "me");
        assert!(
            asked.ends_with(r#""c-v1":{"maxHeight":1080},"a-v1":{"maxHeight":1080}}}"#),
            "{asked}"
        );
        assert_eq!(asked.matches("-v1").count(), POOL_SHARE_SOURCES);
    }

    #[test]
    fn video_mids_are_labelled_by_their_owner() {
        assert_eq!(video_label("r0v", "alice", "me").as_deref(), Some("alice"));
        assert_eq!(video_label("r12v", "alice", "me").as_deref(), Some("alice"));
        assert_eq!(
            video_label("s1v", "alice", "me").as_deref(),
            Some("alice.share")
        );
        for mid in ["r0a", "s0a", "video", "sv", "rv", "r0vv", "x0v", "r-1v"] {
            assert_eq!(video_label(mid, "alice", "me"), None, "{mid}");
        }
        assert_eq!(video_label("r0v", "me", "me"), None, "never our own");
        assert_eq!(video_label("r0v", "a b", "me"), None);
    }

    #[test]
    fn voice_mids_are_labelled_by_their_owner_and_share_sound_by_no_one() {
        assert_eq!(voice_label("r0a", "alice", "me").as_deref(), Some("alice"));
        assert_eq!(voice_label("r12a", "alice", "me").as_deref(), Some("alice"));
        for mid in ["s0a", "r0v", "audio", "ra", "r0aa", "x0a", "r-1a"] {
            assert_eq!(voice_label(mid, "alice", "me"), None, "{mid}");
        }
        assert_eq!(voice_label("r0a", "me", "me"), None, "never our own");
        assert_eq!(voice_label("r0a", "a b", "me"), None);
    }
}
