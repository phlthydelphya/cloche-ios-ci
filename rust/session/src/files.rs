//! File share in the room (the web's `fileSession.ts`): the host's switch,
//! offers in and out, who has said yes, and what ends a transfer. The words
//! travel in two-person MLS groups and the chunks beside them;
//! [`crate::room_talk`] carries both and tells this module what it hears.
//!
//! The engine never touches the disk. The shell reads what
//! [`FileEvent::Need`] asks for and writes what [`FileEvent::Chunk`] brings,
//! into a place of its own until [`FileEvent::Received`] says the file is
//! whole and is the one its sender vouched for.
//!
//! Memory only, for this call. Every key is wiped as its transfer ends.

mod policy;
mod receive;
mod send;
#[cfg(test)]
mod tests;

use std::collections::{BTreeSet, HashSet, VecDeque};
use std::fmt;

use cloche_primitives::Primitives;
use rustwinui_engine::files::{
    allowed, clean_file_name, random_id, DropPlace, FileAck, FileEnvelope, FileOffer,
    MAX_DROP_FILES, MAX_FILE_FREE, MAX_FILE_TOGETHER, OFFER_LIFETIME_MS,
};
pub use rustwinui_engine::files::{fid_from_text, fid_text, CancelReason, FileId, FileKey};
use zeroize::Zeroizing;

use policy::{
    receivers_allowed, sending_at_once, OfferBook, SendPace, Taken, MAX_DROP_BYTES, MAX_IN_FLIGHT,
    MAX_PENDING_PER_SENDER,
};
use receive::Receiving;
use send::{Act, Over, Sending};

/// Time for an answer given at the last moment to arrive.
const LATE_MS: u64 = 15_000;
/// A direct message's pace on the server, after the first few.
const DIRECT_EVERY_MS: u64 = 2_100;
/// How often a transfer's progress is told.
const SHOW_MS: u64 = 250;
const TICK_MS: u64 = 1_000;
/// Told as paused when the server's allowance is further off than this.
const PAUSED_MS: u64 = 5_000;
/// The shell is given this long before the room stops waiting on it.
const OWED_MS: u64 = 2_000;
const ACK_REFS: usize = 512;

/// Why nobody can send a file here now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileBlock {
    /// This is a FIPS build (`rustwinui_engine::files::allowed`).
    Fips,
    /// The server does not relay files.
    OldServer,
    /// The host has not said, so it is off.
    NotHeard,
    /// The host has it off.
    Off,
    /// The host turned off chat for guests, and this member is one.
    GuestChat,
}

/// Why the files a shell offered did not go out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileProblem {
    /// See [`FileEvent::Room`].
    Blocked,
    /// There is no one to send it to.
    NoOne,
    /// A free room takes one file at a time.
    OneAtATime,
    /// More than 20 files at once.
    TooMany,
    /// A file is over this room's cap, in bytes.
    TooBig(u32),
    /// The files come to over 500 MiB.
    DropTooBig,
    /// Too many questions are still open.
    Waiting,
    /// A file could not be named or offered.
    Failed,
}

/// A piece of a file, for the shell to write. Wiped on drop, never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct FileBytes(Zeroizing<Vec<u8>>);

impl FileBytes {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(Zeroizing::new(bytes))
    }
}

impl std::ops::Deref for FileBytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for FileBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FileBytes({})", self.0.len())
    }
}

/// What the shell shows and does about files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileEvent {
    /// Whether this member can send a file, whether the host has sharing on,
    /// and whether this member may turn it on or off. Sent on getting in and
    /// on each change.
    Room {
        block: Option<FileBlock>,
        on: bool,
        can_set: bool,
    },
    /// None of these went out.
    NotOffered { fids: Vec<FileId>, why: FileProblem },
    /// This member's offer is out.
    Offered { fid: FileId },
    /// Someone offers a file, to the room or, `direct`, to this member alone.
    /// Answer with [`crate::Door::accept_file`] or
    /// [`crate::Door::decline_file`] within `expires_ms`.
    Offer {
        fid: FileId,
        from: String,
        from_name: Option<String>,
        direct: bool,
        /// Cleaned, and safe to suggest as a file name.
        name: String,
        size: u32,
        /// The sender's word, for display only.
        mime: String,
        expires_ms: u32,
        /// The drop's id, this file's place in it from 0, and its files.
        drop: Option<(FileId, u32, u32)>,
    },
    /// Read `len` bytes at `at` and give them to [`crate::Door::push_file`].
    /// The same bytes may be asked for again.
    Need { fid: FileId, at: u32, len: u32 },
    /// Write these at `at`, then say so with [`crate::Door::wrote_file`]:
    /// the sender waits for it.
    Chunk {
        fid: FileId,
        at: u32,
        bytes: FileBytes,
    },
    /// `accepted` and `arrived` count people, for this member's own files.
    Progress {
        fid: FileId,
        done: u32,
        accepted: u32,
        arrived: u32,
        /// Held back by the server's allowance for a while.
        paused: bool,
    },
    /// The file is whole, checked and written: it may be kept.
    Received { fid: FileId },
    /// It reached everyone still taking it, `arrived` people in all. Someone
    /// may yet accept, until [`FileEvent::Closed`].
    Sent { fid: FileId, arrived: u32 },
    /// Someone who had accepted this member's file cancelled it.
    Dropped { fid: FileId, by: String },
    /// It didn't arrive, or couldn't be sent. Keep nothing of it.
    Failed { fid: FileId, why: CancelReason },
    /// Cancelled by its sender, or by this member. Keep nothing of it.
    Cancelled { fid: FileId, by_sender: bool },
    /// Nobody answered in time.
    Expired { fid: FileId },
    /// An offer to this member is gone unanswered: its sender took it back or
    /// left, or sharing went off.
    Withdrawn { fid: FileId },
    /// No one else can have this member's file: let go of it.
    Closed { fid: FileId },
}

/// A file the shell would send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewFile {
    pub name: String,
    pub size: u64,
    pub mime: String,
}

/// What the shell asks about files.
pub(crate) enum FileAsk {
    Offer {
        /// None for the room.
        to: Option<String>,
        files: Vec<(FileId, NewFile)>,
    },
    Accept(FileId),
    Decline(FileId),
    Cancel(FileId),
    Push {
        fid: FileId,
        at: u32,
        bytes: Zeroizing<Vec<u8>>,
    },
    Wrote {
        fid: FileId,
        upto: u32,
    },
    /// The shell could not read or write it.
    Fail(FileId),
    Share(bool),
}

impl fmt::Debug for FileAsk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FileAsk(..)")
    }
}

/// A frame to send: a chunk to several members, or an ack to one.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Frame {
    Chunk {
        reference: u64,
        tos: Vec<String>,
        data: Vec<u8>,
    },
    Ack {
        reference: u64,
        to: String,
        ack: FileAck,
    },
}

/// How long the room may wait for the socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rest {
    Idle,
    For(u64),
    /// The shell is reading or writing: listen for it too.
    Shell,
}

struct Outgoing {
    offer: FileOffer,
    /// None once nobody more may have it.
    key: Option<FileKey>,
    to: Option<String>,
    until: u64,
    send: Option<Sending>,
    /// Said yes and still to be given the key, for want of a free place.
    line: Vec<String>,
    accepted: BTreeSet<String>,
    arrived: u32,
    answered: usize,
    ended: Option<CancelReason>,
    /// Why the last receiver to go without the file went.
    lost: CancelReason,
    told: Option<(u32, u32, u32, bool)>,
    closed_told: bool,
}

impl Outgoing {
    fn running(&self) -> bool {
        self.send.as_ref().is_some_and(Sending::moving)
    }
}

enum Stage {
    Offered,
    Waiting,
    Moving(Box<Receiving>),
}

struct Incoming {
    offer: FileOffer,
    from: String,
    until: u64,
    stage: Stage,
    told: u32,
}

#[derive(Default)]
pub(crate) struct Files {
    /// This build shares files at all.
    allowed: bool,
    /// The server relays them.
    pub server: bool,
    paid: bool,
    me: String,
    pub is_host: bool,
    members: HashSet<String>,
    /// This member is a guest and guest chat is off.
    pub silenced: bool,
    /// The host's switch as this member knows it; None is "not heard", and
    /// counts as off. It does not lapse at a commit.
    share: Option<bool>,
    room_told: Option<(Option<FileBlock>, bool, bool)>,
    book: OfferBook,
    pace: Option<SendPace>,
    outgoing: Vec<Outgoing>,
    incoming: Vec<Incoming>,
    /// Offers to say, one at a time: each waits for the last one's echo, so
    /// none is lost to the chat's pace.
    outbox: VecDeque<FileId>,
    outbox_at: u64,
    offering: Option<FileId>,
    next_ref: u64,
    ack_refs: VecDeque<(u64, String, FileAck)>,
    /// Acks of finished files the server had no room for.
    late_acks: Vec<(String, FileAck)>,
    ticked_at: u64,
    shown_at: u64,
    /// The host's switch must be said again.
    pub share_due: bool,
    pub events: Vec<FileEvent>,
    /// Words to say, each to one member in the two-person group.
    pub tells: Vec<(String, FileEnvelope)>,
    pub frames: Vec<Frame>,
}

impl Files {
    pub fn new(p: &dyn Primitives, server: bool, paid: bool, me: &str) -> Self {
        Self {
            allowed: allowed(p),
            server,
            paid,
            me: me.to_owned(),
            pace: Some(SendPace::new(paid)),
            ..Self::default()
        }
    }

    /// The switch as a host says it; None from a host whose server has no
    /// file sharing.
    pub fn said_switch(&self) -> Option<bool> {
        self.server.then_some(self.share == Some(true))
    }

    fn on(&self) -> bool {
        self.share == Some(true)
    }

    /// Why a file from a member who is `silenced` can't go. The sender asks
    /// about itself, and every receiver about the sender.
    fn block(&self, silenced: bool) -> Option<FileBlock> {
        if !self.allowed {
            Some(FileBlock::Fips)
        } else if !self.server {
            Some(FileBlock::OldServer)
        } else if self.share.is_none() {
            Some(FileBlock::NotHeard)
        } else if !self.on() {
            Some(FileBlock::Off)
        } else if silenced {
            Some(FileBlock::GuestChat)
        } else {
            None
        }
    }

    pub fn is_here(&self, id: &str) -> bool {
        self.members.contains(id)
    }

    /// The next number for a `file` frame. A refusal names it.
    pub fn reference(&mut self) -> u64 {
        self.next_ref += 1;
        self.next_ref
    }

    /// Whether `file` frames are taken and sent at all.
    pub fn live(&self) -> bool {
        self.allowed && self.server
    }

    /// Who is in the room now. Sharing starts off in the host's own hands.
    pub fn roster(&mut self, members: &[String], is_host: bool, now: u64) {
        self.members = members.iter().cloned().collect();
        self.is_host = is_host;
        if is_host && self.share.is_none() {
            self.share = Some(false);
        }
        for i in 0..self.outgoing.len() {
            let gone: Vec<String> = self.outgoing[i]
                .accepted
                .iter()
                .filter(|id| !self.members.contains(*id))
                .cloned()
                .collect();
            for id in gone {
                self.outgoing[i].lost = CancelReason::Left;
                self.drop_receiver(i, &id, CancelReason::Left, now);
            }
        }
        while let Some(i) = self
            .incoming
            .iter()
            .position(|inc| !self.members.contains(&inc.from))
        {
            self.end_incoming(i, CancelReason::Left, false, now);
        }
    }

    /// The host's word, from the member MLS proves is the host.
    pub fn heard_switch(&mut self, share: Option<bool>, now: u64) {
        self.set_switch(share, now);
    }

    fn set_switch(&mut self, share: Option<bool>, now: u64) {
        let was = self.on();
        self.share = share;
        if was && !self.on() {
            self.end_all(CancelReason::Off, now);
        }
    }

    /// The host's line dropped and is back: what was on its way is lost, and
    /// `server` is what the new `joined` says.
    pub fn line_back(&mut self, server: bool, now: u64) {
        self.offering = None;
        self.end_all(CancelReason::Bad, now);
        self.server = server;
    }

    fn end_all(&mut self, why: CancelReason, now: u64) {
        for i in 0..self.outgoing.len() {
            self.cancel_outgoing(i, why, now);
        }
        while !self.incoming.is_empty() {
            self.end_incoming(0, why, true, now);
        }
    }

    pub fn ask(&mut self, p: &dyn Primitives, ask: FileAsk, now: u64) {
        match ask {
            FileAsk::Offer { to, files } => self.offer(p, to, files, now),
            FileAsk::Accept(fid) => self.accept(&fid, now),
            FileAsk::Decline(fid) => self.decline(&fid, now),
            FileAsk::Cancel(fid) => {
                if let Some(i) = self.outgoing_at(&fid) {
                    self.cancel_outgoing(i, CancelReason::Sender, now);
                } else if let Some(i) = self.incoming_at(&fid) {
                    self.end_incoming(i, CancelReason::Receiver, true, now);
                }
            }
            FileAsk::Fail(fid) => {
                if let Some(i) = self.outgoing_at(&fid) {
                    self.cancel_outgoing(i, CancelReason::Bad, now);
                } else if let Some(i) = self.incoming_at(&fid) {
                    self.end_incoming(i, CancelReason::Bad, true, now);
                }
            }
            FileAsk::Push { fid, at, bytes } => {
                if let Some(i) = self.outgoing_at(&fid) {
                    if let Some(send) = self.outgoing[i].send.as_mut() {
                        send.push(at, bytes);
                    }
                }
            }
            FileAsk::Wrote { fid, upto } => {
                if let Some(i) = self.incoming_at(&fid) {
                    if let Stage::Moving(r) = &mut self.incoming[i].stage {
                        r.wrote(upto, now);
                    }
                    self.finish_incoming(p, i, now);
                }
            }
            FileAsk::Share(on) => {
                if self.is_host && self.live() {
                    self.set_switch(Some(on), now);
                    self.share_due = true;
                }
            }
        }
    }

    fn outgoing_at(&self, fid: &FileId) -> Option<usize> {
        self.outgoing.iter().position(|o| o.offer.fid == *fid)
    }

    fn incoming_at(&self, fid: &FileId) -> Option<usize> {
        self.incoming.iter().position(|i| i.offer.fid == *fid)
    }

    // ---- sending

    fn problem_with(
        &self,
        to: Option<&str>,
        files: &[(FileId, NewFile)],
        now: u64,
    ) -> Option<FileProblem> {
        let cap = if self.paid {
            MAX_FILE_TOGETHER
        } else {
            MAX_FILE_FREE
        };
        if self.block(self.silenced).is_some() {
            return Some(FileProblem::Blocked);
        }
        let someone = match to {
            None => self.members.len() > 1,
            Some(to) => to != self.me && self.members.contains(to),
        };
        if !someone {
            return Some(FileProblem::NoOne);
        }
        if files.len() > 1 && !self.paid {
            return Some(FileProblem::OneAtATime);
        }
        if files.len() > MAX_DROP_FILES as usize {
            return Some(FileProblem::TooMany);
        }
        if files.iter().any(|(_, f)| f.size > u64::from(cap)) {
            return Some(FileProblem::TooBig(cap));
        }
        if files.iter().map(|(_, f)| f.size).sum::<u64>() > MAX_DROP_BYTES {
            return Some(FileProblem::DropTooBig);
        }
        // Everyone's app shows at most this many unanswered questions from
        // one person, and drops the rest.
        let open: HashSet<FileId> = self
            .outgoing
            .iter()
            .filter(|o| {
                let asked = match o.to {
                    None => self.members.len() - 1,
                    Some(_) => 1,
                };
                now < o.until && o.answered < asked
            })
            .map(|o| o.offer.drop.map_or(o.offer.fid, |d| d.id))
            .collect();
        (open.len() >= MAX_PENDING_PER_SENDER).then_some(FileProblem::Waiting)
    }

    fn offer(
        &mut self,
        p: &dyn Primitives,
        to: Option<String>,
        files: Vec<(FileId, NewFile)>,
        now: u64,
    ) {
        let fids = || files.iter().map(|(fid, _)| *fid).collect::<Vec<_>>();
        if files.is_empty() {
            return;
        }
        if let Some(why) = self.problem_with(to.as_deref(), &files, now) {
            self.events
                .push(FileEvent::NotOffered { fids: fids(), why });
            return;
        }
        let made = self.make_offers(p, to.as_deref(), &files, now);
        let Some(made) = made else {
            self.events.push(FileEvent::NotOffered {
                fids: fids(),
                why: FileProblem::Failed,
            });
            return;
        };
        self.outbox.extend(fids());
        self.outgoing.extend(made);
    }

    fn make_offers(
        &self,
        p: &dyn Primitives,
        to: Option<&str>,
        files: &[(FileId, NewFile)],
        now: u64,
    ) -> Option<Vec<Outgoing>> {
        let count = files.len() as u32;
        let drop = random_id(p).ok()?;
        let mut made = Vec::with_capacity(files.len());
        for (index, (fid, file)) in files.iter().enumerate() {
            let offer = FileOffer {
                fid: *fid,
                name: clean_file_name(&file.name).unwrap_or_else(|| "file".to_owned()),
                size: u32::try_from(file.size).ok()?,
                mime: file.mime.clone(),
                expires_ms: OFFER_LIFETIME_MS,
                drop: (count > 1).then_some(DropPlace {
                    id: drop,
                    index: index as u32,
                    count,
                }),
            };
            // As everyone else will read it.
            let said = FileEnvelope::Offer(offer).build()?;
            let Some(FileEnvelope::Offer(offer)) = FileEnvelope::parse(&said) else {
                return None;
            };
            made.push(Outgoing {
                offer,
                key: Some(FileKey::random(p).ok()?),
                to: to.map(str::to_owned),
                until: now + u64::from(OFFER_LIFETIME_MS),
                send: None,
                line: Vec::new(),
                accepted: BTreeSet::new(),
                arrived: 0,
                answered: 0,
                ended: None,
                lost: CancelReason::Bad,
                told: None,
                closed_told: false,
            });
        }
        Some(made)
    }

    /// The next offer to say, and to whom (None for the room). The caller
    /// answers with [`Files::saying`] or [`Files::unsaid`].
    pub fn next_offer(&mut self, now: u64) -> Option<(FileId, Option<String>, FileEnvelope)> {
        if self.offering.is_some() || now < self.outbox_at {
            return None;
        }
        while let Some(fid) = self.outbox.pop_front() {
            if let Some(i) = self.outgoing_at(&fid) {
                let out = &self.outgoing[i];
                if out.ended.is_none() {
                    let offer = FileEnvelope::Offer(out.offer.clone());
                    return Some((fid, out.to.clone(), offer));
                }
            }
        }
        None
    }

    /// The offer went into a frame. The room echoes it; one person's has no
    /// echo, only refusals.
    pub fn saying(&mut self, fid: FileId, to_room: bool, now: u64) {
        if to_room {
            self.offering = Some(fid);
        } else {
            self.offered(&fid, now);
            self.outbox_at = now + DIRECT_EVERY_MS;
        }
    }

    fn offered(&mut self, fid: &FileId, now: u64) {
        if let Some(i) = self.outgoing_at(fid) {
            let out = &mut self.outgoing[i];
            out.until = now + u64::from(out.offer.expires_ms);
            if out.ended.is_none() {
                self.events.push(FileEvent::Offered { fid: *fid });
            }
        }
    }

    /// The room's echo of an offer. `crossed`: no one could open it, so it
    /// goes again.
    pub fn echoed(&mut self, fid: FileId, crossed: bool, now: u64) {
        self.offering.take_if(|o| *o == fid);
        if crossed {
            self.outbox.push_front(fid);
        } else {
            self.offered(&fid, now);
        }
    }

    /// The offer did not go out. `wait`: it may, after so long.
    pub fn unsaid(&mut self, fid: FileId, wait: Option<u64>, now: u64) {
        self.offering.take_if(|o| *o == fid);
        if let Some(ms) = wait {
            if !self.outbox.contains(&fid) {
                self.outbox.push_front(fid);
            }
            self.outbox_at = now + if ms == 0 { DIRECT_EVERY_MS } else { ms };
            return;
        }
        self.outbox.retain(|f| *f != fid);
        if let Some(i) = self.outgoing_at(&fid) {
            if self.outgoing[i].ended.is_none() {
                self.end_outgoing(i, CancelReason::Bad);
                self.events.push(FileEvent::Failed {
                    fid,
                    why: CancelReason::Bad,
                });
            }
        }
    }

    /// Nobody more may have it: the key goes, and the shell lets go of the
    /// file once those still receiving are done.
    fn end_outgoing(&mut self, i: usize, why: CancelReason) {
        let out = &mut self.outgoing[i];
        out.ended.get_or_insert(why);
        out.key = None;
        if !out.running() && !std::mem::replace(&mut out.closed_told, true) {
            self.events.push(FileEvent::Closed { fid: out.offer.fid });
        }
    }

    fn accepted(&mut self, from: &str, fid: &FileId, now: u64) {
        let Some(i) = self.outgoing_at(fid) else {
            return;
        };
        let out = &self.outgoing[i];
        if out.to.as_ref().is_some_and(|to| to != from) || out.accepted.contains(from) {
            return;
        }
        let refuse = if !self.on() {
            Some(CancelReason::Off)
        } else if out.ended.is_some() {
            out.ended
        } else if now > out.until + LATE_MS || out.accepted.len() >= receivers_allowed(self.paid) {
            Some(CancelReason::Expired)
        } else {
            None
        };
        if let Some(why) = refuse {
            self.tell_cancel(from, *fid, why);
            return;
        }
        let out = &mut self.outgoing[i];
        out.accepted.insert(from.to_owned());
        out.answered += 1;
        out.line.push(from.to_owned());
        self.start_next(now);
    }

    /// Gives the key to everyone in line whose file is moving already or can
    /// start now.
    fn start_next(&mut self, now: u64) {
        let mut busy = self.outgoing.iter().filter(|o| o.running()).count();
        for i in 0..self.outgoing.len() {
            let out = &mut self.outgoing[i];
            if out.line.is_empty() || out.ended.is_some() {
                continue;
            }
            if !out.running() {
                if busy >= sending_at_once(self.paid) {
                    continue;
                }
                busy += 1;
            }
            let Some(key) = out.key.clone() else {
                continue;
            };
            let fid = out.offer.fid;
            if out.send.is_none() {
                out.send = Sending::new(fid, out.offer.size, key.clone()).ok();
            }
            let Some(send) = out.send.as_mut() else {
                self.cancel_outgoing(i, CancelReason::Bad, now);
                continue;
            };
            for to in std::mem::take(&mut out.line) {
                send.add(&to, now);
                let key = key.clone();
                self.tells.push((to, FileEnvelope::Key { fid, key }));
            }
        }
    }

    fn tell_cancel(&mut self, to: &str, fid: FileId, why: CancelReason) {
        if self.members.contains(to) {
            let word = FileEnvelope::Cancel { fid, why };
            self.tells.push((to.to_owned(), word));
        }
    }

    /// Does what a [`Sending`] decided.
    fn act(&mut self, i: usize, acts: Vec<Act>, now: u64) {
        let fid = self.outgoing[i].offer.fid;
        let mut over = false;
        for act in acts {
            match act {
                Act::Need { at, len } => self.events.push(FileEvent::Need { fid, at, len }),
                Act::Chunk {
                    reference,
                    tos,
                    frame,
                } => self.frames.push(Frame::Chunk {
                    reference,
                    tos,
                    data: frame,
                }),
                Act::Hash { to, hash } => {
                    self.tells.push((to, FileEnvelope::Hash { fid, hash }));
                }
                Act::Over { to, how } => {
                    over = true;
                    match how {
                        Over::Verified => self.outgoing[i].arrived += 1,
                        Over::Ended(CancelReason::Left | CancelReason::Receiver) => {}
                        Over::Ended(why) => {
                            self.outgoing[i].lost = why;
                            self.tell_cancel(&to, fid, why);
                        }
                    }
                }
            }
        }
        let out = &mut self.outgoing[i];
        if out.send.as_ref().is_some_and(Sending::closed) {
            // The file changed or could not be read: nobody else may have it.
            out.ended.get_or_insert(CancelReason::Bad);
        }
        if over {
            self.settle(i, now);
        }
    }

    /// Once no one is waiting for it any more, says how it went and lets the
    /// next file start.
    fn settle(&mut self, i: usize, now: u64) {
        let out = &self.outgoing[i];
        if !out.line.is_empty() || out.running() {
            return;
        }
        let (fid, arrived, ended) = (out.offer.fid, out.arrived, out.ended);
        if ended != Some(CancelReason::Sender) {
            self.events.push(if arrived > 0 {
                FileEvent::Sent { fid, arrived }
            } else {
                FileEvent::Failed {
                    fid,
                    why: ended.unwrap_or(out.lost),
                }
            });
        }
        if let Some(why) = ended {
            self.end_outgoing(i, why);
        }
        self.start_next(now);
    }

    fn drop_receiver(&mut self, i: usize, to: &str, why: CancelReason, now: u64) {
        let out = &mut self.outgoing[i];
        if let Some(at) = out.line.iter().position(|id| id == to) {
            out.line.remove(at);
            self.settle(i, now);
        } else if let Some(send) = out.send.as_mut() {
            let mut acts = Vec::new();
            send.drop_one(to, why, &mut acts);
            self.act(i, acts, now);
        }
    }

    fn cancel_outgoing(&mut self, i: usize, why: CancelReason, now: u64) {
        let out = &mut self.outgoing[i];
        if out.ended.is_some() {
            return;
        }
        out.ended = Some(why);
        out.key = None;
        let fid = out.offer.fid;
        let unanswered = out.accepted.is_empty();
        let moving = out.running();
        let line = std::mem::take(&mut out.line);
        let mut acts = Vec::new();
        if let Some(send) = out.send.as_mut() {
            send.cancel(why, &mut acts);
        }
        for to in &line {
            self.tell_cancel(to, fid, why);
        }
        let by_choice = why == CancelReason::Sender || unanswered;
        if by_choice {
            self.events.push(FileEvent::Cancelled {
                fid,
                by_sender: true,
            });
        }
        self.act(i, acts, now); // settles, when someone was receiving
        if !by_choice && !moving && !line.is_empty() {
            self.settle(i, now);
        }
        self.end_outgoing(i, why);
        self.start_next(now);
    }

    // ---- receiving

    /// An offer, from a chat or a direct message. `silenced`: from a guest
    /// while guest chat is off.
    pub fn offer_heard(
        &mut self,
        from: &str,
        from_name: Option<String>,
        (silenced, direct): (bool, bool),
        offer: FileOffer,
        now: u64,
    ) {
        if from == self.me || !self.members.contains(from) || self.block(silenced).is_some() {
            return;
        }
        if self.outgoing_at(&offer.fid).is_some()
            || self.book.take(from, &offer, self.paid, now) != Taken::Yes
        {
            return;
        }
        self.events.push(FileEvent::Offer {
            fid: offer.fid,
            from: from.to_owned(),
            from_name,
            direct,
            name: offer.name.clone(),
            size: offer.size,
            mime: offer.mime.clone(),
            expires_ms: offer.expires_ms,
            drop: offer.drop.map(|d| (d.id, d.index, d.count)),
        });
        self.incoming.push(Incoming {
            until: now + u64::from(offer.expires_ms),
            offer,
            from: from.to_owned(),
            stage: Stage::Offered,
            told: 0,
        });
    }

    fn accept(&mut self, fid: &FileId, now: u64) {
        let Some(i) = self.incoming_at(fid) else {
            return;
        };
        if !matches!(self.incoming[i].stage, Stage::Offered) {
            return;
        }
        if !self.book.answer(fid, now) {
            self.incoming.remove(i);
            self.events.push(FileEvent::Expired { fid: *fid });
            return;
        }
        let inc = &mut self.incoming[i];
        inc.stage = Stage::Waiting;
        let word = FileEnvelope::Accept { fid: *fid };
        self.tells.push((inc.from.clone(), word));
    }

    fn decline(&mut self, fid: &FileId, now: u64) {
        let Some(i) = self.incoming_at(fid) else {
            return;
        };
        if matches!(self.incoming[i].stage, Stage::Offered) {
            self.book.answer(fid, now);
            let inc = self.incoming.remove(i);
            self.tells
                .push((inc.from, FileEnvelope::Decline { fid: *fid }));
        }
    }

    fn begin(&mut self, i: usize, key: FileKey, now: u64) {
        let inc = &mut self.incoming[i];
        match Receiving::new(inc.offer.fid, inc.offer.size, key, now) {
            Ok(r) => {
                inc.stage = Stage::Moving(Box::new(r));
                self.offer_credit(now);
            }
            Err(_) => self.end_incoming(i, CancelReason::Bad, true, now),
        }
    }

    /// Gives each transfer what credit it may have.
    fn offer_credit(&mut self, now: u64) {
        let moving = |inc: &mut Incoming| match &mut inc.stage {
            Stage::Moving(r) => Some((r.credit.in_flight(), 1)),
            _ => None,
        };
        let (mut flying, open) = self
            .incoming
            .iter_mut()
            .filter_map(moving)
            .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
        let share = MAX_IN_FLIGHT / open.max(1);
        for inc in &mut self.incoming {
            if let Stage::Moving(r) = &mut inc.stage {
                let before = r.credit.in_flight();
                r.offer_credit(now, share, MAX_IN_FLIGHT.saturating_sub(flying));
                flying += r.credit.in_flight() - before;
            }
        }
    }

    /// One sealed chunk. `from` is the server's word: one not from the
    /// offer's sender is dropped unopened and does the transfer no harm.
    pub fn chunk(&mut self, p: &dyn Primitives, from: &str, frame: &[u8], now: u64) {
        let Some(i) = self
            .incoming
            .iter()
            .position(|inc| inc.from == from && frame.starts_with(&inc.offer.fid))
        else {
            return;
        };
        let inc = &mut self.incoming[i];
        let Stage::Moving(r) = &mut inc.stage else {
            return;
        };
        match r.chunk(p, frame, now) {
            Ok(Some((at, data))) => self.events.push(FileEvent::Chunk {
                fid: inc.offer.fid,
                at,
                bytes: FileBytes(data),
            }),
            Ok(None) => {}
            Err(_) => return self.end_incoming(i, CancelReason::Bad, true, now),
        }
        self.finish_incoming(p, i, now);
    }

    /// Ends the transfer once it is whole, or gives it more credit.
    fn finish_incoming(&mut self, p: &dyn Primitives, i: usize, now: u64) {
        let inc = &mut self.incoming[i];
        let Stage::Moving(r) = &mut inc.stage else {
            return;
        };
        match r.whole(p) {
            Ok(false) => {}
            Ok(true) => {
                let ack = FileAck {
                    verified: true,
                    ..r.place()
                };
                let inc = self.incoming.remove(i);
                self.ack(inc.from, ack);
                self.events.push(FileEvent::Received { fid: inc.offer.fid });
            }
            Err(_) => self.end_incoming(i, CancelReason::Bad, true, now),
        }
        self.offer_credit(now);
    }

    /// `tell`: the sender does not know yet.
    fn end_incoming(&mut self, i: usize, why: CancelReason, tell: bool, now: u64) {
        let inc = self.incoming.remove(i);
        let fid = inc.offer.fid;
        self.book.answer(&fid, now);
        if matches!(inc.stage, Stage::Offered) {
            self.events.push(FileEvent::Withdrawn { fid }); // the question just goes
            return;
        }
        if tell {
            self.tell_cancel(&inc.from, fid, why);
        }
        self.events.push(match why {
            CancelReason::Sender | CancelReason::Receiver => FileEvent::Cancelled {
                fid,
                by_sender: why == CancelReason::Sender,
            },
            why => FileEvent::Failed { fid, why },
        });
        self.offer_credit(now);
    }

    // ---- the wire

    /// One word from `from`, opened in the group the two share.
    pub fn word(&mut self, p: &dyn Primitives, from: &str, word: FileEnvelope, now: u64) {
        let fid = *word.fid();
        let theirs = self
            .incoming_at(&fid)
            .filter(|i| self.incoming[*i].from == from);
        match word {
            // Offers come as chat, where the guest chat rule is checked.
            FileEnvelope::Offer(_) => {}
            FileEnvelope::Accept { .. } => self.accepted(from, &fid, now),
            FileEnvelope::Decline { .. } => {
                let Some(i) = self.outgoing_at(&fid) else {
                    return;
                };
                let out = &mut self.outgoing[i];
                if out.accepted.contains(from) || out.to.as_ref().is_some_and(|to| to != from) {
                    return;
                }
                out.answered += 1;
                if out.to.is_some() && out.ended.is_none() {
                    self.events.push(FileEvent::Expired { fid });
                    self.end_outgoing(i, CancelReason::Expired);
                }
            }
            FileEnvelope::Key { key, .. } => {
                if let Some(i) = theirs {
                    if matches!(self.incoming[i].stage, Stage::Waiting) {
                        self.begin(i, key, now);
                    }
                }
            }
            FileEnvelope::Hash { hash, .. } => {
                if let Some(i) = theirs {
                    if let Stage::Moving(r) = &mut self.incoming[i].stage {
                        r.said(hash);
                        self.finish_incoming(p, i, now);
                    }
                }
            }
            FileEnvelope::Cancel { why, .. } => {
                if let Some(i) = theirs {
                    let why = match why {
                        CancelReason::Receiver => CancelReason::Bad,
                        why => why,
                    };
                    return self.end_incoming(i, why, false, now);
                }
                let Some(i) = self.outgoing_at(&fid) else {
                    return;
                };
                let out = &self.outgoing[i];
                let has = out.send.as_ref().is_some_and(|s| s.has(from));
                if !has && !out.line.iter().any(|id| id == from) {
                    return;
                }
                if why == CancelReason::Receiver {
                    let by = from.to_owned();
                    self.events.push(FileEvent::Dropped { fid, by });
                }
                self.outgoing[i].lost = why;
                self.drop_receiver(i, from, CancelReason::Receiver, now);
            }
        }
    }

    pub fn ack_heard(&mut self, from: &str, ack: &FileAck, now: u64) {
        if let Some(i) = self.outgoing_at(&ack.fid) {
            let mut acts = Vec::new();
            if let Some(send) = self.outgoing[i].send.as_mut() {
                send.heard(from, ack, now, &mut acts);
            }
            self.act(i, acts, now);
        }
    }

    /// The server refused one of this member's chunks or acks.
    pub fn refused(&mut self, reference: u64, reason: &str, to: Option<&str>, now: u64) {
        if let Some(at) = self.ack_refs.iter().position(|r| r.0 == reference) {
            let Some((_, to, ack)) = self.ack_refs.remove(at) else {
                return;
            };
            if reason == "gone" {
                return;
            }
            if ack.verified {
                self.late_acks.push((to, ack));
            } else if let Some(i) = self.incoming_at(&ack.fid) {
                if let Stage::Moving(r) = &mut self.incoming[i].stage {
                    r.ack_again(ack.resend);
                }
            }
            return;
        }
        for i in 0..self.outgoing.len() {
            let mut acts = Vec::new();
            if let Some(send) = self.outgoing[i].send.as_mut() {
                send.refused(reference, reason, to, now, &mut acts);
            }
            self.act(i, acts, now);
        }
    }

    fn ack(&mut self, to: String, ack: FileAck) {
        let reference = self.reference();
        self.ack_refs.push_back((reference, to.clone(), ack));
        if self.ack_refs.len() > ACK_REFS {
            self.ack_refs.pop_front();
        }
        self.frames.push(Frame::Ack { reference, to, ack });
    }

    // ---- time

    /// Moves what can move and expires what is due.
    pub fn tick(&mut self, p: &dyn Primitives, now: u64) {
        let slow = now >= self.ticked_at + TICK_MS;
        let shows = now >= self.shown_at + SHOW_MS;
        if slow {
            self.ticked_at = now;
        }
        if shows {
            self.shown_at = now;
        }
        while let Some(i) = self
            .incoming
            .iter()
            .position(|i| matches!(i.stage, Stage::Offered) && now >= i.until)
        {
            let fid = self.incoming.remove(i).offer.fid;
            self.events.push(FileEvent::Expired { fid });
        }
        if slow {
            for (to, ack) in std::mem::take(&mut self.late_acks) {
                self.ack(to, ack);
            }
        }
        let mut acks = Vec::new();
        for inc in &mut self.incoming {
            let Stage::Moving(r) = &mut inc.stage else {
                continue;
            };
            acks.extend(r.ack().map(|ack| (inc.from.clone(), ack)));
            let done = r.progress();
            if shows && done != inc.told {
                inc.told = done;
                self.events.push(FileEvent::Progress {
                    fid: inc.offer.fid,
                    done,
                    accepted: 0,
                    arrived: 0,
                    paused: false,
                });
            }
        }
        for (to, ack) in acks {
            self.ack(to, ack);
        }
        let mut pace = self.pace.take().unwrap_or_else(|| SendPace::new(self.paid));
        let paused = pace.wait(now) > PAUSED_MS;
        for i in 0..self.outgoing.len() {
            let mut acts = Vec::new();
            if let Some(send) = self.outgoing[i].send.as_mut().filter(|s| s.moving()) {
                if slow {
                    send.tick(now, &mut acts);
                }
                send.pump(p, &mut pace, now, &mut self.next_ref, &mut acts);
            }
            self.act(i, acts, now);
            if shows {
                self.show_outgoing(i, paused);
            }
        }
        self.pace = Some(pace);
        while let Some(i) = self
            .outgoing
            .iter()
            .position(|o| now > o.until + LATE_MS && !o.running() && o.line.is_empty())
        {
            let out = &self.outgoing[i];
            let fid = out.offer.fid;
            if out.accepted.is_empty() && out.ended.is_none() {
                self.events.push(FileEvent::Expired { fid });
            }
            self.end_outgoing(i, CancelReason::Expired);
            self.outgoing.remove(i);
        }
        self.tell_room();
    }

    fn show_outgoing(&mut self, i: usize, paused: bool) {
        let out = &mut self.outgoing[i];
        if out.accepted.is_empty() || out.ended.is_some() {
            return;
        }
        let done = match out.send.as_ref() {
            Some(send) if send.moving() => send.progress(),
            _ if out.arrived > 0 && out.line.is_empty() => out.offer.size,
            _ => 0,
        };
        let now = (
            done,
            out.accepted.len() as u32,
            out.arrived,
            paused && out.running(),
        );
        if out.told != Some(now) {
            out.told = Some(now);
            self.events.push(FileEvent::Progress {
                fid: out.offer.fid,
                done: now.0,
                accepted: now.1,
                arrived: now.2,
                paused: now.3,
            });
        }
    }

    fn tell_room(&mut self) {
        let now = (
            self.block(self.silenced),
            self.on() && self.live(),
            self.is_host && self.live(),
        );
        if self.room_told != Some(now) {
            self.room_told = Some(now);
            self.events.push(FileEvent::Room {
                block: now.0,
                on: now.1,
                can_set: now.2,
            });
        }
    }

    /// How long the room may wait for its next message.
    pub fn rest(&mut self, now: u64) -> Rest {
        let owed = |at: Option<u64>| at.is_some_and(|at| now.saturating_sub(at) < OWED_MS);
        let shell = self
            .outgoing
            .iter()
            .any(|o| o.send.as_ref().is_some_and(|s| owed(s.owed_since())))
            || self
                .incoming
                .iter()
                .any(|i| matches!(&i.stage, Stage::Moving(r) if owed(r.owed_since())));
        if shell {
            return Rest::Shell;
        }
        let waits = self.outgoing.iter().any(Outgoing::running);
        match self.pace.as_mut().map(|p| p.wait(now)) {
            Some(ms) if waits && ms > 0 => Rest::For(ms),
            _ => Rest::Idle,
        }
    }
}
