//! The room's talk for one guest (app.js `sendChat`, `onChat`,
//! `onChatRefused`, `announceSelf`, and chatBridge.ts's hand rules): sealing
//! what this member says into `chat` frames, matching each echo, opening
//! everyone else's, and keeping who is in the room with their names, cameras,
//! mics and hands. The server relays a frame to every ready member, the
//! sender included, and numbers nothing; the sender's echo shows where its
//! frame fell. A frame sealed before another member's commit, which the
//! server ordered first, is one no one can open: a hand or a state is said
//! again, and a message is reported `crossed`.
//!
//! Memory only, for this call. One-to-one messages are in [`direct`].

mod direct;
mod files;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use rustwinui_engine::files::{FileEnvelope, FileId};
use rustwinui_engine::protocol::{b64, unb64_vec, Message, TYPE_CHAT, TYPE_SEAT_IMAGE};

use crate::files::FileEvent;
use crate::seat_image::{self, SeatImage};
use crate::talk::{self, Said};
use crate::End;

/// The server's cap on a frame's base64 (meet-signal chat.go maxChatData).
const MAX_CHAT_DATA: usize = 8192;
/// The server's cap on a seat picture frame's base64 (meet-signal
/// seatimage.go maxSeatData).
const MAX_SEAT_DATA: usize = 128 * 1024;
/// More newcomers than this at once: the picture goes to the whole room in
/// one frame rather than one frame each.
const SEAT_TO_MANY: usize = 3;
/// A refusal with no wait still waits this long (chatBridge.ts, app.js).
const DEFAULT_RETRY: Duration = Duration::from_millis(1000);
/// How long a message the server found too fast is tried again. This member's
/// states share its allowance, and each join and leave takes some.
const MESSAGE_TRIES: Duration = Duration::from_secs(15);

/// One person in the room, as the shell shows them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    /// The member's client id (its MLS identity).
    pub id: String,
    /// The name the host let them in with; for this member, its own.
    pub name: Option<String>,
    pub you: bool,
    /// The member the group's `latch_host` names.
    pub host: bool,
    /// Camera and mic as the member last said them; None until it has.
    pub camera: Option<bool>,
    pub mic: Option<bool>,
    pub hand: bool,
    /// The seat tone the member says for itself (one of [`talk::TONES`]);
    /// None until it says one, and from a client that never does.
    pub tone: Option<&'static str>,
    /// Stepped out of the call's sound: hears no one, and no one hears them.
    pub away: bool,
}

/// Why a message did not go out (MessageList.tsx's notes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Too long.
    Size,
    /// Too many too fast: try again after a moment.
    Rate,
    /// The person it was for has left the room.
    Gone,
    /// The host turned off chat for guests.
    Off,
    /// The pair with that person could not be made.
    Offline,
}

/// What happens in the room, for the shell to show.
#[derive(Debug, Clone, PartialEq)]
pub enum RoomEvent {
    /// Everyone in the room now, this member first. Sent on getting in and
    /// whenever the roster, a name, a camera, a mic or a hand changes.
    People(Vec<Person>),
    /// A message from another member, to the room or, `direct`, to this
    /// member alone (its thread is `from`). `key` is unique per message;
    /// `from_name` is the name the host vouches for, `claimed_name` the one
    /// the sender gave itself (room messages only). Both are cleaned, as is
    /// `body`.
    Message {
        key: String,
        from: String,
        from_name: Option<String>,
        claimed_name: Option<String>,
        from_host: bool,
        body: String,
        ts: f64,
        direct: bool,
    },
    /// A reaction over `from`'s tile; this member's own are shown at once.
    Reaction { from: String, emoji: &'static str },
    /// This member's room message `id` reached the room. `crossed`: a commit
    /// was ordered first, so no one could open it. Direct messages are never
    /// echoed: no news is good news for them.
    Delivered { id: u64, crossed: bool },
    /// This member's message `id`, to the room or to one person, did not go
    /// out. A room message that was only too fast is tried again first.
    Refused {
        id: u64,
        reason: Refusal,
        retry_after_ms: u64,
    },
    /// The host asks everyone to compare the room code.
    VerifyAsk,
    /// This epoch's room code, to compare aloud.
    RoomCode { epoch: u64, code: String },
    /// Who is speaking, heard in the call: the active speaker, who keeps the
    /// stage through short pauses, and everyone who spoke in the last 12 s,
    /// newest first. Sent when either changes. Never this member: its own
    /// voice is not measured.
    Speakers {
        active: Option<String>,
        recent: Vec<String>,
    },
    /// The other members sharing a screen now, in the order they began.
    /// Their share shows as the video member `<id>.share`.
    Sharing(Vec<String>),
    /// This member's own share, after `Door::share`.
    MyShare(MyShare),
    /// The host-held room state changed (the host directives).
    Room(crate::directives::RoomState),
    /// The session turned this member's camera or mic off (each true if
    /// it did), and why. The shell shows it and lets its switches follow.
    TurnedOff { camera: bool, mic: bool, by: OffBy },
    /// Host: the line to the server dropped (false), and the engine is taking
    /// the host's seat back; true once the room goes on. Nothing said
    /// meanwhile goes out.
    Line(bool),
    /// Host: the host link (`roomName.ts` `hostLinkFor`), once seated. It
    /// opens this room as its host again, so it is for this host's eyes only:
    /// zeroed when dropped, and never shown by `Debug`.
    HostLink(rustwinui_engine::invite::HostLinkText),
    /// A host link opened while people are in the room without its host
    /// (`HostPassDoor`): outside the group, the only say left is
    /// [`crate::Door::end_for_all`]; leaving keeps the room open.
    BackAsHost,
    /// Host: the room's invite link, now and after each change.
    Invite(crate::host::InviteLink),
    /// Host: every invite the room holds, newest first, once asked and
    /// after each change.
    Invites(Vec<crate::host::InviteRow>),
    /// Host: who waits at the door now, in the order they knocked.
    Knocks(Vec<crate::host::Waiting>),
    /// The host's note to the waiting room: at the door, as it stands now;
    /// to the host, as the server took it. `None`: there is none, or it did
    /// not open. Cleaned as a message body.
    DoorNote(Option<String>),
    /// At the door: about how many wait there.
    DoorCount(crate::door::DoorCount),
    /// Host: the note did not go out, as notes came too fast; wait a few
    /// seconds and try again.
    DoorNoteRefused,
    /// A member's seat picture (Together), checked against every cap but
    /// never decoded: decode it with the platform's decoder, sandboxed where
    /// it can be. `None`: they took theirs away. Never this member's own.
    SeatImage {
        from: String,
        image: Option<SeatImage>,
    },
    /// The server refused a Together action in this free room: room rules,
    /// Let speak or a seat picture. The room goes on.
    NeedsPaidRoom,
    /// Meeting notes: whether the room is paid (the server's word at
    /// joined), and whether they are on: the host's own switch, or, for
    /// everyone else, the host's sealed word in this epoch. Off until the
    /// host says otherwise, at each new epoch until it says it again, and
    /// once the host is gone. Sent on getting in and whenever any part changes.
    /// `lapsed` marks the off that only waits for the host's word in a new
    /// epoch: the host had them on in the last one and is still here. A real
    /// off (the host said so, left, or the room isn't paid) never has it.
    Notes { paid: bool, on: bool, lapsed: bool },
    /// The host asks every device to keep the room off screen captures, in a
    /// paid room only. Off until the host says on, then on through every
    /// epoch until the host says off or is gone: someone coming or going
    /// never leaves a gap. Sent only when it changes, so never while off
    /// from the start. The shell drops it when the visit ends.
    CaptureDeterrence(bool),
    /// The call found no sound device or audio service, so this member is in
    /// without sound: the mic is off and stays off ([`crate::Door::set_devices`]
    /// keeps it off), and the room is not heard. Video and messages go on.
    NoSound,
    /// File share: the switch, offers, and what each transfer does or needs.
    File(FileEvent),
}

/// Why the session turned a camera or mic off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OffBy {
    /// A moderator muted this member ("Muted by host").
    Host,
    /// The room's rules ask for it off.
    Rules,
    /// A moderator covered the room.
    Cover,
}

/// Where this member's own share stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MyShare {
    /// The room has it.
    On,
    /// Stopped, by this member or by the server.
    Off,
    /// Refused: every share slot is taken, or sharing is off on this server.
    Full,
    /// Refused: shares began too often; try again in a moment.
    Rate,
    /// Refused: the host turned off sharing for guests.
    GuestOff,
    /// Refused: the call is not up yet.
    NoMedia,
}

impl MyShare {
    /// The refusal a server error `code` names, if it refuses a share.
    pub fn refusal(code: &str) -> Option<Self> {
        match code {
            "no-share-slot" => Some(Self::Full),
            "share-rate" => Some(Self::Rate),
            "guest-share-disabled" => Some(Self::GuestOff),
            "no-media-slot" => Some(Self::NoMedia),
            _ => None,
        }
    }
}

/// Something the shell asked this member to say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Say {
    /// A sealed-ready group message: its envelope and its id for the shell.
    Message {
        id: u64,
        bytes: Vec<u8>,
    },
    /// The same, for one other member alone.
    Direct {
        id: u64,
        to: String,
        bytes: Vec<u8>,
    },
    Hand(bool),
    Reaction(&'static str),
    /// Camera and mic changed: say them again.
    Devices,
    /// Host: ask everyone to compare the room code.
    VerifyAsk,
    /// This member's seat picture changed, or went (`None`).
    SeatImage(Option<SeatImage>),
    /// Host of a paid room: meeting notes on or off. Everyone else drops it.
    Notes(bool),
    /// The same, for capture deterrence.
    CaptureDeterrence(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Message(u64),
    Hand,
    State,
    Reaction,
    VerifyAsk,
    Offer(FileId),
}

struct Pending {
    kind: Kind,
    data: String,
    /// Other members' commits accepted when it was sealed.
    foreign: u64,
}

/// A message to the room, until its echo or a final refusal.
struct Unheard {
    id: u64,
    bytes: Vec<u8>,
    since: Instant,
}

/// One member's talk in one room.
pub(crate) struct Talk {
    group_id: Vec<u8>,
    self_id: String,
    self_name: String,
    /// The seat tone this member says in its state.
    self_tone: Option<&'static str>,
    pending: Vec<Pending>,
    /// This member's messages the room has not heard, in order. One not in
    /// `pending` was refused, or waits behind one that was.
    unheard: VecDeque<Unheard>,
    foreign: u64,
    raised: bool,
    /// Say the hand or the state again at this time (after a refusal).
    hand_at: Option<Instant>,
    state_at: Option<Instant>,
    /// No message goes out before this time (after a refusal).
    message_at: Option<Instant>,
    /// The state must be said: on getting in, each epoch, a device change.
    state_due: bool,
    /// Host: the ask to compare codes must go out.
    verify_due: bool,
    names: BTreeMap<String, String>,
    cameras: HashMap<String, bool>,
    mics: HashMap<String, bool>,
    tones: HashMap<String, &'static str>,
    hands: HashSet<String>,
    /// Who said `audio: false` in their latest state.
    aways: HashSet<String>,
    members: Vec<String>,
    host_id: String,
    host_key: Vec<u8>,
    /// One-to-one pairs, by the other member's id.
    pairs: HashMap<(direct::Line, String), direct::Pair>,
    /// File share, and the words waiting to go out about it.
    files: files::FileTalk,
    /// The seat pictures (Together): this member's, and what is due of it.
    seat: Seat,
    /// The epoch the group is in, as last read.
    epoch: Option<u64>,
    /// Meeting notes: the host's own switch, and the epoch in which the host
    /// last said they are on (a host envelope without them says off).
    notes_mine: bool,
    notes_heard: Option<u64>,
    /// The [`RoomEvent::Notes`] last sent, so it goes out only on a change.
    notes_told: Option<(bool, bool, bool)>,
    /// Capture deterrence: the host's own switch, the host's last word as
    /// this member heard it, and what the shell was last told.
    capture_mine: bool,
    capture_heard: bool,
    capture_told: bool,
}

/// This member's seat picture and where its sending stands, and the
/// pictures the others sent. Pictures go out in a paid room only.
#[derive(Default)]
struct Seat {
    paid: bool,
    mine: Option<SeatImage>,
    /// Say it (or that it went) to the whole room.
    due: bool,
    /// Say it to these newcomers only.
    to: Vec<String>,
    /// Not before this time (after a `rate` refusal).
    at: Option<Instant>,
    /// The last whole-room frame not yet echoed, and the other members'
    /// commits accepted when it was sealed.
    pending: Option<(String, u64)>,
    /// What the others showed, by member.
    theirs: HashMap<String, SeatImage>,
}

/// What the talk needs from the session: the MLS group, the socket, the
/// shell's devices, and the listener.
pub(crate) struct Io<'a> {
    pub mls: &'a mut cloche_mls::Client,
    pub send: &'a mut dyn FnMut(&Message) -> Result<(), End>,
    pub devices: (bool, bool),
    /// This member stepped out of the call's sound (`Door::set_away`).
    pub away: bool,
    /// Whether chat from this member is dropped: a guest, while the host has
    /// guest chat off.
    pub silenced: &'a dyn Fn(&str) -> bool,
    pub event: &'a mut dyn FnMut(RoomEvent),
}

impl Talk {
    pub fn new(group_id: Vec<u8>, self_id: &str, self_name: &str) -> Self {
        Self {
            group_id,
            self_id: self_id.to_owned(),
            self_name: talk::neutralise_name(self_name.trim()),
            self_tone: None,
            pending: Vec::new(),
            foreign: 0,
            raised: false,
            hand_at: None,
            state_at: None,
            message_at: None,
            unheard: VecDeque::new(),
            state_due: true,
            verify_due: false,
            names: BTreeMap::new(),
            cameras: HashMap::new(),
            mics: HashMap::new(),
            tones: HashMap::new(),
            hands: HashSet::new(),
            aways: HashSet::new(),
            members: Vec::new(),
            host_id: String::new(),
            host_key: Vec::new(),
            pairs: HashMap::new(),
            files: files::FileTalk::new(self_id),
            seat: Seat::default(),
            epoch: None,
            notes_mine: false,
            notes_heard: None,
            notes_told: None,
            capture_mine: false,
            capture_heard: false,
            capture_told: false,
        }
    }

    /// Whether the room is paid, and this member's seat picture: in a paid
    /// room it goes out on getting in. Set before [`Talk::start`].
    pub fn with_seat(mut self, paid: bool, image: Option<SeatImage>) -> Self {
        self.seat.due = paid && image.is_some();
        self.seat.paid = paid;
        self.seat.mine = image;
        self
    }

    /// The seat tone this member says (one of [`talk::TONES`]; anything else
    /// says none). Set before [`Talk::start`]: it goes out with the state.
    pub fn with_tone(mut self, tone: Option<&str>) -> Self {
        self.self_tone = tone.and_then(talk::known_tone);
        self
    }

    /// In the room for the first time: the roster and the room code.
    pub fn start(&mut self, io: &mut Io) {
        self.reread(io);
    }

    /// Host: back in the room after its line dropped. What was on its way may
    /// not have arrived, which the shell hears of each message; the state, a
    /// raised hand and an ask to compare codes are said again.
    pub fn reclaimed(&mut self, event: &mut dyn FnMut(RoomEvent)) {
        for p in std::mem::take(&mut self.pending) {
            match p.kind {
                Kind::Message(id) => {
                    self.unheard.retain(|u| u.id != id);
                    event(RoomEvent::Delivered { id, crossed: true });
                }
                Kind::VerifyAsk => self.verify_due = true,
                Kind::Hand | Kind::State | Kind::Reaction | Kind::Offer(_) => {}
            }
        }
        self.state_due = true;
        self.state_at = None;
        if self.raised {
            self.hand_at = Some(Instant::now());
        }
    }

    /// Another member's commit moved the room to a new epoch: what was
    /// sealed before it can't be opened, so the state is said again, and a
    /// raised hand too, so someone just let in can read it.
    pub fn on_epoch(&mut self, io: &mut Io) {
        self.foreign += 1;
        self.state_due = true;
        if self.raised {
            self.hand_at = Some(Instant::now());
        }
        let before: HashSet<String> = self.members.iter().cloned().collect();
        self.reread(io);
        // Whoever just came in has not seen this member's picture.
        if self.seat.paid && self.seat.mine.is_some() {
            let new = self
                .members
                .iter()
                .filter(|id| **id != self.self_id && !before.contains(*id))
                .cloned();
            self.seat.to.extend(new);
        }
    }

    /// Roster, host and room code as the group stands now.
    fn reread(&mut self, io: &mut Io) {
        if let Ok((key, id)) = io.mls.latch_host(&self.group_id) {
            // The last word was another host's.
            self.capture_heard &= key == self.host_key;
            self.host_key = key;
            self.host_id = String::from_utf8(id).unwrap_or_default();
        }
        self.members = io
            .mls
            .members(&self.group_id)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|m| String::from_utf8(m.identity).ok())
            .collect();
        let here: HashSet<&String> = self.members.iter().collect();
        self.hands.retain(|id| here.contains(id));
        self.cameras.retain(|id, _| here.contains(id));
        self.mics.retain(|id, _| here.contains(id));
        self.seat.theirs.retain(|id, _| here.contains(id));
        self.seat.to.retain(|id| here.contains(id));
        self.drop_gone_pairs(io);
        // A host gone takes its word along: one who comes back says it anew.
        self.capture_heard &= self.members.contains(&self.host_id);
        self.epoch = io.mls.epoch(&self.group_id);
        if let (Some(epoch), Some(code)) = (
            self.epoch,
            io.mls
                .epoch_authenticator(&self.group_id)
                .and_then(|a| talk::room_code(&a)),
        ) {
            (io.event)(RoomEvent::RoomCode { epoch, code });
        }
        self.files_roster();
        self.people(io);
        self.tell_notes(io);
        self.tell_capture(io);
    }

    /// Whether meeting notes are on: only in a paid room; for the host its
    /// own switch, for everyone else the host's word in this epoch while the
    /// host is here.
    fn notes_on(&self) -> bool {
        if !self.seat.paid {
            return false;
        }
        if self.self_id == self.host_id {
            return self.notes_mine;
        }
        self.epoch.is_some()
            && self.notes_heard == self.epoch
            && self.members.contains(&self.host_id)
    }

    /// Whether notes are off only until the host says them again: a guest in
    /// a paid room, the host still here, and its last word (on) from an older
    /// epoch than this one.
    fn notes_lapsed(&self) -> bool {
        self.seat.paid
            && self.self_id != self.host_id
            && self.members.contains(&self.host_id)
            && self.notes_heard.is_some()
            && self.notes_heard != self.epoch
    }

    /// Whether the room is to be kept off screen captures: only in a paid
    /// room; for the host its own switch, for everyone else the host's last
    /// word while the host is here, whichever epoch it was said in.
    fn capture_on(&self) -> bool {
        self.seat.paid
            && if self.self_id == self.host_id {
                self.capture_mine
            } else {
                self.capture_heard
            }
    }

    fn tell_capture(&mut self, io: &mut Io) {
        let on = self.capture_on();
        if self.capture_told != on {
            self.capture_told = on;
            (io.event)(RoomEvent::CaptureDeterrence(on));
        }
    }

    fn tell_notes(&mut self, io: &mut Io) {
        let now = (self.seat.paid, self.notes_on(), self.notes_lapsed());
        if self.notes_told != Some(now) {
            self.notes_told = Some(now);
            (io.event)(RoomEvent::Notes {
                paid: now.0,
                on: now.1,
                lapsed: now.2,
            });
        }
    }

    fn people(&self, io: &mut Io) {
        let (camera, mic) = io.devices;
        let mut people = vec![Person {
            id: self.self_id.clone(),
            name: (!self.self_name.is_empty()).then(|| self.self_name.clone()),
            you: true,
            host: self.self_id == self.host_id,
            camera: Some(camera),
            mic: Some(mic),
            hand: self.raised,
            tone: self.self_tone,
            away: io.away,
        }];
        for id in self.members.iter().filter(|id| **id != self.self_id) {
            people.push(Person {
                id: id.clone(),
                name: self.names.get(id).cloned(),
                you: false,
                host: *id == self.host_id,
                camera: self.cameras.get(id).copied(),
                mic: self.mics.get(id).copied(),
                hand: self.hands.contains(id),
                tone: self.tones.get(id).copied(),
                away: self.aways.contains(id),
            });
        }
        (io.event)(RoomEvent::People(people));
    }

    /// Seals and sends one envelope. False when it could not go out.
    fn seal(&mut self, io: &mut Io, kind: Kind, bytes: &[u8]) -> Result<bool, End> {
        let Ok(sealed) = io.mls.create_app_message(&self.group_id, bytes) else {
            return Ok(false);
        };
        let data = b64(&sealed);
        if data.len() > MAX_CHAT_DATA {
            return Ok(false);
        }
        (io.send)(&Message {
            data: data.clone(),
            ..Message::of(TYPE_CHAT)
        })?;
        self.pending.push(Pending {
            kind,
            data,
            foreign: self.foreign,
        });
        Ok(true)
    }

    fn on_its_way(&self, id: u64) -> bool {
        self.pending.iter().any(|p| p.kind == Kind::Message(id))
    }

    /// Seals an unheard message in the epoch the room is in now, and sends it.
    fn send_message(&mut self, io: &mut Io, id: u64) -> Result<(), End> {
        let Some(at) = self.unheard.iter().position(|u| u.id == id) else {
            return Ok(());
        };
        let bytes = self.unheard[at].bytes.clone();
        if !self.seal(io, Kind::Message(id), &bytes)? {
            self.give_up(io, id, Refusal::Size, 0);
        }
        Ok(())
    }

    fn give_up(&mut self, io: &mut Io, id: u64, reason: Refusal, retry_after_ms: u64) {
        self.unheard.retain(|u| u.id != id);
        (io.event)(RoomEvent::Refused {
            id,
            reason,
            retry_after_ms,
        });
    }

    /// The messages that wait after a refusal: one at a time, so they stay in
    /// order. One tried for long enough is given up.
    fn tick_messages(&mut self, io: &mut Io) -> Result<(), End> {
        while let Some((id, since)) = self.unheard.front().map(|u| (u.id, u.since)) {
            if self.on_its_way(id) {
                return Ok(());
            }
            if since.elapsed() >= MESSAGE_TRIES {
                self.give_up(io, id, Refusal::Rate, DEFAULT_RETRY.as_millis() as u64);
                continue;
            }
            if self.message_at.is_some_and(|t| t > Instant::now()) {
                return Ok(());
            }
            return self.send_message(io, id);
        }
        Ok(())
    }

    /// One thing the shell asked to say.
    pub fn say(&mut self, io: &mut Io, say: Say) -> Result<(), End> {
        match say {
            Say::Message { id, bytes } => {
                let behind = self.unheard.iter().any(|u| !self.on_its_way(u.id));
                let since = Instant::now();
                self.unheard.push_back(Unheard { id, bytes, since });
                if !behind {
                    self.send_message(io, id)?;
                }
            }
            Say::Direct { id, to, bytes } => self.say_direct(io, id, to, bytes)?,
            Say::Hand(raised) => {
                if self.seal(io, Kind::Hand, &talk::hand(raised))? {
                    self.hand_at = None;
                    self.raised = raised;
                    self.people(io);
                }
            }
            Say::Reaction(emoji) => {
                if let Some(bytes) = talk::reaction(emoji) {
                    // A reaction is never said again: a lost one is just gone.
                    if self.seal(io, Kind::Reaction, &bytes)? {
                        (io.event)(RoomEvent::Reaction {
                            from: self.self_id.clone(),
                            emoji,
                        });
                    }
                }
            }
            Say::Devices => {
                self.state_due = true;
                self.people(io);
            }
            // Everyone drops an ask that is not the host's.
            Say::VerifyAsk => self.verify_due = self.self_id == self.host_id,
            // The room hears the switch in the host's state, said again now.
            Say::Notes(on) => {
                if self.seat.paid && self.self_id == self.host_id {
                    self.notes_mine = on;
                    self.state_due = true;
                    self.tell_notes(io);
                }
            }
            Say::CaptureDeterrence(on) => {
                if self.seat.paid && self.self_id == self.host_id {
                    self.capture_mine = on;
                    self.state_due = true;
                    self.tell_capture(io);
                }
            }
            Say::SeatImage(image) => {
                self.seat.mine = image;
                self.seat.due = self.seat.paid;
                self.seat.to.clear();
            }
        }
        Ok(())
    }

    /// Seals this member's seat envelope, to the room or to one member. False
    /// when it could not go out.
    fn seal_seat(&mut self, io: &mut Io, to: Option<&str>) -> Result<bool, End> {
        let bytes = seat_image::envelope(self.seat.mine.as_ref());
        let Ok(sealed) = io.mls.create_app_message(&self.group_id, &bytes) else {
            return Ok(false);
        };
        let data = b64(&sealed);
        if data.len() > MAX_SEAT_DATA {
            return Ok(false);
        }
        (io.send)(&Message {
            data: data.clone(),
            to: to.unwrap_or_default().to_owned(),
            ..Message::of(TYPE_SEAT_IMAGE)
        })?;
        if to.is_none() {
            self.seat.pending = Some((data, self.foreign));
        }
        Ok(true)
    }

    /// Says the seat picture where it is due: the whole room, or each
    /// newcomer (the room again when many came at once).
    fn tick_seat(&mut self, io: &mut Io) -> Result<(), End> {
        if !self.seat.paid || self.seat.at.is_some_and(|t| t > Instant::now()) {
            return Ok(());
        }
        self.seat.at = None;
        if self.seat.to.len() > SEAT_TO_MANY {
            self.seat.due = true;
        }
        if self.seat.due {
            self.seat.to.clear();
            if self.seal_seat(io, None)? {
                self.seat.due = false;
            }
            return Ok(());
        }
        for to in std::mem::take(&mut self.seat.to) {
            self.seal_seat(io, Some(&to))?;
        }
        Ok(())
    }

    /// A `seat-image` frame: this member's echo, or another's picture.
    pub fn on_seat_image(&mut self, io: &mut Io, m: &Message) {
        if m.data.is_empty() || !self.seat.paid {
            return;
        }
        if self
            .seat
            .pending
            .as_ref()
            .is_some_and(|(d, _)| *d == m.data)
        {
            let (_, foreign) = self.seat.pending.take().unwrap_or_default();
            // A commit came first, so no one could open it: say it again.
            if foreign != self.foreign {
                self.seat.due = true;
            }
            return;
        }
        let Some(bytes) = unb64_vec(&m.data, MAX_SEAT_DATA) else {
            return;
        };
        let Ok((data, sender)) = io.mls.open_app_message(&self.group_id, &bytes) else {
            return;
        };
        // The group's proof of who sealed it must name whom the server says.
        let Some(from) = sender.identity.and_then(|i| String::from_utf8(i).ok()) else {
            return;
        };
        if from != m.from || from == self.self_id || !self.members.contains(&from) {
            return;
        }
        let Some(image) = seat_image::open(&data) else {
            return;
        };
        let changed = match &image {
            Some(image) => {
                self.seat
                    .theirs
                    .insert(from.clone(), image.clone())
                    .as_ref()
                    != Some(image)
            }
            None => self.seat.theirs.remove(&from).is_some(),
        };
        if changed {
            (io.event)(RoomEvent::SeatImage { from, image });
        }
    }

    /// `seat-image-refused`: too fast, so the whole room hears it again after
    /// the wait. Size can't come (the picture is checked) and gone needs
    /// nothing.
    pub fn on_seat_refused(&mut self, m: &Message) {
        if m.reason != "rate" {
            return;
        }
        let wait = if m.retry_after_ms > 0 {
            Duration::from_millis(m.retry_after_ms)
        } else {
            DEFAULT_RETRY
        };
        self.seat.pending = None;
        self.seat.to.clear();
        self.seat.due = self.seat.mine.is_some() || self.seat.due;
        self.seat.at = Some(Instant::now() + wait);
    }

    /// Host: the names it let people in with, and its own, said with its
    /// state (app.js `announceSelf`) and shown on the roster.
    pub fn vouch(&mut self, io: &mut Io, names: &BTreeMap<String, String>) {
        names.clone_into(&mut self.names);
        // app.js names itself first, when it has a name, and never takes a
        // guest's entry for its own id.
        self.names.remove(&self.self_id);
        if !self.self_name.is_empty() {
            self.names
                .insert(self.self_id.clone(), self.self_name.clone());
        }
        self.state_due = true;
        self.people(io);
    }

    /// Says what is due: the state, and a hand or a message whose retry time
    /// has come. The state goes first: it carries the host's switches.
    pub fn tick(&mut self, io: &mut Io) -> Result<(), End> {
        let now = Instant::now();
        let waiting = |at: Option<Instant>| at.is_some_and(|t| t > now);
        if self.state_due && !waiting(self.state_at) {
            let (camera, mic) = io.devices;
            // The host's state carries its names, its own with them (app.js
            // `announceSelf`); too many to seal, it goes without.
            let names = (self.self_id == self.host_id).then(|| {
                let mut names = self.names.clone();
                if !self.self_name.is_empty() {
                    names.insert(self.self_id.clone(), self.self_name.clone());
                }
                names
            });
            let names = names.as_ref();
            let (tone, away) = (self.self_tone, io.away);
            // The host says its switches in every state, on or off.
            let switches = (self.self_id == self.host_id).then(|| talk::Switches {
                notes: self.notes_on(),
                capture: self.capture_on(),
                files: self.files.said_switch(),
            });
            let said = talk::state(camera, mic, tone, away, names, switches)
                .or_else(|| talk::state(camera, mic, tone, away, None, switches));
            if let Some(bytes) = said {
                if self.seal(io, Kind::State, &bytes)? {
                    self.state_due = false;
                    self.state_at = None;
                }
            }
        }
        if self.hand_at.is_some_and(|t| t <= now) {
            self.hand_at = None;
            let raised = self.raised;
            self.seal(io, Kind::Hand, &talk::hand(raised))?;
        }
        if std::mem::take(&mut self.verify_due) {
            self.seal(io, Kind::VerifyAsk, talk::VERIFY_ASK.as_bytes())?;
        }
        self.tick_messages(io)?;
        self.tick_seat(io)?;
        self.ask_due(io)?;
        self.tick_files(io)
    }

    /// A `chat` frame: our own echo, or someone else's message.
    pub fn on_chat(&mut self, io: &mut Io, m: &Message) {
        if m.data.is_empty() {
            return;
        }
        if let Some(i) = self.pending.iter().position(|p| p.data == m.data) {
            let p = self.pending.remove(i);
            let crossed = p.foreign != self.foreign;
            match p.kind {
                Kind::Message(id) => {
                    self.unheard.retain(|u| u.id != id);
                    (io.event)(RoomEvent::Delivered { id, crossed });
                }
                Kind::Hand if crossed => self.hand_at = Some(Instant::now()),
                Kind::State if crossed => self.state_due = true,
                // No one could open it: ask again in the epoch everyone is in.
                Kind::VerifyAsk if crossed => self.verify_due = true,
                Kind::Offer(fid) => self.files.echoed(fid, crossed),
                Kind::Hand | Kind::State | Kind::Reaction | Kind::VerifyAsk => {}
            }
            return;
        }
        let Some(bytes) = unb64_vec(&m.data, MAX_CHAT_DATA) else {
            return;
        };
        // From another epoch, a forked member, or not an application message: dropped.
        let Ok((data, sender)) = io.mls.open_app_message(&self.group_id, &bytes) else {
            return;
        };
        let (Some(identity), Some(key)) = (sender.identity, sender.signature_key) else {
            return;
        };
        let Ok(from) = String::from_utf8(identity) else {
            return;
        };
        let from_host = !self.host_key.is_empty() && key == self.host_key;
        match talk::parse(&data, from_host) {
            Some(Said::State {
                camera,
                mic,
                tone,
                names,
                away,
                notes,
                capture,
                files,
            }) => {
                self.cameras.insert(from.clone(), camera);
                // Each state says it anew, as the tone.
                if away {
                    self.aways.insert(from.clone());
                } else {
                    self.aways.remove(&from);
                }
                // Each state says the tone anew: one without a tone takes it away.
                match tone {
                    Some(tone) => self.tones.insert(from.clone(), tone),
                    None => self.tones.remove(&from),
                };
                if let Some(mic) = mic {
                    self.mics.insert(from, mic);
                }
                // Names count only from the host MLS proves (latch_host).
                if let (Some(names), true) = (names, from_host) {
                    self.names = names;
                }
                // So does the meeting notes switch, for the epoch it was
                // sealed in (this one: an older epoch's can't be opened).
                if from_host {
                    self.notes_heard = if notes == Some(true) {
                        self.epoch
                    } else {
                        None
                    };
                }
                // And capture deterrence, which holds until the host's next word.
                if from_host {
                    self.capture_heard = capture == Some(true);
                    self.files.heard_switch(files);
                }
                self.people(io);
                self.tell_notes(io);
                self.tell_capture(io);
            }
            Some(Said::Hand(raised)) => {
                let changed = if raised {
                    self.hands.insert(from)
                } else {
                    self.hands.remove(&from)
                };
                if changed {
                    self.people(io);
                }
            }
            Some(Said::Reaction(emoji)) => (io.event)(RoomEvent::Reaction { from, emoji }),
            // Only the host can ask the room to compare codes.
            Some(Said::VerifyAsk) if from_host => (io.event)(RoomEvent::VerifyAsk),
            Some(Said::Message { id, ts, body, name }) => {
                let key = format!("{}:{id}", hex(&key));
                (io.event)(RoomEvent::Message {
                    key,
                    from_name: self.names.get(&from).cloned(),
                    from,
                    claimed_name: name.as_deref().map(talk::neutralise_name),
                    from_host,
                    body: talk::neutralise_body(&body),
                    ts,
                    direct: false,
                });
            }
            Some(Said::VerifyAsk) => {}
            None => {
                if let Some(FileEnvelope::Offer(offer)) = FileEnvelope::parse(&data) {
                    self.offer_heard(io, &from, offer, false);
                }
            }
        }
    }

    /// `chat-refused`: the server answers frames in order and every earlier
    /// echo is matched, so the oldest pending send is the refused one.
    pub fn on_refused(&mut self, io: &mut Io, m: &Message) {
        if self.pending.is_empty() {
            return;
        }
        let p = self.pending.remove(0);
        let wait = if m.retry_after_ms > 0 {
            Duration::from_millis(m.retry_after_ms)
        } else {
            DEFAULT_RETRY
        };
        match p.kind {
            Kind::Message(id) if m.reason == "size" => {
                self.give_up(io, id, Refusal::Size, m.retry_after_ms);
            }
            // It stays in `unheard`, and goes again after the wait.
            Kind::Message(_) => self.message_at = Some(Instant::now() + wait),
            Kind::Hand => self.hand_at = Some(Instant::now() + wait),
            Kind::State => {
                self.state_due = true;
                self.state_at = Some(Instant::now() + wait);
            }
            Kind::Offer(fid) => {
                let wait = (m.reason != "size").then_some(wait);
                self.files.unsaid(fid, wait);
            }
            // The host can ask again.
            Kind::Reaction | Kind::VerifyAsk => {}
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustwinui_engine::protocol::TYPE_CHAT_REFUSED;

    const ROOM: &[u8] = b"room-talk";

    /// A host, a guest in the group, and the guest's talk.
    struct World {
        host: cloche_mls::Client,
        guest: cloche_mls::Client,
        talk: Talk,
        sent: Vec<Message>,
        events: Vec<RoomEvent>,
        devices: (bool, bool),
        away: bool,
    }

    impl World {
        fn new() -> Self {
            let mut host = cloche_mls::Client::new(b"host").unwrap();
            host.create_group(ROOM).unwrap();
            let mut guest = cloche_mls::Client::new(b"ama").unwrap();
            let w = host
                .add_member(ROOM, &guest.key_package().unwrap(), b"ama")
                .unwrap();
            guest.join_from_welcome(&w.welcome).unwrap();
            Self {
                host,
                guest,
                talk: Talk::new(ROOM.to_vec(), "ama", " Ama "),
                sent: Vec::new(),
                events: Vec::new(),
                devices: (false, true),
                away: false,
            }
        }

        fn with<R>(&mut self, f: impl FnOnce(&mut Talk, &mut Io) -> R) -> R {
            let sent = &mut self.sent;
            let events = &mut self.events;
            let mut send = |m: &Message| {
                sent.push(m.clone());
                Ok(())
            };
            let mut event = |e| events.push(e);
            let mut io = Io {
                mls: &mut self.guest,
                send: &mut send,
                devices: self.devices,
                away: self.away,
                silenced: &|_| false,
                event: &mut event,
            };
            f(&mut self.talk, &mut io)
        }

        /// The host seals `bytes` and the guest reads the frame.
        fn host_says(&mut self, bytes: &[u8]) {
            let data = b64(&self.host.create_app_message(ROOM, bytes).unwrap());
            let m = Message {
                data,
                ..Message::of(TYPE_CHAT)
            };
            self.with(|t, io| t.on_chat(io, &m));
        }

        /// The server echoes the guest's `i`th frame back to it.
        fn echo(&mut self, i: usize) {
            let m = self.sent[i].clone();
            self.with(|t, io| t.on_chat(io, &m));
        }

        fn refuse(&mut self, reason: &str, retry_after_ms: u64) {
            let m = Message {
                reason: reason.into(),
                retry_after_ms,
                ..Message::of(TYPE_CHAT_REFUSED)
            };
            self.with(|t, io| t.on_refused(io, &m));
        }

        /// What the host reads in the guest's `i`th frame.
        fn host_reads(&mut self, i: usize) -> Said {
            let bytes = unb64_vec(&self.sent[i].data, MAX_CHAT_DATA).unwrap();
            let (data, _) = self.host.open_app_message(ROOM, &bytes).unwrap();
            talk::parse(&data, false).unwrap()
        }

        fn people(&self) -> Vec<Person> {
            self.events
                .iter()
                .rev()
                .find_map(|e| match e {
                    RoomEvent::People(p) => Some(p.clone()),
                    _ => None,
                })
                .unwrap()
        }

        /// The host adds someone: the guest follows the commit.
        fn host_adds(&mut self, id: &[u8]) -> cloche_mls::Client {
            let mut c = cloche_mls::Client::new(id).unwrap();
            let add = self
                .host
                .add_member(ROOM, &c.key_package().unwrap(), id)
                .unwrap();
            self.guest.apply_commit(ROOM, &add.commit).unwrap();
            c.join_from_welcome(&add.welcome).unwrap();
            self.with(|t, io| t.on_epoch(io));
            c
        }
    }

    #[test]
    fn the_host_link_event_never_shows_the_link() {
        let pass = "AAAAAAAAAAAAAAAAAAAAAA";
        let link = rustwinui_engine::invite::host_link_for(
            "https://getcloche.app",
            "room",
            &[7; 16],
            pass,
        );
        let shown = format!("{:?}", RoomEvent::HostLink(link.clone()));
        assert_eq!(shown, "HostLink(HostLinkText(..))");
        assert!(link.as_str().ends_with(pass));
    }

    #[test]
    fn getting_in_shows_the_room_and_says_our_state() {
        let mut w = World::new();
        w.with(|t, io| t.start(io));
        let people = w.people();
        assert_eq!(people.len(), 2);
        assert_eq!(people[0].id, "ama");
        assert!(people[0].you && !people[0].host);
        assert_eq!(people[0].name.as_deref(), Some("Ama"), "trimmed");
        assert_eq!((people[0].camera, people[0].mic), (Some(false), Some(true)));
        assert!(people[1].host && people[1].name.is_none() && people[1].camera.is_none());
        assert!(w
            .events
            .iter()
            .any(|e| matches!(e, RoomEvent::RoomCode { code, .. } if code.len() == 23)));

        w.with(|t, io| t.tick(io)).unwrap();
        assert_eq!(w.sent.len(), 1);
        assert_eq!(
            w.host_reads(0),
            Said::State {
                camera: false,
                mic: Some(true),
                tone: None,
                names: None,
                away: false,
                notes: None,
                capture: None,
                files: None,
            }
        );
        w.with(|t, io| t.tick(io)).unwrap();
        assert_eq!(w.sent.len(), 1, "said once");
        w.echo(0);
        assert!(w.talk.pending.is_empty());
    }

    #[test]
    fn our_seat_tone_goes_out_with_the_state() {
        let mut w = World::new();
        w.talk.self_tone = talk::known_tone("fig");
        w.with(|t, io| t.start(io));
        assert_eq!(w.people()[0].tone, Some("fig"));
        w.with(|t, io| t.tick(io)).unwrap();
        assert!(matches!(
            w.host_reads(0),
            Said::State {
                tone: Some("fig"),
                ..
            }
        ));
        // A later state with no tone takes the host's away.
        w.host_says(&talk::state(true, true, Some("oat"), false, None, None).unwrap());
        assert_eq!(w.people()[1].tone, Some("oat"));
        w.host_says(&talk::state(true, true, None, false, None, None).unwrap());
        assert_eq!(w.people()[1].tone, None);
    }

    #[test]
    fn stepping_out_of_the_sound_goes_out_and_comes_in() {
        let mut w = World::new();
        w.away = true;
        w.with(|t, io| t.start(io));
        assert!(w.people()[0].away);
        w.with(|t, io| t.tick(io)).unwrap();
        assert!(matches!(w.host_reads(0), Said::State { away: true, .. }));
        // The host steps out, then comes back: each state says it anew.
        w.host_says(&talk::state(true, false, None, true, None, None).unwrap());
        assert!(w.people()[1].away);
        w.host_says(&talk::state(true, false, None, false, None, None).unwrap());
        assert!(!w.people()[1].away);
    }

    #[test]
    fn the_host_says_its_own_name_with_its_guests() {
        let mut w = World::new();
        std::mem::swap(&mut w.host, &mut w.guest);
        w.talk = Talk::new(ROOM.to_vec(), "host", "Hal");
        w.with(|t, io| t.start(io));
        let mut want = BTreeMap::from([("host".to_owned(), "Hal".to_owned())]);
        let said = |w: &mut World, i| match w.host_reads(i) {
            Said::State { names, .. } => names,
            _ => None,
        };
        w.with(|t, io| t.tick(io)).unwrap();
        assert_eq!(
            said(&mut w, 0).as_ref(),
            Some(&want),
            "before anyone is let in"
        );

        let guests = BTreeMap::from([("ama".to_owned(), "Ama".to_owned())]);
        w.with(|t, io| t.vouch(io, &guests));
        w.with(|t, io| t.tick(io)).unwrap();
        want.extend(guests);
        assert_eq!(said(&mut w, 1), Some(want));
        assert_eq!(w.people().len(), 2);
    }

    #[test]
    fn names_count_only_from_the_host() {
        let mut w = World::new();
        w.with(|t, io| t.start(io));
        let names = BTreeMap::from([
            ("ama".to_owned(), "Ama".to_owned()),
            ("host".to_owned(), "Hal".to_owned()),
        ]);
        w.host_says(
            &talk::state(true, false, Some("blueberry"), false, Some(&names), None).unwrap(),
        );
        let people = w.people();
        assert_eq!(people[1].name.as_deref(), Some("Hal"));
        assert_eq!(
            people[1].tone,
            Some("blueberry"),
            "the host's own seat tone"
        );
        assert_eq!((people[1].camera, people[1].mic), (Some(true), Some(false)));

        let mut bo = w.host_adds(b"bo");
        let fake = BTreeMap::from([("host".to_owned(), "Mallory".to_owned())]);
        let data = b64(&bo
            .create_app_message(
                ROOM,
                &talk::state(true, true, None, false, Some(&fake), None).unwrap(),
            )
            .unwrap());
        w.with(|t, io| {
            t.on_chat(
                io,
                &Message {
                    data,
                    ..Message::of(TYPE_CHAT)
                },
            )
        });
        let people = w.people();
        assert_eq!(people.len(), 3);
        let host = people.iter().find(|p| p.id == "host").unwrap();
        assert_eq!(host.name.as_deref(), Some("Hal"), "bo's list is dropped");
        let bo = people.iter().find(|p| p.id == "bo").unwrap();
        assert_eq!(bo.camera, Some(true), "bo's own state still counts");
    }

    #[test]
    fn the_host_names_itself_with_its_guests() {
        let mut host = cloche_mls::Client::new(b"host").unwrap();
        host.create_group(ROOM).unwrap();
        let mut guest = cloche_mls::Client::new(b"ama").unwrap();
        let w = host
            .add_member(ROOM, &guest.key_package().unwrap(), b"ama")
            .unwrap();
        guest.join_from_welcome(&w.welcome).unwrap();
        let mut talk = Talk::new(ROOM.to_vec(), "host", " Hal ");
        let mut sent = Vec::new();
        let mut events = Vec::new();
        {
            let mut send = |m: &Message| {
                sent.push(m.clone());
                Ok(())
            };
            let mut event = |e| events.push(e);
            let mut io = Io {
                mls: &mut host,
                send: &mut send,
                devices: (true, true),
                away: false,
                silenced: &|_| false,
                event: &mut event,
            };
            talk.start(&mut io);
            // A name the host was handed for its own id never stands for it.
            let names = BTreeMap::from([
                ("ama".to_owned(), "Ama".to_owned()),
                ("host".to_owned(), "Mallory".to_owned()),
            ]);
            talk.vouch(&mut io, &names);
            talk.tick(&mut io).unwrap();
        }
        let bytes = unb64_vec(&sent.last().unwrap().data, MAX_CHAT_DATA).unwrap();
        let (data, _) = guest.open_app_message(ROOM, &bytes).unwrap();
        let Said::State {
            names: Some(names), ..
        } = talk::parse(&data, true).unwrap()
        else {
            panic!("the host's state carries its names");
        };
        assert_eq!(names.get("host").map(String::as_str), Some("Hal"));
        assert_eq!(names.get("ama").map(String::as_str), Some("Ama"));
    }

    /// The last [`RoomEvent::Notes`]: (paid, on).
    fn notes(w: &World) -> (bool, bool) {
        w.events
            .iter()
            .rev()
            .find_map(|e| match e {
                RoomEvent::Notes { paid, on, .. } => Some((*paid, *on)),
                _ => None,
            })
            .unwrap()
    }

    /// Whether the last [`RoomEvent::Notes`] is only waiting for the host's word.
    fn lapsed(w: &World) -> bool {
        w.events
            .iter()
            .rev()
            .find_map(|e| match e {
                RoomEvent::Notes { lapsed, .. } => Some(*lapsed),
                _ => None,
            })
            .unwrap()
    }

    fn host_notes(w: &mut World, on: Option<bool>) {
        let switches = on.map(|notes| talk::Switches {
            notes,
            capture: false,
            files: None,
        });
        w.host_says(&talk::state(true, true, None, false, None, switches).unwrap());
    }

    /// Every [`RoomEvent::CaptureDeterrence`] so far.
    fn captures(w: &World) -> Vec<bool> {
        w.events
            .iter()
            .filter_map(|e| match e {
                RoomEvent::CaptureDeterrence(on) => Some(*on),
                _ => None,
            })
            .collect()
    }

    fn capture_state(on: bool) -> Vec<u8> {
        let switches = talk::Switches {
            notes: false,
            capture: on,
            files: None,
        };
        talk::state(true, true, None, false, None, Some(switches)).unwrap()
    }

    /// What the host's own talk sealed, as another member reads it: the last
    /// state's capture switch.
    fn last_said_capture(w: &mut World) -> Option<bool> {
        let chat = w.sent.iter().rev().find(|m| m.kind == TYPE_CHAT).unwrap();
        let bytes = unb64_vec(&chat.data, MAX_CHAT_DATA).unwrap();
        let (data, _) = w.host.open_app_message(ROOM, &bytes).unwrap();
        match talk::parse(&data, true).unwrap() {
            Said::State { capture, .. } => capture,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn only_the_host_of_a_paid_room_can_ask_for_capture_deterrence() {
        for paid in [false, true] {
            let mut w = World::new();
            std::mem::swap(&mut w.host, &mut w.guest);
            w.talk = Talk::new(ROOM.to_vec(), "host", "Hal").with_seat(paid, None);
            w.with(|t, io| t.start(io));
            w.with(|t, io| t.tick(io)).unwrap();
            assert_eq!(last_said_capture(&mut w), Some(false), "said off, always");
            w.with(|t, io| t.say(io, Say::CaptureDeterrence(true)))
                .unwrap();
            // Letting someone in has the host say its state again: whoever
            // just came hears the switch too. A free room's says off.
            w.with(|t, io| t.vouch(io, &BTreeMap::new()));
            w.with(|t, io| t.tick(io)).unwrap();
            assert_eq!(last_said_capture(&mut w), Some(paid));
            if !paid {
                assert!(captures(&w).is_empty(), "a free host's asks nothing");
                continue;
            }
            assert_eq!(captures(&w), [true]);
            w.with(|t, io| t.say(io, Say::CaptureDeterrence(false)))
                .unwrap();
            w.with(|t, io| t.tick(io)).unwrap();
            assert_eq!(last_said_capture(&mut w), Some(false));
            assert_eq!(captures(&w), [true, false]);
        }
    }

    #[test]
    fn a_guest_cannot_ask_for_capture_deterrence() {
        let mut w = World::new();
        w.talk.seat.paid = true;
        w.with(|t, io| t.start(io));
        w.with(|t, io| t.say(io, Say::CaptureDeterrence(true)))
            .unwrap();
        assert!(captures(&w).is_empty());
        let mut mallory = w.host_adds(b"mallory");
        let mallory_says = |w: &mut World, mallory: &mut cloche_mls::Client, on| {
            let m = Message {
                data: b64(&mallory
                    .create_app_message(ROOM, &capture_state(on))
                    .unwrap()),
                ..Message::of(TYPE_CHAT)
            };
            w.with(|t, io| t.on_chat(io, &m));
        };
        mallory_says(&mut w, &mut mallory, true);
        assert!(captures(&w).is_empty(), "a non-host switch is dropped");
        w.host_says(&capture_state(true));
        mallory_says(&mut w, &mut mallory, false);
        assert_eq!(captures(&w), [true], "nor can anyone else turn it off");
    }

    #[test]
    fn capture_deterrence_holds_as_people_come_and_go_until_the_host_ends_it() {
        let mut w = World::new();
        w.talk.seat.paid = true;
        w.with(|t, io| t.start(io));
        assert!(captures(&w).is_empty(), "off until the host says otherwise");
        w.host_says(&capture_state(true));
        w.host_adds(b"bo");
        w.host_adds(b"cy");
        assert_eq!(captures(&w), [true], "no gap in a new epoch");
        w.host_says(&capture_state(true));
        assert_eq!(captures(&w), [true], "told once");
        w.host_says(&capture_state(false));
        assert_eq!(captures(&w), [true, false]);
        w.host_says(&capture_state(true));
        // A host state without the switch (an older client's) says off.
        host_notes(&mut w, None);
        assert_eq!(captures(&w), [true, false, true, false]);
        w.host_says(&capture_state(true));
        // The host's seat ended: this guest, the admin, removes its leaf.
        let host_leaf = w
            .guest
            .members(ROOM)
            .unwrap()
            .into_iter()
            .find(|m| m.identity == b"host")
            .unwrap()
            .index;
        w.guest.remove_members(ROOM, &[host_leaf]).unwrap();
        w.with(|t, io| t.on_epoch(io));
        assert_eq!(captures(&w).last(), Some(&false), "gone with the host");
        assert!(!w.talk.capture_heard, "and it doesn't come back with them");
    }

    #[test]
    fn a_free_room_never_has_capture_deterrence() {
        let mut w = World::new();
        w.with(|t, io| t.start(io));
        w.host_says(&capture_state(true));
        w.host_adds(b"bo");
        w.host_says(&capture_state(true));
        assert!(captures(&w).is_empty());
    }

    #[test]
    fn the_host_says_its_meeting_notes_switch_and_only_a_paid_room_turns_it_on() {
        for paid in [false, true] {
            let mut w = World::new();
            std::mem::swap(&mut w.host, &mut w.guest);
            w.talk = Talk::new(ROOM.to_vec(), "host", "Hal").with_seat(paid, None);
            w.with(|t, io| t.start(io));
            assert_eq!(notes(&w), (paid, false));
            w.with(|t, io| t.tick(io)).unwrap();
            w.with(|t, io| t.say(io, Say::Notes(true))).unwrap();
            w.with(|t, io| t.tick(io)).unwrap();
            assert_eq!(notes(&w), (paid, paid));
            let chats: Vec<Message> = w
                .sent
                .iter()
                .filter(|m| m.kind == TYPE_CHAT)
                .cloned()
                .collect();
            let said: Vec<_> = chats
                .iter()
                .map(|m| {
                    let bytes = unb64_vec(&m.data, MAX_CHAT_DATA).unwrap();
                    // Swapped: Ama reads what the host's talk sealed.
                    let (data, _) = w.host.open_app_message(ROOM, &bytes).unwrap();
                    match talk::parse(&data, true).unwrap() {
                        Said::State { notes, .. } => notes,
                        other => panic!("{other:?}"),
                    }
                })
                .collect();
            if paid {
                assert_eq!(said, [Some(false), Some(true)], "said off, then on at once");
            } else {
                assert_eq!(
                    said,
                    [Some(false)],
                    "a free room: always off, nothing new to say"
                );
            }
        }
    }

    #[test]
    fn a_guest_hears_meeting_notes_only_from_the_host() {
        let mut w = World::new();
        w.talk.seat.paid = true;
        w.with(|t, io| t.start(io));
        let mut mallory = w.host_adds(b"mallory");
        let mallory_says = |w: &mut World, mallory: &mut cloche_mls::Client, on| {
            let switches = talk::Switches {
                notes: on,
                capture: false,
                files: None,
            };
            let bytes = talk::state(true, true, None, false, None, Some(switches)).unwrap();
            let m = Message {
                data: b64(&mallory.create_app_message(ROOM, &bytes).unwrap()),
                ..Message::of(TYPE_CHAT)
            };
            w.with(|t, io| t.on_chat(io, &m));
        };
        mallory_says(&mut w, &mut mallory, true);
        assert_eq!(notes(&w), (true, false), "a non-host switch is dropped");
        host_notes(&mut w, Some(true));
        assert_eq!(notes(&w), (true, true));
        mallory_says(&mut w, &mut mallory, false);
        assert_eq!(notes(&w), (true, true), "nor can anyone else turn them off");
        host_notes(&mut w, None);
        assert_eq!(
            notes(&w),
            (true, false),
            "a host state without the switch says off"
        );
    }

    #[test]
    fn meeting_notes_last_one_epoch_start_off_and_go_with_the_host() {
        let mut w = World::new();
        w.talk.seat.paid = true;
        w.with(|t, io| t.start(io));
        assert_eq!(
            notes(&w),
            (true, false),
            "off until the host says otherwise"
        );
        assert!(
            !lapsed(&w),
            "nothing to wait for before the host's first word"
        );
        host_notes(&mut w, Some(true));
        assert_eq!(notes(&w), (true, true));
        assert!(!lapsed(&w));
        w.host_adds(b"bo");
        assert_eq!(
            notes(&w),
            (true, false),
            "a commit lapses it until the host says it again"
        );
        assert!(lapsed(&w), "off only until the host's word in this epoch");
        host_notes(&mut w, Some(true));
        assert_eq!(notes(&w), (true, true), "said again in the new epoch");
        assert!(!lapsed(&w));
        host_notes(&mut w, Some(false));
        assert_eq!(notes(&w), (true, false));
        assert!(!lapsed(&w), "the host's off is a real off");
        w.host_adds(b"cy");
        assert!(!lapsed(&w), "and stays one across a commit");
        host_notes(&mut w, Some(true));
        assert_eq!(notes(&w), (true, true));
        // The host's seat ended: this guest, the admin, removes its leaf.
        let host_leaf = w
            .guest
            .members(ROOM)
            .unwrap()
            .into_iter()
            .find(|m| m.identity == b"host")
            .unwrap()
            .index;
        w.guest.remove_members(ROOM, &[host_leaf]).unwrap();
        w.with(|t, io| t.on_epoch(io));
        assert_eq!(notes(&w), (true, false), "gone with the host");
        assert!(!lapsed(&w), "a host gone is a real off");
    }

    #[test]
    fn a_free_room_never_has_meeting_notes() {
        let mut w = World::new();
        w.with(|t, io| t.start(io));
        host_notes(&mut w, Some(true));
        assert_eq!(notes(&w), (false, false));
        assert_eq!(
            w.events
                .iter()
                .filter(|e| matches!(e, RoomEvent::Notes { .. }))
                .count(),
            1,
            "told once, on getting in"
        );
    }

    #[test]
    fn messages_go_both_ways() {
        let mut w = World::new();
        w.with(|t, io| t.start(io));
        w.host_says(
            &talk::state(
                true,
                true,
                None,
                false,
                Some(&BTreeMap::from([("host".into(), "Hal".into())])),
                None,
            )
            .unwrap(),
        );
        w.host_says(&talk::message("m1", 42, "hello\u{202E}", Some("Not Hal")).unwrap());
        let msg = w.events.iter().find_map(|e| match e {
            RoomEvent::Message {
                key,
                from,
                from_name,
                claimed_name,
                from_host,
                body,
                ts,
                direct: false,
            } => Some((
                key.clone(),
                from.clone(),
                from_name.clone(),
                claimed_name.clone(),
                *from_host,
                body.clone(),
                *ts,
            )),
            _ => None,
        });
        let (key, from, from_name, claimed, from_host, body, ts) = msg.unwrap();
        assert!(key.ends_with(":m1") && key.len() > 10);
        assert_eq!(from, "host");
        assert_eq!(from_name.as_deref(), Some("Hal"));
        assert_eq!(claimed.as_deref(), Some("Not Hal"));
        assert!(from_host);
        assert_eq!(body, "hello\u{FFFD}");
        assert_eq!(ts, 42.0);

        let bytes = talk::message("g1", 7, "hi host", Some("Ama")).unwrap();
        w.with(|t, io| t.say(io, Say::Message { id: 1, bytes }))
            .unwrap();
        let i = w.sent.len() - 1;
        assert_eq!(
            w.host_reads(i),
            Said::Message {
                id: "g1".into(),
                ts: 7.0,
                body: "hi host".into(),
                name: Some("Ama".into())
            }
        );
        w.echo(i);
        assert_eq!(
            w.events.last(),
            Some(&RoomEvent::Delivered {
                id: 1,
                crossed: false
            })
        );
    }

    #[test]
    fn a_commit_ordered_first_crosses_what_was_sealed_before_it() {
        let mut w = World::new();
        w.with(|t, io| t.start(io));
        let bytes = talk::message("g1", 7, "hi", None).unwrap();
        w.with(|t, io| {
            t.say(io, Say::Message { id: 9, bytes })?;
            t.say(io, Say::Hand(true))
        })
        .unwrap();
        assert!(w.people()[0].hand);
        w.host_adds(b"bo");
        let (msg, hand) = (w.sent.len() - 2, w.sent.len() - 1);
        w.echo(msg);
        assert_eq!(
            w.events.last(),
            Some(&RoomEvent::Delivered {
                id: 9,
                crossed: true
            })
        );
        w.echo(hand);
        let before = w.sent.len();
        w.with(|t, io| t.tick(io)).unwrap();
        // The new epoch says the state and the raised hand again.
        let said: Vec<Said> = (before..w.sent.len()).map(|i| w.host_reads(i)).collect();
        assert!(said.contains(&Said::Hand(true)), "{said:?}");
        assert!(said.iter().any(|s| matches!(s, Said::State { .. })));
    }

    #[test]
    fn a_refusal_lands_on_the_oldest_send() {
        let mut w = World::new();
        w.with(|t, io| t.start(io));
        w.with(|t, io| t.tick(io)).unwrap(); // state
        w.with(|t, io| {
            t.say(io, Say::Reaction("👍"))?;
            t.say(
                io,
                Say::Message {
                    id: 3,
                    bytes: talk::message("x", 1, "hi", None).unwrap(),
                },
            )
        })
        .unwrap();
        assert!(w.events.contains(&RoomEvent::Reaction {
            from: "ama".into(),
            emoji: "👍"
        }));
        assert_eq!(w.talk.pending.len(), 3);
        w.refuse("rate", 1500); // the state
        assert!(w.talk.state_due && w.talk.state_at.is_some());
        w.refuse("rate", 0); // the reaction: gone, no event
        assert!(!w
            .events
            .iter()
            .any(|e| matches!(e, RoomEvent::Refused { .. })));
        w.refuse("size", 0); // the message
        assert_eq!(
            w.events.last(),
            Some(&RoomEvent::Refused {
                id: 3,
                reason: Refusal::Size,
                retry_after_ms: 0
            })
        );
        let before = w.sent.len();
        w.with(|t, io| t.tick(io)).unwrap();
        assert_eq!(w.sent.len(), before, "the state waits out its retry");
    }

    #[test]
    fn a_message_sent_too_fast_goes_again_in_order() {
        let mut w = World::new();
        w.with(|t, io| t.start(io));
        w.with(|t, io| t.tick(io)).unwrap();
        w.echo(0); // the state
        let say = |w: &mut World, id: u64, body: &str| {
            let bytes = talk::message(&id.to_string(), 1, body, None).unwrap();
            w.with(|t, io| t.say(io, Say::Message { id, bytes }))
                .unwrap();
        };
        let body = |w: &mut World, i: usize| match w.host_reads(i) {
            Said::Message { body, .. } => body,
            other => panic!("{other:?}"),
        };
        say(&mut w, 1, "one");
        say(&mut w, 2, "two");
        assert_eq!(w.sent.len(), 3);
        w.refuse("rate", 60_000);
        w.refuse("rate", 60_000);
        // One said meanwhile waits its turn, and nothing goes before the wait.
        say(&mut w, 3, "three");
        w.with(|t, io| t.tick(io)).unwrap();
        assert_eq!(w.sent.len(), 3);
        // Someone came in: it is sealed anew, for the epoch the room is in.
        w.host_adds(b"bo");
        w.talk.state_due = false;
        for (id, text) in [(1, "one"), (2, "two"), (3, "three")] {
            w.talk.message_at = None;
            let at = w.sent.len();
            w.with(|t, io| t.tick(io)).unwrap();
            w.with(|t, io| t.tick(io)).unwrap();
            assert_eq!(w.sent.len(), at + 1, "one at a time");
            assert_eq!(body(&mut w, at), text);
            w.echo(at);
            let crossed = false;
            let heard = RoomEvent::Delivered { id, crossed };
            assert_eq!(w.events.last(), Some(&heard));
        }
        assert!(w.talk.unheard.is_empty());

        // Refused for too long, the shell hears that it did not go out.
        say(&mut w, 4, "four");
        w.refuse("rate", 60_000);
        let refused = |e: &RoomEvent| matches!(e, RoomEvent::Refused { .. });
        assert!(!w.events.iter().any(refused));
        w.talk.unheard[0].since -= MESSAGE_TRIES;
        w.with(|t, io| t.tick(io)).unwrap();
        let reason = Refusal::Rate;
        assert!(matches!(
            w.events.last(),
            Some(&RoomEvent::Refused { id: 4, reason: r, .. }) if r == reason
        ));
        assert!(w.talk.unheard.is_empty());
    }

    #[test]
    fn hands_follow_the_room() {
        let mut w = World::new();
        w.with(|t, io| t.start(io));
        w.host_says(&talk::hand(true));
        assert!(w.people()[1].hand);
        w.host_says(&talk::hand(false));
        assert!(!w.people()[1].hand);
        w.host_says(&talk::reaction("😂").unwrap());
        assert_eq!(
            w.events.last(),
            Some(&RoomEvent::Reaction {
                from: "host".into(),
                emoji: "😂"
            })
        );

        let mut bo = w.host_adds(b"bo");
        let data = b64(&bo.create_app_message(ROOM, &talk::hand(true)).unwrap());
        w.with(|t, io| {
            t.on_chat(
                io,
                &Message {
                    data,
                    ..Message::of(TYPE_CHAT)
                },
            )
        });
        assert!(w.people().iter().any(|p| p.id == "bo" && p.hand));
        let leaf = w
            .host
            .members(ROOM)
            .unwrap()
            .into_iter()
            .find(|m| m.identity == b"bo")
            .unwrap()
            .index;
        let commit = w.host.remove_members(ROOM, &[leaf]).unwrap();
        w.guest.apply_commit(ROOM, &commit).unwrap();
        w.with(|t, io| t.on_epoch(io));
        assert!(w.people().iter().all(|p| p.id != "bo"));
        assert!(w.talk.hands.is_empty(), "bo's hand went with bo");
    }

    #[test]
    fn only_the_host_asks_to_compare_codes() {
        let mut w = World::new();
        w.with(|t, io| t.start(io));
        w.host_says(br#"{"v":2,"kind":"verify"}"#);
        assert_eq!(w.events.last(), Some(&RoomEvent::VerifyAsk));
        let mut bo = w.host_adds(b"bo");
        let n = w.events.len();
        let data = b64(&bo
            .create_app_message(ROOM, br#"{"v":2,"kind":"verify"}"#)
            .unwrap());
        w.with(|t, io| {
            t.on_chat(
                io,
                &Message {
                    data,
                    ..Message::of(TYPE_CHAT)
                },
            )
        });
        assert_eq!(w.events.len(), n);
    }

    #[test]
    fn what_was_on_its_way_when_the_line_dropped_is_said_again_or_marked() {
        let mut w = World::new();
        w.with(|t, io| t.start(io));
        let bytes = talk::message("g1", 7, "hi", None).unwrap();
        w.with(|t, io| {
            t.say(io, Say::Message { id: 9, bytes })?;
            t.say(io, Say::Hand(true))?;
            t.tick(io)
        })
        .unwrap();
        let mut heard = Vec::new();
        w.talk.reclaimed(&mut |e| heard.push(e));
        assert_eq!(
            heard,
            [RoomEvent::Delivered {
                id: 9,
                crossed: true
            }]
        );
        assert!(w.talk.pending.is_empty());
        let before = w.sent.len();
        w.with(|t, io| t.tick(io)).unwrap();
        let said: Vec<Said> = (before..w.sent.len()).map(|i| w.host_reads(i)).collect();
        assert!(said.contains(&Said::Hand(true)), "{said:?}");
        assert!(said.iter().any(|s| matches!(s, Said::State { .. })));
    }

    #[test]
    fn the_hosts_ask_to_compare_codes_goes_out_again_once_crossed() {
        let mut w = World::new();
        w.with(|t, io| t.start(io));
        w.with(|t, io| t.tick(io)).unwrap();
        let before = w.sent.len();
        // A guest's ask never goes out.
        w.with(|t, io| t.say(io, Say::VerifyAsk)).unwrap();
        w.with(|t, io| t.tick(io)).unwrap();
        assert_eq!(w.sent.len(), before);
        w.talk.host_id = "ama".into();
        w.with(|t, io| t.say(io, Say::VerifyAsk)).unwrap();
        w.with(|t, io| t.tick(io)).unwrap();
        assert_eq!(w.sent.len(), before + 1);
        assert_eq!(w.host_reads(before), Said::VerifyAsk);
        w.host_adds(b"bo");
        w.echo(before);
        let again = w.sent.len();
        w.talk.state_due = false;
        w.with(|t, io| t.tick(io)).unwrap();
        assert_eq!(w.sent.len(), again + 1);
        assert_eq!(w.host_reads(again), Said::VerifyAsk);
        w.echo(again);
        w.with(|t, io| t.tick(io)).unwrap();
        assert_eq!(w.sent.len(), again + 1, "it got there: not said again");
    }

    /// A 16 × 16 JPEG's headers: enough for the checks, which never decode.
    fn seat_jpeg() -> SeatImage {
        let mut b = vec![
            0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00, 0x10, 0x00, 0x10,
        ];
        b.extend_from_slice(&[0x01, 0x01, 0x11, 0x00, 0xFF, 0xDA, 0x00, 0x02, 0xFF, 0xD9]);
        seat_image::check(&b).unwrap()
    }

    fn seat_frames(w: &World) -> Vec<Message> {
        w.sent
            .iter()
            .filter(|m| m.kind == TYPE_SEAT_IMAGE)
            .cloned()
            .collect()
    }

    /// The host seals a seat envelope; the frame comes `from` whom the server says.
    fn host_seat(w: &mut World, image: Option<&SeatImage>, from: &str) {
        let sealed = w
            .host
            .create_app_message(ROOM, &seat_image::envelope(image))
            .unwrap();
        let m = Message {
            from: from.into(),
            data: b64(&sealed),
            ..Message::of(TYPE_SEAT_IMAGE)
        };
        w.with(|t, io| t.on_seat_image(io, &m));
    }

    fn seat_events(w: &World) -> Vec<(String, Option<SeatImage>)> {
        w.events
            .iter()
            .filter_map(|e| match e {
                RoomEvent::SeatImage { from, image } => Some((from.clone(), image.clone())),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_free_room_never_sends_or_shows_a_seat_picture() {
        let mut w = World::new();
        w.talk = Talk::new(ROOM.to_vec(), "ama", "Ama").with_seat(false, Some(seat_jpeg()));
        w.with(|t, io| t.start(io));
        w.with(|t, io| t.tick(io)).unwrap();
        w.with(|t, io| t.say(io, Say::SeatImage(Some(seat_jpeg()))))
            .unwrap();
        w.with(|t, io| t.tick(io)).unwrap();
        assert!(seat_frames(&w).is_empty());
        host_seat(&mut w, Some(&seat_jpeg()), "host");
        assert!(seat_events(&w).is_empty());
    }

    #[test]
    fn a_paid_room_hears_the_picture_sealed_on_getting_in_and_once_only() {
        let mut w = World::new();
        w.talk = Talk::new(ROOM.to_vec(), "ama", "Ama").with_seat(true, Some(seat_jpeg()));
        w.with(|t, io| t.start(io));
        w.with(|t, io| t.tick(io)).unwrap();
        let frames = seat_frames(&w);
        assert_eq!(frames.len(), 1);
        assert!(frames[0].to.is_empty(), "to the whole room");
        let bytes = unb64_vec(&frames[0].data, MAX_SEAT_DATA).unwrap();
        let (data, _) = w.host.open_app_message(ROOM, &bytes).unwrap();
        assert_eq!(seat_image::open(&data), Some(Some(seat_jpeg())));
        // Its echo with no commit before it: nothing more.
        let echo = frames[0].clone();
        w.with(|t, io| t.on_seat_image(io, &echo));
        w.with(|t, io| t.tick(io)).unwrap();
        assert_eq!(seat_frames(&w).len(), 1);
    }

    #[test]
    fn a_newcomer_gets_the_picture_alone_and_a_crossed_one_goes_again() {
        let mut w = World::new();
        w.talk = Talk::new(ROOM.to_vec(), "ama", "Ama").with_seat(true, Some(seat_jpeg()));
        w.with(|t, io| t.start(io));
        w.with(|t, io| t.tick(io)).unwrap();
        let first = seat_frames(&w)[0].clone();
        let _bo = w.host_adds(b"bo");
        w.with(|t, io| t.tick(io)).unwrap();
        let frames = seat_frames(&w);
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[1].to, "bo", "only the newcomer");
        // The first was sealed before Bo's commit, which came first.
        w.with(|t, io| t.on_seat_image(io, &first));
        w.with(|t, io| t.tick(io)).unwrap();
        let frames = seat_frames(&w);
        assert_eq!(frames.len(), 3);
        assert!(frames[2].to.is_empty(), "the whole room again");
    }

    #[test]
    fn a_picture_shows_only_from_the_member_who_sealed_it() {
        let mut w = World::new();
        w.talk = Talk::new(ROOM.to_vec(), "ama", "Ama").with_seat(true, None);
        w.with(|t, io| t.start(io));
        // The server says another member sent what the host sealed: dropped.
        host_seat(&mut w, Some(&seat_jpeg()), "ama");
        assert!(seat_events(&w).is_empty());
        host_seat(&mut w, Some(&seat_jpeg()), "host");
        assert_eq!(
            seat_events(&w),
            vec![("host".to_owned(), Some(seat_jpeg()))]
        );
        // The same again changes nothing; taking it away does.
        host_seat(&mut w, Some(&seat_jpeg()), "host");
        host_seat(&mut w, None, "host");
        assert_eq!(seat_events(&w).len(), 2);
        assert_eq!(seat_events(&w)[1], ("host".to_owned(), None));
        // Not a picture: dropped.
        let sealed = w
            .host
            .create_app_message(ROOM, b"cloche-seat/1\n<svg/>")
            .unwrap();
        let m = Message {
            from: "host".into(),
            data: b64(&sealed),
            ..Message::of(TYPE_SEAT_IMAGE)
        };
        w.with(|t, io| t.on_seat_image(io, &m));
        assert_eq!(seat_events(&w).len(), 2);
    }

    #[test]
    fn a_rate_refusal_waits_then_says_the_picture_to_the_whole_room() {
        let mut w = World::new();
        w.talk = Talk::new(ROOM.to_vec(), "ama", "Ama").with_seat(true, Some(seat_jpeg()));
        w.with(|t, io| t.start(io));
        w.with(|t, io| t.tick(io)).unwrap();
        let m = Message {
            reason: "rate".into(),
            retry_after_ms: 40,
            ..Message::of(rustwinui_engine::protocol::TYPE_SEAT_IMAGE_REFUSED)
        };
        w.talk.on_seat_refused(&m);
        w.with(|t, io| t.tick(io)).unwrap();
        assert_eq!(seat_frames(&w).len(), 1, "not before the wait");
        std::thread::sleep(Duration::from_millis(60));
        w.with(|t, io| t.tick(io)).unwrap();
        let frames = seat_frames(&w);
        assert_eq!(frames.len(), 2);
        assert!(frames[1].to.is_empty());
    }
}
