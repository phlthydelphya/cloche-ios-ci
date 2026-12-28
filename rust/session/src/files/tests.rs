//! Members' [`Files`] joined by a stand-in for the room: words arrive as the
//! two-person groups would bring them, and chunks and acks as the server
//! would. Each member's shell keeps its files in memory.

use std::collections::BTreeMap;

use cloche_primitives::all_backends;

use super::*;

const MIB: usize = 1 << 20;

/// The standard build's backend. A workspace-wide test run on Windows also carries the FIPS one,
/// which `backend()` then picks and which shares no files.
fn standard() -> &'static dyn Primitives {
    all_backends()
        .into_iter()
        .find(|p| allowed(*p))
        .expect("tests carry the standard backend")
}

struct Member {
    files: Files,
    /// What this member's shell reads, and what it writes.
    disk: BTreeMap<FileId, Vec<u8>>,
    got: BTreeMap<FileId, Vec<u8>>,
    events: Vec<FileEvent>,
    /// The shell says each piece is written.
    writes: bool,
    reads: bool,
}

impl Member {
    fn has(&self, want: impl Fn(&FileEvent) -> bool) -> bool {
        self.events.iter().any(want)
    }
}

struct Room {
    at: BTreeMap<String, Member>,
    now: u64,
    paid: bool,
    chunks: usize,
    /// Changes or passes a frame on its way. One it stops is refused as
    /// `busy`, or lost without a word when the line is `dead`.
    line: Box<dyn FnMut(&mut Frame) -> bool>,
    dead: bool,
}

impl Room {
    fn new(paid: bool, ids: &[&str]) -> Self {
        let mut at = BTreeMap::new();
        for id in ids {
            at.insert(
                (*id).to_owned(),
                Member {
                    files: Files::new(standard(), true, paid, id),
                    disk: BTreeMap::new(),
                    got: BTreeMap::new(),
                    events: Vec::new(),
                    writes: true,
                    reads: true,
                },
            );
        }
        let mut room = Self {
            at,
            now: 1_000,
            paid,
            chunks: 0,
            line: Box::new(|_| true),
            dead: false,
        };
        room.roster();
        room
    }

    /// A room whose host has turned sharing on.
    fn open(paid: bool, ids: &[&str]) -> Self {
        let mut room = Self::new(paid, ids);
        room.share(true);
        room
    }

    fn m(&mut self, id: &str) -> &mut Member {
        self.at.get_mut(id).unwrap()
    }

    fn roster(&mut self) {
        let ids: Vec<String> = self.at.keys().cloned().collect();
        for (id, m) in &mut self.at {
            m.files.roster(&ids, id == "host", self.now);
        }
    }

    fn share(&mut self, on: bool) {
        let now = self.now;
        let host = self.m("host");
        host.files.ask(standard(), FileAsk::Share(on), now);
        assert!(std::mem::take(&mut host.files.share_due));
        let said = host.files.said_switch();
        for (id, m) in &mut self.at {
            if id != "host" {
                m.files.heard_switch(said, now);
            }
        }
    }

    fn ask(&mut self, id: &str, ask: FileAsk) {
        let now = self.now;
        self.m(id).files.ask(standard(), ask, now);
    }

    fn offer(&mut self, from: &str, to: Option<&str>, files: &[&[u8]]) -> Vec<FileId> {
        let named: Vec<(FileId, NewFile)> = files
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let file = NewFile {
                    name: format!("report {i}.pdf"),
                    size: f.len() as u64,
                    mime: "application/pdf".into(),
                };
                (random_id(standard()).unwrap(), file)
            })
            .collect();
        let fids: Vec<FileId> = named.iter().map(|(fid, _)| *fid).collect();
        for (fid, f) in fids.iter().zip(files) {
            self.m(from).disk.insert(*fid, f.to_vec());
        }
        let to = to.map(str::to_owned);
        self.ask(from, FileAsk::Offer { to, files: named });
        fids
    }

    /// One turn of every member's room, and its shell.
    fn turn(&mut self) {
        self.now += 10;
        let now = self.now;
        let ids: Vec<String> = self.at.keys().cloned().collect();
        for id in &ids {
            let m = self.m(id);
            m.files.tick(standard(), now);
            let (tells, frames) = (
                std::mem::take(&mut m.files.tells),
                std::mem::take(&mut m.files.frames),
            );
            if let Some((fid, to, offer)) = m.files.next_offer(now) {
                m.files.saying(fid, to.is_none(), now);
                if to.is_none() {
                    m.files.echoed(fid, false, now);
                }
                let FileEnvelope::Offer(offer) = offer else {
                    panic!("not an offer")
                };
                for (other, o) in &mut self.at {
                    if other != id && to.as_ref().is_none_or(|t| t == other) {
                        let how = (false, to.is_some());
                        o.files.offer_heard(id, None, how, offer.clone(), now);
                    }
                }
            }
            for (to, word) in tells {
                let word = FileEnvelope::parse(&word.build().unwrap()).unwrap();
                if let Some(m) = self.at.get_mut(&to) {
                    m.files.word(standard(), id, word, now);
                }
            }
            for mut frame in frames {
                if self.dead {
                    continue;
                }
                if !(self.line)(&mut frame) {
                    let (Frame::Chunk { reference, .. } | Frame::Ack { reference, .. }) = frame;
                    self.m(id).files.refused(reference, "busy", None, now);
                    continue;
                }
                match frame {
                    Frame::Chunk { tos, data, .. } => {
                        self.chunks += 1;
                        for to in tos {
                            if let Some(m) = self.at.get_mut(&to) {
                                m.files.chunk(standard(), id, &data, now);
                            }
                        }
                    }
                    Frame::Ack { to, ack, .. } => {
                        if let Some(m) = self.at.get_mut(&to) {
                            m.files.ack_heard(id, &ack, now);
                        }
                    }
                }
            }
            self.shell(id);
        }
    }

    fn shell(&mut self, id: &str) {
        let now = self.now;
        let m = self.m(id);
        for e in std::mem::take(&mut m.files.events) {
            match &e {
                FileEvent::Need { fid, at, len } if m.reads => {
                    let (at, len) = (*at as usize, *len as usize);
                    let bytes = Zeroizing::new(m.disk[fid][at..at + len].to_vec());
                    let (fid, at) = (*fid, at as u32);
                    let push = FileAsk::Push { fid, at, bytes };
                    m.files.ask(standard(), push, now);
                }
                FileEvent::Chunk { fid, at, bytes } => {
                    let got = m.got.entry(*fid).or_default();
                    assert_eq!(got.len(), *at as usize, "in order");
                    got.extend_from_slice(bytes);
                    let (fid, upto) = (*fid, got.len() as u32);
                    if m.writes {
                        m.files.ask(standard(), FileAsk::Wrote { fid, upto }, now);
                    }
                }
                _ => {}
            }
            m.events.push(e);
        }
    }

    fn turns(&mut self, n: usize) {
        for _ in 0..n {
            self.turn();
        }
    }

    fn until(&mut self, id: &str, want: impl Fn(&FileEvent) -> bool) {
        for _ in 0..3_000 {
            if self.m(id).has(&want) {
                return;
            }
            self.turn();
        }
        let e = &self.m(id).events;
        panic!("never came: {:?}", &e[e.len().saturating_sub(5)..]);
    }

    fn leaves(&mut self, id: &str) {
        self.at.remove(id);
        self.roster();
    }
}

fn content(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 31 + i / 251) as u8).collect()
}

fn offered(e: &FileEvent) -> bool {
    matches!(e, FileEvent::Offer { .. })
}

fn moving(e: &FileEvent) -> bool {
    matches!(e, FileEvent::Chunk { .. })
}

#[test]
fn a_file_arrives_whole_for_everyone_who_accepts() {
    let mut r = Room::open(false, &["host", "ama", "ben", "cy"]);
    let data = content(MIB + 70_001);
    let fid = r.offer("host", None, &[&data])[0];
    r.until("ama", offered);
    r.ask("ama", FileAsk::Accept(fid));
    r.ask("ben", FileAsk::Accept(fid));
    r.ask("cy", FileAsk::Decline(fid));
    r.until("host", |e| matches!(e, FileEvent::Sent { arrived: 2, .. }));
    for id in ["ama", "ben"] {
        assert!(r.m(id).has(|e| *e == FileEvent::Received { fid }));
        assert!(r.m(id).got[&fid] == data);
    }
    assert!(r.m("cy").got.is_empty());
    assert_eq!(r.chunks, 32, "one frame for both, padding included");
    let host = r.m("host");
    assert!(!host.has(|e| matches!(e, FileEvent::Closed { .. })));
    // The offer still stands, until its time is up.
    r.now += u64::from(OFFER_LIFETIME_MS) + LATE_MS;
    r.turn();
    let host = r.m("host");
    assert!(host.has(|e| *e == FileEvent::Closed { fid }));
    assert!(host.files.outgoing.is_empty());
}

#[test]
fn an_empty_file_arrives_and_asks_the_shell_for_nothing() {
    let mut r = Room::open(false, &["host", "ama"]);
    let fid = r.offer("ama", Some("host"), &[b""])[0];
    r.until("host", offered);
    r.ask("host", FileAsk::Accept(fid));
    r.until("host", |e| *e == FileEvent::Received { fid });
    r.until("ama", |e| matches!(e, FileEvent::Sent { .. }));
    assert!(!r.m("ama").has(|e| matches!(e, FileEvent::Need { .. })));
}

#[test]
fn a_receiver_with_a_full_disk_buffer_does_not_hold_the_others() {
    let mut r = Room::open(false, &["host", "ama", "ben"]);
    let data = content(2 * MIB);
    r.m("ben").writes = false;
    let fid = r.offer("host", None, &[&data])[0];
    r.until("ama", offered);
    r.ask("ama", FileAsk::Accept(fid));
    r.ask("ben", FileAsk::Accept(fid));
    r.until("ama", |e| *e == FileEvent::Received { fid });
    let got = r.m("ben").got[&fid].len();
    assert!(got <= 2 * CHUNK, "no more than its credit: {got}");
    // It writes what it has, and catches up.
    r.m("ben").writes = true;
    let upto = got as u32;
    r.ask("ben", FileAsk::Wrote { fid, upto });
    r.until("ben", |e| *e == FileEvent::Received { fid });
    assert!(r.m("ben").got[&fid] == data);
}

const CHUNK: usize = rustwinui_engine::files::CHUNK_BYTES;

#[test]
fn refused_chunks_and_acks_are_made_good() {
    let mut r = Room::open(false, &["host", "ama"]);
    let data = content(MIB);
    let mut n = 0;
    r.line = Box::new(move |_| {
        n += 1;
        n % 7 != 3
    });
    let fid = r.offer("host", None, &[&data])[0];
    r.until("ama", offered);
    r.ask("ama", FileAsk::Accept(fid));
    r.until("ama", |e| *e == FileEvent::Received { fid });
    r.until("host", |e| matches!(e, FileEvent::Sent { arrived: 1, .. }));
    assert!(r.m("ama").got[&fid] == data);
}

#[test]
fn an_altered_chunk_ends_it_and_nothing_is_kept() {
    let mut r = Room::open(false, &["host", "ama"]);
    let mut n = 0;
    r.line = Box::new(move |f| {
        if let Frame::Chunk { data, .. } = f {
            n += 1;
            if n == 5 {
                data[4_000] ^= 1;
            }
        }
        true
    });
    let fid = r.offer("host", None, &[&content(MIB)])[0];
    r.until("ama", offered);
    r.ask("ama", FileAsk::Accept(fid));
    let why = CancelReason::Bad;
    r.until("ama", |e| *e == FileEvent::Failed { fid, why });
    r.until("host", |e| matches!(e, FileEvent::Failed { .. }));
    assert!(!r.m("ama").has(|e| matches!(e, FileEvent::Received { .. })));
    assert!(r.m("ama").files.incoming.is_empty());
}

#[test]
fn another_accepter_cannot_pass_off_a_file_of_its_own() {
    let mut r = Room::open(false, &["host", "ama", "ben"]);
    r.m("ben").writes = false; // ben holds the key while ama is still receiving
    let fid = r.offer("host", None, &[&content(MIB)])[0];
    r.until("ama", offered);
    r.ask("ama", FileAsk::Accept(fid));
    r.ask("ben", FileAsk::Accept(fid));
    r.until("ama", moving);
    let now = r.now;
    let before = r.m("ama").files.incoming[0].stage.opened();
    // Its chunks and its hash are not the sender's, so they are not looked at.
    let mut frame = vec![0; rustwinui_engine::files::FRAME_BYTES];
    frame[..16].copy_from_slice(&fid);
    r.m("ama").files.chunk(standard(), "ben", &frame, now);
    let word = FileEnvelope::Cancel {
        fid,
        why: CancelReason::Sender,
    };
    r.m("ama").files.word(standard(), "ben", word, now);
    assert_eq!(r.m("ama").files.incoming[0].stage.opened(), before);
    r.until("ama", |e| *e == FileEvent::Received { fid });
}

impl Stage {
    fn opened(&self) -> Option<u32> {
        match self {
            Stage::Moving(r) => Some(r.place().next),
            _ => None,
        }
    }
}

#[test]
fn either_side_can_cancel_and_the_key_goes() {
    for by_sender in [true, false] {
        let mut r = Room::open(false, &["host", "ama"]);
        let fid = r.offer("host", None, &[&content(4 * MIB)])[0];
        r.until("ama", offered);
        r.ask("ama", FileAsk::Accept(fid));
        r.until("ama", moving);
        r.ask(if by_sender { "host" } else { "ama" }, FileAsk::Cancel(fid));
        r.turns(3);
        assert!(r
            .m("ama")
            .has(|e| *e == FileEvent::Cancelled { fid, by_sender }));
        assert!(r.m("ama").files.incoming.is_empty());
        let host = r.m("host");
        assert!(!host.files.outgoing[0].running());
        assert_eq!(host.files.outgoing[0].key.is_none(), by_sender);
        let by = "ama".to_owned();
        assert_eq!(
            host.has(|e| *e
                == FileEvent::Dropped {
                    fid,
                    by: by.clone()
                }),
            !by_sender
        );
        assert_eq!(host.has(|e| *e == FileEvent::Closed { fid }), by_sender);
        let before = r.chunks;
        r.turns(20);
        assert_eq!(r.chunks, before, "nothing more goes out");
    }
}

#[test]
fn a_member_who_leaves_ends_only_its_own_part() {
    let mut r = Room::open(false, &["host", "ama", "ben"]);
    let fid = r.offer("ama", None, &[&content(2 * MIB)])[0];
    r.until("ben", offered);
    r.ask("host", FileAsk::Accept(fid));
    r.ask("ben", FileAsk::Accept(fid));
    r.until("ben", moving);
    r.leaves("ben");
    r.until("host", |e| *e == FileEvent::Received { fid });
    r.until("ama", |e| matches!(e, FileEvent::Sent { arrived: 1, .. }));

    // The sender leaving ends it for the receiver.
    let fid = r.offer("ama", None, &[&content(2 * MIB)])[0];
    r.until(
        "host",
        |e| matches!(e, FileEvent::Offer { fid: f, .. } if *f == fid),
    );
    r.ask("host", FileAsk::Accept(fid));
    r.until(
        "host",
        |e| matches!(e, FileEvent::Chunk { fid: f, .. } if *f == fid),
    );
    r.leaves("ama");
    let why = CancelReason::Left;
    r.until("host", |e| *e == FileEvent::Failed { fid, why });
}

#[test]
fn sharing_starts_off_and_a_free_host_can_turn_it_on_and_off() {
    let mut r = Room::new(false, &["host", "ama"]);
    r.turn();
    let room = |block, on, can_set| FileEvent::Room { block, on, can_set };
    assert!(r
        .m("host")
        .has(|e| *e == room(Some(FileBlock::Off), false, true)));
    assert!(r
        .m("ama")
        .has(|e| *e == room(Some(FileBlock::NotHeard), false, false)));
    assert_eq!(r.m("host").files.said_switch(), Some(false));
    r.offer("host", None, &[b"x"]);
    r.turn();
    let blocked = |e: &FileEvent| {
        matches!(
            e,
            FileEvent::NotOffered {
                why: FileProblem::Blocked,
                ..
            }
        )
    };
    assert!(r.m("host").has(blocked));
    // A guest's own switch does nothing.
    r.ask("ama", FileAsk::Share(true));
    assert!(!r.m("ama").files.on() && !r.m("ama").files.share_due);

    r.share(true);
    let fid = r.offer("ama", None, &[&content(4 * MIB)])[0];
    r.until("host", offered);
    r.ask("host", FileAsk::Accept(fid));
    r.until("host", moving);
    let waiting = r.offer("ama", None, &[b"y"])[0];
    r.until(
        "host",
        |e| matches!(e, FileEvent::Offer { fid: f, .. } if *f == waiting),
    );
    r.share(false);
    r.turns(2);
    let why = CancelReason::Off;
    assert!(r.m("host").has(|e| *e == FileEvent::Failed { fid, why }));
    assert!(r
        .m("host")
        .has(|e| *e == FileEvent::Withdrawn { fid: waiting }));
    assert!(r.m("ama").has(|e| *e == FileEvent::Failed { fid, why }));
    assert!(r.m("ama").has(|e| *e == FileEvent::Closed { fid }));
    // A host that says nothing (an older app) leaves it off.
    r.share(true);
    let now = r.now;
    r.m("ama").files.heard_switch(None, now);
    assert!(!r.m("ama").files.on());
}

#[test]
fn a_newcomer_hides_offers_until_the_host_has_spoken() {
    let mut r = Room::open(false, &["host", "ama"]);
    let m = Files::new(standard(), true, false, "new");
    r.at.insert(
        "new".into(),
        Member {
            files: m,
            disk: BTreeMap::new(),
            got: BTreeMap::new(),
            events: Vec::new(),
            writes: true,
            reads: true,
        },
    );
    r.roster();
    let fid = r.offer("host", None, &[b"x"])[0];
    r.until("ama", offered);
    assert!(!r.m("new").has(offered));
    r.ask("new", FileAsk::Accept(fid));
    assert!(r.m("new").files.tells.is_empty());
}

/// The backend of a FIPS build is a validated module; everything else of it
/// is the ordinary one.
#[test]
fn a_fips_build_offers_nothing_and_shows_no_offer() {
    let mut r = Room::open(false, &["ama", "host"]);
    for id in ["ama", "host"] {
        r.m(id).files.allowed = false;
    }
    let fid = r.offer("host", None, &[b"x"])[0];
    r.turns(3);
    let blocked = |e: &FileEvent| {
        matches!(
            e,
            FileEvent::NotOffered {
                why: FileProblem::Blocked,
                ..
            }
        )
    };
    assert!(r.m("host").has(blocked) && r.m("host").files.outgoing.is_empty());
    let room = FileEvent::Room {
        block: Some(FileBlock::Fips),
        on: false,
        can_set: false,
    };
    assert!(r.m("host").has(|e| *e == room) && r.m("ama").has(|e| *e == room));
    let offer = FileOffer {
        fid,
        name: "a.txt".into(),
        size: 1,
        mime: String::new(),
        expires_ms: 1_000,
        drop: None,
    };
    let now = r.now;
    let ama = r.m("ama");
    ama.files
        .offer_heard("host", None, (false, false), offer, now);
    ama.files.ask(standard(), FileAsk::Accept(fid), now);
    assert!(ama.files.incoming.is_empty() && ama.files.tells.is_empty());
    r.ask("host", FileAsk::Share(true));
    assert!(!r.m("host").files.live() && !r.m("host").files.share_due);
}

#[test]
fn guests_are_silenced_with_guest_chat_off() {
    let mut r = Room::open(false, &["host", "ama"]);
    let offer = FileOffer {
        fid: [3; 16],
        name: "a.txt".into(),
        size: 1,
        mime: String::new(),
        expires_ms: 1_000,
        drop: None,
    };
    let now = r.now;
    let host = &mut r.m("host").files;
    host.offer_heard("ama", None, (true, false), offer, now);
    assert!(host.incoming.is_empty());
    r.m("ama").files.silenced = true;
    r.offer("ama", None, &[b"x"]);
    assert!(r.m("ama").files.outgoing.is_empty());
}

#[test]
fn the_caps_of_free_and_together_rooms() {
    let ids: Vec<String> = (0..12).map(|i| format!("m{i:02}")).collect();
    for (paid, most) in [(false, 8), (true, 10)] {
        let mut all = vec!["host"];
        all.extend(ids.iter().map(String::as_str));
        let mut r = Room::open(paid, &all);
        assert_eq!(r.paid, paid);
        let fid = r.offer("host", None, &[b"small"])[0];
        r.until("m00", offered);
        for id in &ids {
            r.ask(id, FileAsk::Accept(fid));
        }
        r.turns(4);
        assert_eq!(r.m("host").files.outgoing[0].accepted.len(), most);
        let late = ids
            .iter()
            .filter(|id| {
                r.at[*id].has(|e| {
                    matches!(
                        e,
                        FileEvent::Failed {
                            why: CancelReason::Expired,
                            ..
                        }
                    )
                })
            })
            .count();
        assert_eq!(late, 12 - most);
    }
    let refused = |paid, sizes: &[u64]| {
        let r = Room::open(paid, &["host", "ama"]);
        let files: Vec<_> = sizes
            .iter()
            .map(|size| {
                let (name, mime) = (String::new(), String::new());
                let size = *size;
                ([0; 16], NewFile { name, size, mime })
            })
            .collect();
        r.at["host"].files.problem_with(None, &files, 0)
    };
    let mib = |n: u64| n << 20;
    assert_eq!(refused(false, &[mib(25)]), None);
    assert_eq!(
        refused(false, &[mib(25) + 1]),
        Some(FileProblem::TooBig(MAX_FILE_FREE))
    );
    assert_eq!(refused(false, &[1, 1]), Some(FileProblem::OneAtATime));
    assert_eq!(refused(true, &[mib(100)]), None);
    assert_eq!(
        refused(true, &[mib(100) + 1]),
        Some(FileProblem::TooBig(MAX_FILE_TOGETHER))
    );
    assert_eq!(refused(true, &[mib(100); 5]), None);
    assert_eq!(refused(true, &[mib(84); 6]), Some(FileProblem::DropTooBig));
    assert_eq!(refused(true, &[1; 21]), Some(FileProblem::TooMany));
}

#[test]
fn a_together_drop_goes_three_at_a_time() {
    let mut r = Room::open(true, &["host", "ama"]);
    let data: Vec<Vec<u8>> = (1..=4).map(|n| content(n * 40_000)).collect();
    let files: Vec<&[u8]> = data.iter().map(Vec::as_slice).collect();
    let fids = r.offer("host", None, &files);
    r.turns(8);
    for fid in &fids {
        r.ask("ama", FileAsk::Accept(*fid));
    }
    r.turn();
    r.turn();
    let running = r.m("host").files.outgoing.iter().filter(|o| o.running());
    assert_eq!(running.count(), 3);
    for (fid, data) in fids.iter().zip(&data) {
        r.until("ama", |e| *e == FileEvent::Received { fid: *fid });
        assert!(r.m("ama").got[fid] == *data);
    }
}

#[test]
fn a_file_the_shell_cannot_read_ends_for_everyone() {
    let mut r = Room::open(false, &["host", "ama"]);
    r.m("host").reads = false;
    let fid = r.offer("host", None, &[&content(MIB)])[0];
    r.until("ama", offered);
    r.ask("ama", FileAsk::Accept(fid));
    r.until("host", |e| matches!(e, FileEvent::Need { .. }));
    // It says nothing at all: the engine gives up by itself.
    r.now += 31_000;
    r.turns(3);
    let why = CancelReason::Bad;
    assert!(r.m("host").has(|e| *e == FileEvent::Failed { fid, why }));
    assert!(r.m("ama").has(|e| *e == FileEvent::Failed { fid, why }));
}

#[test]
fn a_file_that_changed_since_it_was_offered_is_not_sent() {
    let mut r = Room::open(false, &["host", "ama"]);
    let fid = r.offer("host", None, &[&content(MIB)])[0];
    r.until("ama", offered);
    r.m("host").reads = false;
    r.ask("ama", FileAsk::Accept(fid));
    r.until("host", |e| matches!(e, FileEvent::Need { .. }));
    let bytes = Zeroizing::new(vec![1; 10]); // shorter than the offer said
    r.ask("host", FileAsk::Push { fid, at: 0, bytes });
    r.turns(3);
    assert!(r.m("host").has(|e| *e == FileEvent::Closed { fid }));
    assert!(r.m("ama").has(|e| matches!(e, FileEvent::Failed { .. })));
    assert_eq!(r.chunks, 0);
}

#[test]
fn a_receiver_that_goes_quiet_is_let_go() {
    let mut r = Room::open(false, &["host", "ama"]);
    let fid = r.offer("host", None, &[&content(2 * MIB)])[0];
    r.until("ama", offered);
    r.ask("ama", FileAsk::Accept(fid));
    r.until("ama", moving);
    r.dead = true;
    r.turns(3);
    r.now += 31_000;
    r.turns(3);
    assert!(r.m("host").has(|e| matches!(e, FileEvent::Failed { .. })));
    let why = CancelReason::Expired;
    assert!(r.m("ama").has(|e| *e == FileEvent::Failed { fid, why }));
}

#[test]
fn offers_run_out_and_one_person_can_ask_only_so_much() {
    let mut r = Room::open(false, &["host", "ama"]);
    for _ in 0..5 {
        r.offer("host", None, &[b"x"]);
    }
    r.turns(8);
    let count = r.m("ama").events.iter().filter(|e| offered(e)).count();
    assert_eq!(count, MAX_PENDING_PER_SENDER);
    let waiting = |e: &FileEvent| {
        matches!(
            e,
            FileEvent::NotOffered {
                why: FileProblem::Waiting,
                ..
            }
        )
    };
    assert!(r.m("host").has(waiting));
    r.now += u64::from(OFFER_LIFETIME_MS);
    r.turn();
    let expired = |e: &&FileEvent| matches!(e, FileEvent::Expired { .. });
    assert_eq!(r.m("ama").events.iter().filter(expired).count(), 4);
}

#[test]
fn the_pace_is_the_servers() {
    let mut pace = SendPace::new(false);
    let mut now = 5;
    let mut sent = 0;
    while pace.wait(now) == 0 {
        pace.took(now);
        sent += 1;
    }
    assert_eq!(sent, 24, "1.5 MiB at once");
    // 64 MiB in ten minutes, then a wait for the first to age.
    while sent < 1_024 {
        now += pace.wait(now);
        pace.took(now);
        sent += 1;
    }
    let wait = pace.wait(now);
    assert!((540_000..=600_000).contains(&wait), "{wait}");
    let mut paid = SendPace::new(true);
    for _ in 0..3_000 {
        now += paid.wait(now);
        paid.took(now);
    }
    assert!(paid.wait(now) <= 16);
}

#[test]
fn credit_starts_at_two_and_follows_the_line() {
    use policy::Credit;
    let mut c = Credit::new(1_600);
    assert!(c.grant(0, 48, 48));
    assert_eq!(c.limit, 2);
    let mut now = 0;
    for _ in 0..40 {
        now += 10;
        c.took(now);
        c.grant(now, 48, 48);
    }
    assert_eq!(c.in_flight(), 16, "a quick line opens it");
    now += 2_000;
    c.took(now);
    c.grant(now, 48, 48);
    assert_eq!(c.in_flight(), 15);
    for _ in 0..15 {
        c.took(now);
    }
    c.grant(now, 48, 48);
    assert_eq!(c.in_flight(), 8, "a slow one halves it, once a window");
    assert!(!Credit::new(16).grant(0, 48, 0), "no room left for anyone");
}
