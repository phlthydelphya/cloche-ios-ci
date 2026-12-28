//! File share between native members through a real meet-signal: a free room
//! whose host turns it on, and transfers that finish, are cancelled, and go on
//! while people come and go.
//!
//! Run: scripts/e2e-signal.sh (CLOCHE_E2E_ORIGIN names the server).

use std::collections::HashMap;
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use cloche_session::files::{CancelReason, FileEvent, FileId, NewFile};
use cloche_session::{Answer, Directive, Door, InviteLink, Listener, RoomEvent, Step};

const T: Duration = Duration::from_secs(20);
const MIB: usize = 1 << 20;

/// One member: its room on one thread, its shell on another. The shell reads
/// from `disk`, writes to `got`, and passes every event on.
struct Member {
    door: Arc<Door>,
    disk: Arc<Mutex<HashMap<FileId, Vec<u8>>>>,
    got: Arc<Mutex<HashMap<FileId, Vec<u8>>>>,
    events: mpsc::Receiver<RoomEvent>,
    walk: thread::JoinHandle<cloche_session::End>,
}

struct Heard(mpsc::Sender<RoomEvent>);

impl Listener for Heard {
    fn step(&mut self, _: Step) {}
    fn room(&mut self, e: RoomEvent) {
        let _ = self.0.send(e);
    }
}

impl Member {
    fn new(run: impl FnOnce(&Door, &mut Heard) -> cloche_session::End + Send + 'static) -> Self {
        let door = Arc::new(Door::new());
        let (heard, room) = mpsc::channel();
        let d = Arc::clone(&door);
        let walk = thread::spawn(move || run(&d, &mut Heard(heard)));
        let disk = Arc::new(Mutex::new(HashMap::<FileId, Vec<u8>>::new()));
        let got = Arc::new(Mutex::new(HashMap::<FileId, Vec<u8>>::new()));
        let (out, events) = mpsc::channel();
        let (d, from, to) = (Arc::clone(&door), Arc::clone(&disk), Arc::clone(&got));
        thread::spawn(move || {
            for e in room {
                match &e {
                    RoomEvent::File(FileEvent::Need { fid, at, len }) => {
                        let (at, len) = (*at as usize, *len as usize);
                        let bytes = from.lock().unwrap()[fid][at..at + len].to_vec();
                        d.push_file(*fid, at as u32, bytes);
                    }
                    RoomEvent::File(FileEvent::Chunk { fid, at, bytes }) => {
                        let mut to = to.lock().unwrap();
                        let file = to.entry(*fid).or_default();
                        assert_eq!(file.len(), *at as usize);
                        file.extend_from_slice(bytes);
                        d.wrote_file(*fid, file.len() as u32);
                    }
                    // The host lets everyone in.
                    RoomEvent::Knocks(waiting) => {
                        for w in waiting {
                            d.answer(&w.id, Answer::LetIn);
                        }
                    }
                    _ => {}
                }
                let _ = out.send(e);
            }
        });
        Self {
            door,
            disk,
            got,
            events,
            walk,
        }
    }

    fn guest(link: &str, name: &'static str) -> Self {
        let link = link.to_owned();
        Self::new(move |d, h| d.enter(&link, name, h))
    }

    fn wait<R>(&self, what: &str, mut want: impl FnMut(&RoomEvent) -> Option<R>) -> R {
        let until = Instant::now() + T;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            let e = self
                .events
                .recv_timeout(left)
                .unwrap_or_else(|_| panic!("no {what} in time"));
            if let Some(r) = want(&e) {
                return r;
            }
        }
    }

    fn file<R>(&self, what: &str, mut want: impl FnMut(&FileEvent) -> Option<R>) -> R {
        self.wait(what, |e| match e {
            RoomEvent::File(f) => want(f),
            _ => None,
        })
    }

    fn sees(&self, what: &str, event: &FileEvent) {
        self.file(what, |e| (e == event).then_some(()));
    }

    fn can_send(&self) {
        self.file("sharing on", |e| {
            matches!(e, FileEvent::Room { block: None, .. }).then_some(())
        });
    }

    fn offered(&self) -> (FileId, bool) {
        self.file("an offer", |e| match e {
            FileEvent::Offer { fid, direct, .. } => Some((*fid, *direct)),
            _ => None,
        })
    }

    /// The transfer is well under way.
    fn halfway(&self, fid: FileId, size: usize) {
        self.file("some of the file", |e| match e {
            FileEvent::Chunk { fid: f, at, .. } if *f == fid => {
                (*at as usize > size / 3).then_some(())
            }
            _ => None,
        });
    }

    fn offer(&self, to: Option<&str>, data: &[u8]) -> FileId {
        let file = NewFile {
            name: "report.pdf".into(),
            size: data.len() as u64,
            mime: "application/pdf".into(),
        };
        // Held while the room names it, so the shell can't look too early.
        let mut disk = self.disk.lock().unwrap();
        let fid = self.door.offer_files(to, vec![file]).unwrap()[0];
        disk.insert(fid, data.to_vec());
        fid
    }

    fn people(&self, n: usize) -> Vec<(String, bool)> {
        self.wait("the people", |e| match e {
            RoomEvent::People(p) if p.len() == n => {
                Some(p.iter().map(|p| (p.id.clone(), p.you)).collect())
            }
            _ => None,
        })
    }

    fn leaves(self) {
        self.door.cancel();
        let _ = self.walk.join();
    }
}

fn host() -> (Member, String) {
    let origin = std::env::var("CLOCHE_E2E_ORIGIN").expect("CLOCHE_E2E_ORIGIN");
    let host = Member::new(move |d, h| d.host(&origin, "Hal", h));
    let link = host.wait("the invite", |e| match e {
        RoomEvent::Invite(InviteLink::Live(link)) => Some(link.to_string()),
        _ => None,
    });
    (host, link)
}

fn content(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 31 + i / 251) as u8).collect()
}

#[test]
#[ignore = "needs a running meet-signal: scripts/e2e-signal.sh"]
fn a_file_reaches_two_people_while_a_third_comes_in() {
    let (host, link) = host();
    let ama = Member::guest(&link, "Ama");
    host.people(2);
    let ben = Member::guest(&link, "Ben");
    host.people(3);
    ama.file("sharing off", |e| {
        matches!(e, FileEvent::Room { on: false, .. }).then_some(())
    });
    assert!(host.door.set_file_share(true));
    for m in [&host, &ama, &ben] {
        m.can_send();
    }
    let data = content(5 * MIB + 12_345);
    let fid = ama.offer(None, &data);
    for m in [&host, &ben] {
        assert_eq!(m.offered(), (fid, false));
        assert!(m.door.accept_file(fid));
    }
    ben.halfway(fid, data.len());
    // The room moves to a new epoch, and the newcomer hears the switch.
    let cy = Member::guest(&link, "Cy");
    cy.can_send();
    for m in [&host, &ben] {
        m.sees("the whole file", &FileEvent::Received { fid });
        assert!(m.got.lock().unwrap()[&fid] == data);
    }
    ama.sees("both arrived", &FileEvent::Sent { fid, arrived: 2 });

    // One person's file goes to that person.
    let host_id = host.people_now();
    let fid = cy.offer(Some(&host_id), b"just you");
    assert_eq!(host.offered(), (fid, true));
    host.door.accept_file(fid);
    host.sees("the small file", &FileEvent::Received { fid });
    assert_eq!(host.got.lock().unwrap()[&fid], b"just you");
    for m in [cy, ben, ama, host] {
        m.leaves();
    }
}

#[test]
#[ignore = "needs a running meet-signal: scripts/e2e-signal.sh"]
fn a_transfer_ends_when_cancelled_removed_or_turned_off() {
    let (host, link) = host();
    let ama = Member::guest(&link, "Ama");
    let ben = Member::guest(&link, "Ben");
    let people = host.people(3);
    host.door.set_file_share(true);
    for m in [&ama, &ben] {
        m.can_send();
    }
    let data = content(5 * MIB);

    // One receiver cancels; the other's goes on.
    let fid = host.offer(None, &data);
    for m in [&ama, &ben] {
        m.offered();
        m.door.accept_file(fid);
    }
    ama.halfway(fid, data.len());
    ama.door.cancel_file(fid);
    let by_sender = false;
    ama.sees("its own cancel", &FileEvent::Cancelled { fid, by_sender });
    host.file("who cancelled", |e| {
        matches!(e, FileEvent::Dropped { fid: f, .. } if *f == fid).then_some(())
    });
    ben.sees("the whole file", &FileEvent::Received { fid });

    // The sender cancels.
    let fid = host.offer(None, &data);
    ben.offered();
    ama.offered();
    ama.door.decline_file(fid);
    ben.door.accept_file(fid);
    ben.halfway(fid, data.len());
    host.door.cancel_file(fid);
    let by_sender = true;
    ben.sees("the cancel", &FileEvent::Cancelled { fid, by_sender });

    // A receiver is removed; the other's goes on.
    let fid = host.offer(None, &data);
    for m in [&ama, &ben] {
        m.offered();
        m.door.accept_file(fid);
    }
    ama.halfway(fid, data.len());
    let ama_id = ama.people_now();
    assert!(people.iter().any(|p| p.0 == ama_id));
    assert!(host.door.direct(Directive {
        action: "kick_participant".into(),
        target: ama_id,
        ..Directive::default()
    }));
    let _ = ama.walk.join();
    ben.sees("the whole file", &FileEvent::Received { fid });
    host.sees("one arrived", &FileEvent::Sent { fid, arrived: 1 });

    // The host turns sharing off.
    let fid = ben.offer(None, &data);
    host.offered();
    host.door.accept_file(fid);
    host.halfway(fid, data.len());
    host.door.set_file_share(false);
    let why = CancelReason::Off;
    for m in [&host, &ben] {
        m.sees("the end", &FileEvent::Failed { fid, why });
    }
    ben.leaves();
    host.leaves();
}

impl Member {
    /// This member's own id: a change of the hand says the people again.
    fn people_now(&self) -> String {
        self.door.raise_hand(true);
        self.wait("the people", |e| match e {
            RoomEvent::People(p) => p.iter().find(|p| p.you && p.hand).map(|p| p.id.clone()),
            _ => None,
        })
    }
}

/// The native half of scripts/e2e-files-web.cjs: a guest in a browser's room.
/// It takes `from-web.bin`, sends `report.pdf`, and sees the web cancel
/// `never.bin` part way.
#[test]
#[ignore = "needs a browser: scripts/e2e-files-web.cjs"]
fn web_peer() {
    let Ok(link) = std::env::var("CLOCHE_WEB_LINK") else {
        return;
    };
    let me = Member::guest(&link, "Native");
    me.can_send();
    let (fid, direct) = me.offered();
    assert!(!direct);
    me.door.accept_file(fid);
    me.sees("the web's file", &FileEvent::Received { fid });
    let sha = cloche_primitives::backend()
        .sha256(&me.got.lock().unwrap()[&fid])
        .unwrap();
    let hex: String = sha.iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(hex, std::env::var("CLOCHE_WEB_SHA").unwrap());
    println!("native: the web's file is whole");

    let fid = me.offer(None, &content(3 * MIB + 17));
    me.sees("the web has it", &FileEvent::Sent { fid, arrived: 1 });
    println!("native: the web has ours");

    let (fid, _) = me.offered();
    me.door.accept_file(fid);
    me.halfway(fid, 3 * MIB);
    println!("native: part way");
    let by_sender = true;
    me.sees("the web's cancel", &FileEvent::Cancelled { fid, by_sender });
    println!("native: cancelled");
    me.leaves();
}
