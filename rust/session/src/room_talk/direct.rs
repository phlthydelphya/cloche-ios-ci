//! One-to-one messages (app.js `sendDirect`, `onDirect`, `onDirectRefused`):
//! each pair of members talks through a two-person MLS group of its own,
//! made on the first message and bound to both members' room keys, so the
//! server, which routes the frames, can neither read nor forge them. The
//! lower client id asks (`kp-request`), the higher sends a key package
//! (`kp`), the lower makes the group and sends the Welcome (`welcome`). A
//! pair's epoch never moves, so room commits never cost a direct message.
//!
//! File share's words ([`crate::files`]) travel the same way on a [`Line`] of
//! their own: the server queues the two kinds of frame apart, and one group
//! fed by both could see its messages too far out of order to open.
//!
//! Memory only, for this call; a pair dies when either member leaves.

use std::time::{Duration, Instant};

use rustwinui_engine::files::FileEnvelope;
use rustwinui_engine::protocol::{b64, unb64_vec, Message, TYPE_DIRECT};
use zeroize::Zeroizing;

use super::{hex, Io, Refusal, RoomEvent, Talk};
use crate::talk::{self, Said};
use crate::End;

/// Wait this long for the other side before asking again (app.js DM_OPEN_MS).
const OPEN_WAIT: Duration = Duration::from_millis(4000);
const OPEN_TRIES: u32 = 3;
/// Messages typed while a pair is still being made (DM_QUEUE_MAX).
const QUEUE_MAX: usize = 20;
/// A drop's worth of words about files, and more.
const FILE_QUEUE_MAX: usize = 64;
/// The server's cap on a direct frame's base64 (direct.go maxDirectData).
const MAX_DIRECT_DATA: usize = 12288;
const KP_REQUEST: &str = "kp-request";
const KP: &str = "kp";
const WELCOME: &str = "welcome";
const MSG: &str = "msg";

/// What a pair's frames travel on. Each has pairs of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Line {
    Direct,
    File,
}

/// One pair, as this member holds it.
#[derive(Default)]
pub(super) struct Pair {
    gid: Option<Vec<u8>>,
    /// The group this one replaced, kept one step back: when both sides
    /// started at once, the other may have sealed to it before its new
    /// Welcome landed.
    prev: Option<Vec<u8>>,
    /// Messages waiting for the pair: their ids and envelopes.
    queue: Vec<(u64, Zeroizing<Vec<u8>>)>,
    tries: u32,
    /// Ask again at this time; Some while the pair is being made.
    ask_at: Option<Instant>,
}

impl Talk {
    /// Seals and sends one message to `to`, making the pair first if need be.
    pub(super) fn say_direct(
        &mut self,
        io: &mut Io,
        id: u64,
        to: String,
        bytes: Vec<u8>,
    ) -> Result<(), End> {
        self.say_pair(io, Line::Direct, id, to, Zeroizing::new(bytes))
    }

    pub(super) fn say_pair(
        &mut self,
        io: &mut Io,
        line: Line,
        id: u64,
        to: String,
        bytes: Zeroizing<Vec<u8>>,
    ) -> Result<(), End> {
        if to == self.self_id || !self.members.contains(&to) {
            self.refuse(io, line, id, Refusal::Gone);
            return Ok(());
        }
        let pair = self.pairs.entry((line, to.clone())).or_default();
        if let Some(gid) = pair.gid.clone() {
            if !self.seal_pair(io, (line, &to), &gid, id, &bytes)? {
                self.refuse(io, line, id, Refusal::Offline);
            }
            return Ok(());
        }
        let most = match line {
            Line::Direct => QUEUE_MAX,
            Line::File => FILE_QUEUE_MAX,
        };
        if pair.queue.len() >= most {
            self.refuse(io, line, id, Refusal::Rate);
            return Ok(());
        }
        pair.queue.push((id, bytes));
        if pair.ask_at.is_none() {
            self.ask(io, line, &to)?;
        }
        Ok(())
    }

    /// Asks `peer` to make the pair, or gives up after [`OPEN_TRIES`].
    fn ask(&mut self, io: &mut Io, line: Line, peer: &str) -> Result<(), End> {
        let lower = self.self_id.as_str() < peer;
        let Some(pair) = self.pairs.get_mut(&(line, peer.to_owned())) else {
            return Ok(());
        };
        if pair.gid.is_some() {
            return Ok(());
        }
        if pair.tries >= OPEN_TRIES {
            pair.tries = 0;
            pair.ask_at = None;
            for (id, _) in std::mem::take(&mut pair.queue) {
                self.refuse(io, line, id, Refusal::Offline);
            }
            return Ok(());
        }
        pair.tries += 1;
        pair.ask_at = Some(Instant::now() + OPEN_WAIT);
        if lower {
            self.send_pair(io, (line, peer), KP_REQUEST, &[], 0)
        } else {
            self.send_key_package(io, line, peer)
        }
    }

    /// Asks again for every pair whose wait is over.
    pub(super) fn ask_due(&mut self, io: &mut Io) -> Result<(), End> {
        let now = Instant::now();
        let due: Vec<(Line, String)> = self
            .pairs
            .iter()
            .filter(|(_, p)| p.ask_at.is_some_and(|t| t <= now))
            .map(|(id, _)| id.clone())
            .collect();
        for (line, peer) in due {
            self.ask(io, line, &peer)?;
        }
        Ok(())
    }

    /// Pairs with members who left die, with what was waiting for them.
    pub(super) fn drop_gone_pairs(&mut self, io: &mut Io) {
        let gone: Vec<(Line, String)> = self
            .pairs
            .keys()
            .filter(|(_, id)| !self.members.contains(id))
            .cloned()
            .collect();
        for key in gone {
            let line = key.0;
            if let Some(pair) = self.pairs.remove(&key) {
                for gid in pair.gid.iter().chain(pair.prev.iter()) {
                    io.mls.delete_group(gid);
                }
                for (id, _) in pair.queue {
                    self.refuse(io, line, id, Refusal::Gone);
                }
            }
        }
    }

    /// The pair with `peer` is `gid`: what waited for it goes out.
    fn pair_ready(&mut self, io: &mut Io, line: Line, peer: &str, gid: Vec<u8>) -> Result<(), End> {
        let pair = self.pairs.entry((line, peer.to_owned())).or_default();
        if let Some(old) = pair.gid.take().filter(|old| *old != gid) {
            if let Some(prev) = pair.prev.replace(old) {
                io.mls.delete_group(&prev);
            }
        }
        pair.gid = Some(gid.clone());
        pair.ask_at = None;
        pair.tries = 0;
        for (id, bytes) in std::mem::take(&mut pair.queue) {
            if !self.seal_pair(io, (line, peer), &gid, id, &bytes)? {
                self.refuse(io, line, id, Refusal::Offline);
            }
        }
        Ok(())
    }

    /// A `direct` frame from another member. Anything that fails is dropped.
    pub fn on_direct(&mut self, io: &mut Io, m: &Message) -> Result<(), End> {
        let data = unb64_vec(&m.data, MAX_DIRECT_DATA);
        self.on_pair(io, Line::Direct, &m.from, &m.direct_kind, data)
    }

    /// A frame of one pair; `data` is None when it did not decode.
    pub(super) fn on_pair(
        &mut self,
        io: &mut Io,
        line: Line,
        from: &str,
        kind: &str,
        data: Option<Vec<u8>>,
    ) -> Result<(), End> {
        if from == self.self_id || !self.members.iter().any(|id| id == from) {
            return Ok(());
        }
        let lower = self.self_id.as_str() < from;
        match kind {
            // Only the higher id supplies packages, a fresh one each time:
            // the asker may have lost the last, and the server paces asking.
            KP_REQUEST if !lower => {
                // Our own package is already on its way (we started too).
                let making = self
                    .pairs
                    .get(&(line, from.to_owned()))
                    .is_some_and(|p| p.ask_at.is_some() && p.gid.is_none());
                if !making {
                    self.send_key_package(io, line, from)?;
                }
            }
            KP if lower => {
                let Some(kp) = data else {
                    return Ok(());
                };
                let mut gid = [0u8; 16];
                if cloche_primitives::backend().random(&mut gid).is_err()
                    || io.mls.create_group(&gid).is_err()
                {
                    return Ok(());
                }
                let welcome =
                    match io
                        .mls
                        .add_pair_member(&gid, &kp, &self.group_id, from.as_bytes())
                    {
                        Ok(w) => w,
                        Err(_) => {
                            io.mls.delete_group(&gid);
                            return Ok(());
                        }
                    };
                self.send_pair(io, (line, from), WELCOME, &welcome, 0)?;
                self.pair_ready(io, line, from, gid.to_vec())?;
            }
            WELCOME if !lower => {
                let Some(welcome) = data else {
                    return Ok(());
                };
                if let Ok(gid) =
                    io.mls
                        .join_pair_from_welcome(&welcome, &self.group_id, from.as_bytes())
                {
                    self.pair_ready(io, line, from, gid)?;
                }
            }
            MSG => {
                let opened = data.and_then(|d| self.open_pair(io, line, from, &d));
                let Some((plain, key)) = opened else {
                    return Ok(());
                };
                match line {
                    Line::Direct => self.heard_direct(io, from, &plain, &key),
                    Line::File => self.heard_word(from, &plain),
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Opens one message of the pair with `from`: its bytes and the key MLS
    /// proves sealed them.
    fn open_pair(
        &mut self,
        io: &mut Io,
        line: Line,
        from: &str,
        sealed: &[u8],
    ) -> Option<(Zeroizing<Vec<u8>>, Vec<u8>)> {
        let pair = self.pairs.get(&(line, from.to_owned()))?;
        let gid = pair.gid.as_ref()?;
        let opened = io.mls.open_app_message(gid, sealed).or_else(|e| {
            pair.prev
                .as_ref()
                .ok_or(e)
                .and_then(|prev| io.mls.open_app_message(prev, sealed))
        });
        let (plain, sender) = opened.ok()?;
        let plain = Zeroizing::new(plain);
        // The server's `from` is only its word: the MLS sender must agree.
        let (identity, key) = (sender.identity?, sender.signature_key?);
        (identity == from.as_bytes()).then_some((plain, key))
    }

    /// Inside a pair only messages and offers of files count: no hands,
    /// reactions or names.
    fn heard_direct(&mut self, io: &mut Io, from: &str, plain: &[u8], key: &[u8]) {
        let from_name = self.names.get(from).cloned();
        if let Some(Said::Message { id, ts, body, .. }) = talk::parse(plain, false) {
            (io.event)(RoomEvent::Message {
                key: format!("{}:dm:{id}", hex(key)),
                from_name,
                from: from.to_owned(),
                claimed_name: None,
                from_host: !self.host_key.is_empty() && key == self.host_key,
                body: talk::neutralise_body(&body),
                ts,
                direct: true,
            });
        } else if let Some(FileEnvelope::Offer(offer)) = FileEnvelope::parse(plain) {
            self.offer_heard(io, from, offer, true);
        }
    }

    /// `direct-refused`: setup frames carry no ref, and their timer asks again.
    pub fn on_direct_refused(&mut self, io: &mut Io, m: &Message) {
        if m.reference == 0 {
            return;
        }
        let reason = match m.reason.as_str() {
            "size" => Refusal::Size,
            "gone" => Refusal::Gone,
            "off" => Refusal::Off,
            _ => Refusal::Rate,
        };
        self.refused_direct(io, m.reference, reason, m.retry_after_ms);
    }

    fn refuse(&mut self, io: &mut Io, line: Line, id: u64, reason: Refusal) {
        // A word about a file that can't go is a transfer that doesn't move:
        // its own timer ends it.
        if line == Line::Direct {
            self.refused_direct(io, id, reason, 0);
        }
    }

    /// One frame of a pair, on its line.
    fn send_pair(
        &mut self,
        io: &mut Io,
        (line, to): (Line, &str),
        kind: &str,
        data: &[u8],
        reference: u64,
    ) -> Result<(), End> {
        match line {
            Line::Direct => (io.send)(&Message {
                to: to.to_owned(),
                direct_kind: kind.to_owned(),
                data: b64(data),
                reference,
                ..Message::of(TYPE_DIRECT)
            }),
            Line::File => {
                self.queue_word(to, kind, data);
                Ok(())
            }
        }
    }

    fn send_key_package(&mut self, io: &mut Io, line: Line, to: &str) -> Result<(), End> {
        match io.mls.key_package() {
            Ok(kp) => self.send_pair(io, (line, to), KP, &kp, 0),
            Err(_) => Ok(()),
        }
    }

    /// Seals `bytes` in the pair `gid` and sends it. False when it could not.
    fn seal_pair(
        &mut self,
        io: &mut Io,
        (line, to): (Line, &str),
        gid: &[u8],
        id: u64,
        bytes: &[u8],
    ) -> Result<bool, End> {
        let Ok(sealed) = io.mls.create_app_message(gid, bytes) else {
            return Ok(false);
        };
        if b64(&sealed).len() > MAX_DIRECT_DATA {
            return Ok(false);
        }
        self.send_pair(io, (line, to), MSG, &sealed, id)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::{FileAsk, FileEvent};
    use crate::room_talk::Say;
    use rustwinui_engine::protocol::TYPE_FILE;

    const ROOM: &[u8] = b"room-direct";

    struct Member {
        id: &'static str,
        mls: cloche_mls::Client,
        talk: Talk,
        sent: Vec<Message>,
        events: Vec<RoomEvent>,
    }

    impl Member {
        fn with<R>(&mut self, f: impl FnOnce(&mut Talk, &mut Io) -> R) -> R {
            let sent = &mut self.sent;
            let events = &mut self.events;
            let mut send = |m: &Message| {
                sent.push(m.clone());
                Ok(())
            };
            let mut event = |e| events.push(e);
            let mut io = Io {
                mls: &mut self.mls,
                send: &mut send,
                devices: (false, true),
                away: false,
                silenced: &|_| false,
                event: &mut event,
            };
            f(&mut self.talk, &mut io)
        }

        fn say_to(&mut self, id: u64, to: &str, body: &str) {
            let bytes = talk::message(&format!("{}-{id}", self.id), 1, body, None).unwrap();
            let say = Say::Direct {
                id,
                to: to.into(),
                bytes,
            };
            self.with(|t, io| t.say(io, say)).unwrap();
        }

        fn directs(&mut self) -> Vec<Message> {
            let (direct, rest) = std::mem::take(&mut self.sent)
                .into_iter()
                .partition(|m| m.kind == TYPE_DIRECT);
            self.sent = rest;
            direct
        }

        fn heard(&self) -> Vec<(String, String, bool)> {
            self.events
                .iter()
                .filter_map(|e| match e {
                    RoomEvent::Message {
                        from, body, direct, ..
                    } => Some((from.clone(), body.clone(), *direct)),
                    _ => None,
                })
                .collect()
        }

        fn refused(&self) -> Vec<(u64, Refusal)> {
            self.events
                .iter()
                .filter_map(|e| match e {
                    RoomEvent::Refused { id, reason, .. } => Some((*id, *reason)),
                    _ => None,
                })
                .collect()
        }
    }

    /// The host, and two guests in its room with their talk started.
    fn room() -> (cloche_mls::Client, Member, Member) {
        let mut host = cloche_mls::Client::new(b"host").unwrap();
        host.create_group(ROOM).unwrap();
        let mut members = Vec::new();
        for id in ["ama", "ben"] {
            let mut mls = cloche_mls::Client::new(id.as_bytes()).unwrap();
            let added = host
                .add_member(ROOM, &mls.key_package().unwrap(), id.as_bytes())
                .unwrap();
            mls.join_from_welcome(&added.welcome).unwrap();
            if let Some(Member { mls: first, .. }) = members.first_mut() {
                first.apply_commit(ROOM, &added.commit).unwrap();
            }
            members.push(Member {
                id,
                mls,
                talk: Talk::new(ROOM.to_vec(), id, id),
                sent: Vec::new(),
                events: Vec::new(),
            });
        }
        let mut ben = members.pop().unwrap();
        let mut ama = members.pop().unwrap();
        ama.with(|t, io| t.start(io));
        ben.with(|t, io| t.start(io));
        (host, ama, ben)
    }

    /// The server: each one's direct frames reach the other, `from` stamped,
    /// until both are quiet.
    fn relay(a: &mut Member, b: &mut Member) {
        loop {
            let (to_b, to_a) = (a.directs(), b.directs());
            if to_a.is_empty() && to_b.is_empty() {
                return;
            }
            let (a_id, b_id) = (a.id, b.id);
            for (from, to, frames) in [(a_id, &mut *b, to_b), (b_id, &mut *a, to_a)] {
                for m in frames {
                    assert_eq!(m.to, to.id);
                    let m = Message {
                        from: from.into(),
                        to: String::new(),
                        reference: 0,
                        ..m
                    };
                    to.with(|t, io| t.on_direct(io, &m)).unwrap();
                }
            }
        }
    }

    #[test]
    fn two_members_talk_alone_and_the_host_reads_nothing() {
        let (mut host, mut ama, mut ben) = room();
        ama.say_to(1, "ben", "just us");
        ama.say_to(2, "ben", "still us");
        // The lower id asks, once; nothing is sealed until the pair exists.
        let kinds: Vec<&str> = ama.sent.iter().map(|m| m.direct_kind.as_str()).collect();
        assert_eq!(kinds, [KP_REQUEST]);
        relay(&mut ama, &mut ben);
        assert_eq!(
            ben.heard(),
            vec![
                ("ama".into(), "just us".into(), true),
                ("ama".into(), "still us".into(), true)
            ]
        );
        ben.say_to(1, "ama", "hi ama");
        let reply = ben.directs();
        assert_eq!(
            (
                reply.len(),
                reply[0].direct_kind.as_str(),
                reply[0].reference
            ),
            (1, MSG, 1)
        );
        // The host holds the room, not the pair.
        let sealed = unb64_vec(&reply[0].data, MAX_DIRECT_DATA).unwrap();
        assert!(host.open_app_message(ROOM, &sealed).is_err());
        ama.with(|t, io| {
            t.on_direct(
                io,
                &Message {
                    from: "ben".into(),
                    ..reply[0].clone()
                },
            )
        })
        .unwrap();
        assert_eq!(ama.heard(), vec![("ben".into(), "hi ama".into(), true)]);
        // A frame the server says is from someone else does not open as theirs.
        let forged = Message {
            from: "host".into(),
            ..reply[0].clone()
        };
        ama.with(|t, io| t.on_direct(io, &forged)).unwrap();
        assert_eq!(ama.heard().len(), 1);
        assert!(ama.refused().is_empty() && ben.refused().is_empty());
    }

    #[test]
    fn both_starting_at_once_make_one_pair() {
        let (_host, mut ama, mut ben) = room();
        ama.say_to(1, "ben", "from ama");
        ben.say_to(1, "ama", "from ben");
        relay(&mut ama, &mut ben);
        assert_eq!(ben.heard(), vec![("ama".into(), "from ama".into(), true)]);
        assert_eq!(ama.heard(), vec![("ben".into(), "from ben".into(), true)]);
    }

    #[test]
    fn a_pair_that_never_forms_or_whose_peer_leaves_says_why() {
        let (mut host, mut ama, mut ben) = room();
        ama.say_to(1, "zed", "no one");
        ama.say_to(2, "ama", "myself");
        assert_eq!(ama.refused(), vec![(1, Refusal::Gone), (2, Refusal::Gone)]);
        // No answer: asked three times, then given up.
        ama.say_to(3, "ben", "hello?");
        for _ in 0..OPEN_TRIES {
            ama.talk
                .pairs
                .get_mut(&(Line::Direct, "ben".to_owned()))
                .unwrap()
                .ask_at = Some(Instant::now());
            ama.with(|t, io| t.tick(io)).unwrap();
        }
        assert_eq!(ama.directs().len(), OPEN_TRIES as usize);
        assert_eq!(ama.refused()[2], (3, Refusal::Offline));
        // A message waiting for someone who leaves.
        ama.say_to(4, "ben", "wait for me");
        let commit = host.remove_members(ROOM, &[2]).unwrap();
        ama.mls.apply_commit(ROOM, &commit).unwrap();
        ama.with(|t, io| t.on_epoch(io));
        assert_eq!(ama.refused()[3], (4, Refusal::Gone));
        assert!(ama.talk.pairs.is_empty());
        let _ = ben.directs();
    }

    #[test]
    fn the_servers_refusals_name_the_message() {
        let (_host, mut ama, _ben) = room();
        for (reason, want) in [
            ("off", Refusal::Off),
            ("gone", Refusal::Gone),
            ("rate", Refusal::Rate),
        ] {
            let m = Message {
                reference: 7,
                reason: reason.into(),
                ..Message::of(crate::TYPE_DIRECT_REFUSED)
            };
            ama.with(|t, io| t.on_direct_refused(io, &m));
            assert_eq!(*ama.refused().last().unwrap(), (7, want));
        }
        let setup = Message {
            reason: "rate".into(),
            ..Message::of(crate::TYPE_DIRECT_REFUSED)
        };
        ama.with(|t, io| t.on_direct_refused(io, &setup));
        assert_eq!(ama.refused().len(), 3);
    }

    /// Hands `file` and `direct` frames between the two until both are quiet,
    /// and answers every offer with a yes. Returns the kind byte of each ctl
    /// frame, or the frame's own kind, in order.
    fn share(a: &mut Member, b: &mut Member) -> Vec<String> {
        let mut kinds = Vec::new();
        for _ in 0..60 {
            for turn in [true, false] {
                let (from, to) = if turn {
                    (&mut *a, &mut *b)
                } else {
                    (&mut *b, &mut *a)
                };
                from.with(|t, io| t.tick(io)).unwrap();
                let me = from.id;
                for m in std::mem::take(&mut from.sent) {
                    let m = Message {
                        from: me.into(),
                        ..m
                    };
                    if m.kind == TYPE_DIRECT {
                        to.with(|t, io| t.on_direct(io, &m)).unwrap();
                    } else if m.kind == TYPE_FILE {
                        kinds.push(match m.direct_kind.as_str() {
                            "ctl" => unb64_vec(&m.data, MAX_DIRECT_DATA).unwrap()[0].to_string(),
                            other => other.to_owned(),
                        });
                        to.with(|t, io| t.on_file(io, &m)).unwrap();
                    }
                }
                for e in std::mem::take(&mut from.events) {
                    match e {
                        RoomEvent::File(FileEvent::Offer { fid, .. }) => {
                            from.talk.ask_file(FileAsk::Accept(fid));
                        }
                        RoomEvent::File(FileEvent::Need { fid, at, len }) => {
                            let bytes = Zeroizing::new(vec![7; len as usize]);
                            from.talk.ask_file(FileAsk::Push { fid, at, bytes });
                        }
                        RoomEvent::File(FileEvent::Chunk { fid, at, bytes }) => {
                            let upto = at + bytes.len() as u32;
                            from.talk.ask_file(FileAsk::Wrote { fid, upto });
                        }
                        e => from.events.push(e),
                    }
                }
            }
        }
        kinds
    }

    fn done(m: &Member, want: impl Fn(&FileEvent) -> bool) -> bool {
        let file = |e: &RoomEvent| matches!(e, RoomEvent::File(f) if want(f));
        m.events.iter().any(file)
    }

    #[test]
    fn a_files_words_have_a_pair_of_their_own() {
        // A workspace-wide test run on Windows picks the FIPS backend, which shares no files.
        if !rustwinui_engine::files::allowed(cloche_primitives::backend()) {
            return;
        }
        let (mut host, mut ama, mut ben) = room();
        ama.say_to(1, "ben", "just us");
        relay(&mut ama, &mut ben);
        let on = talk::Switches {
            files: Some(true),
            ..talk::Switches::default()
        };
        let said = talk::state(true, true, None, false, None, Some(on)).unwrap();
        let said = Message {
            data: b64(&host.create_app_message(ROOM, &said).unwrap()),
            ..Message::of(rustwinui_engine::protocol::TYPE_CHAT)
        };
        for m in [&mut ama, &mut ben] {
            let t = std::mem::replace(&mut m.talk, Talk::new(ROOM.to_vec(), m.id, ""));
            m.talk = t.with_files(true, false);
            m.with(|t, io| t.start(io));
            m.with(|t, io| t.on_chat(io, &said));
        }
        let offer = |to: &str| FileAsk::Offer {
            to: Some(to.to_owned()),
            files: vec![(
                [9; 16],
                crate::files::NewFile {
                    name: "a.txt".into(),
                    size: 70_000,
                    mime: String::new(),
                },
            )],
        };
        ama.talk.ask_file(offer("ben"));
        let kinds = share(&mut ama, &mut ben);
        // ben, the higher id, sends the package his accept waits on.
        assert_eq!(kinds[..4], ["2", "3", "4", "4"], "{kinds:?}");
        assert_eq!(kinds.iter().filter(|k| *k == "chunk").count(), 16);
        assert!(done(&ben, |e| matches!(e, FileEvent::Received { .. })));
        assert!(done(&ama, |e| matches!(
            e,
            FileEvent::Sent { arrived: 1, .. }
        )));
        assert_eq!(ama.talk.pairs.len(), 2);
        let gid = |line| ama.talk.pairs[&(line, "ben".to_owned())].gid.clone();
        assert_ne!(gid(Line::Direct), gid(Line::File));
        // A server that never said `files` is sent none.
        let t = std::mem::replace(&mut ama.talk, Talk::new(ROOM.to_vec(), "ama", ""));
        ama.talk = t.with_files(false, false);
        ama.with(|t, io| t.start(io));
        ama.with(|t, io| t.on_chat(io, &said));
        ama.talk.ask_file(offer("ben"));
        assert!(share(&mut ama, &mut ben).is_empty());
        assert!(done(&ama, |e| matches!(e, FileEvent::NotOffered { .. })));
    }
}
