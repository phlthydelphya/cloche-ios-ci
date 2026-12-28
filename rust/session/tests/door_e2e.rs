//! End to end against a real meet-signal: a native host and a guest walking
//! through `Door::enter`, with the host's side as `rust/net/tests/admit_e2e.rs`.
//!
//! Run: scripts/e2e-signal.sh

use std::sync::{mpsc, Arc};
use std::thread;
use std::time::Duration;

use cloche_net::{create_room, fetch_key_package, upload_key_package, Signal};
use std::collections::BTreeMap;

use cloche_session::talk::{self, Said};
use cloche_session::{parse_host_link, Door, End, Listener, RoomEvent, Step};
use rustwinui_engine::admission::{verify_knock_proof, AdmissionKeys, Decision, KnockFields};
use rustwinui_engine::guest::{host_admit, host_outcome, new_client_id, ServerOutcome};
use rustwinui_engine::invite::{encode_room_secret, host_link_for};
use rustwinui_engine::protocol::{
    b64, unb64, Message, TYPE_CHAT, TYPE_INVITE_CREATE, TYPE_INVITE_CREATED, TYPE_INVITE_REVOKE,
    TYPE_INVITE_REVOKED, TYPE_KNOCK, TYPE_LEAVE, TYPE_MEMBER_JOINED, TYPE_MLS_COMMIT,
    TYPE_MLS_WELCOME, TYPE_OUTCOME, TYPE_READY,
};

const T: Duration = Duration::from_secs(10);

struct Host {
    signal: Signal,
    mls: cloche_mls::Client,
    room: String,
    token: String,
    keys: AdmissionKeys,
    link: String,
    creator: String,
    secret: [u8; 16],
}

fn host(origin: &str) -> Host {
    let p = cloche_primitives::backend();
    let room = new_client_id(p).unwrap();
    let creator = create_room(origin, &room, None, None).unwrap();
    let mut secret = [0u8; 16];
    p.random(&mut secret).unwrap();
    let id = new_client_id(p).unwrap();
    let (mut signal, joined) = Signal::connect(origin, &room, &id, Some(&creator)).unwrap();
    let mut mls = cloche_mls::Client::new(id.as_bytes()).unwrap();
    upload_key_package(
        origin,
        &room,
        &joined.token,
        &id,
        &mls.key_package().unwrap(),
    )
    .unwrap();
    signal.send(&Message::of(TYPE_READY)).unwrap();
    mls.create_group(room.as_bytes()).unwrap();
    signal.send(&Message::of(TYPE_INVITE_CREATE)).unwrap();
    let inv = signal
        .recv_kind(TYPE_INVITE_CREATED, T)
        .unwrap()
        .invite
        .unwrap();
    let link = format!(
        "{origin}/{room}#v1.{}.{}.{}",
        inv.invite_id,
        inv.invite_secret,
        *encode_room_secret(&secret)
    );
    let keys = AdmissionKeys::derive(p, &secret, &room).unwrap();
    Host {
        signal,
        mls,
        room,
        token: joined.token,
        keys,
        link,
        creator,
        secret,
    }
}

/// Runs the guest on its own thread; its steps and its end come back on channels.
fn guest(link: String) -> (Arc<Door>, mpsc::Receiver<Step>, thread::JoinHandle<End>) {
    let door = Arc::new(Door::new());
    let (tx, rx) = mpsc::channel();
    let d = Arc::clone(&door);
    let walk = thread::spawn(move || {
        d.enter(&link, "Ama", &mut |s| {
            let _ = tx.send(s);
        })
    });
    (door, rx, walk)
}

/// Steps and room events, each to its own channel.
struct Heard {
    steps: mpsc::Sender<Step>,
    events: mpsc::Sender<RoomEvent>,
}

impl Listener for Heard {
    fn step(&mut self, s: Step) {
        let _ = self.steps.send(s);
    }
    fn room(&mut self, e: RoomEvent) {
        let _ = self.events.send(e);
    }
}

/// A guest whose camera is on and mic off, and who hears the room.
#[allow(clippy::type_complexity)]
fn talking_guest(
    link: String,
) -> (
    Arc<Door>,
    mpsc::Receiver<Step>,
    mpsc::Receiver<RoomEvent>,
    thread::JoinHandle<End>,
) {
    let door = Arc::new(Door::new());
    door.set_devices(true, false);
    let (steps, steps_rx) = mpsc::channel();
    let (events, events_rx) = mpsc::channel();
    let d = Arc::clone(&door);
    let walk = thread::spawn(move || d.enter(&link, "Ama", &mut Heard { steps, events }));
    (door, steps_rx, events_rx, walk)
}

/// The first room event `want` accepts, skipping the rest.
fn heard<R>(rx: &mpsc::Receiver<RoomEvent>, mut want: impl FnMut(&RoomEvent) -> Option<R>) -> R {
    let until = std::time::Instant::now() + T;
    loop {
        let left = until.saturating_duration_since(std::time::Instant::now());
        let e = rx.recv_timeout(left).expect("the room event");
        if let Some(t) = want(&e) {
            return t;
        }
    }
}

/// The host seals and sends one envelope.
fn host_says(h: &mut Host, bytes: &[u8]) {
    let sealed = h.mls.create_app_message(h.room.as_bytes(), bytes).unwrap();
    h.signal
        .send(&Message {
            data: b64(&sealed),
            ..Message::of(TYPE_CHAT)
        })
        .unwrap();
}

/// What the host next reads from someone else; its own echoes don't open.
fn host_hears(h: &mut Host) -> (String, Said) {
    loop {
        let m = h.signal.recv_kind(TYPE_CHAT, T).unwrap();
        let bytes = rustwinui_engine::protocol::unb64_vec(&m.data, 8192).unwrap();
        if let Ok((data, sender)) = h.mls.open_app_message(h.room.as_bytes(), &bytes) {
            let from = String::from_utf8(sender.identity.unwrap()).unwrap();
            return (from, talk::parse(&data, false).expect("an envelope"));
        }
    }
}

fn step(rx: &mpsc::Receiver<Step>) -> Step {
    rx.recv_timeout(T).expect("a step")
}

/// The host's checked view of the next knock.
fn next_knock(h: &mut Host) -> (String, [u8; 32], [u8; 16]) {
    let p = cloche_primitives::backend();
    let got = h.signal.recv_kind(TYPE_KNOCK, T).unwrap();
    let k = got.knock.unwrap();
    let kp_hash = unb64(&k.kp_hash).unwrap();
    let knock_id = unb64(&k.knock_id).unwrap();
    let f = KnockFields {
        room_id: &h.room,
        client_id: &got.client_id,
        kp_hash,
        knock_id,
    };
    assert!(verify_knock_proof(p, &h.keys, &f, &unb64::<32>(&k.proof).unwrap()).unwrap());
    (got.client_id, kp_hash, knock_id)
}

/// The host's broadcast of one commit; the server stamps its sequence number.
fn commit(h: &mut Host, data: &[u8]) {
    h.signal
        .send(&Message {
            data: b64(data),
            ..Message::of(TYPE_MLS_COMMIT)
        })
        .unwrap();
}

/// Lets the door's guest in, as the host, and waits until it is in the room.
/// Returns the guest's client id.
fn let_in(h: &mut Host, origin: &str, steps: &mpsc::Receiver<Step>) -> String {
    let p = cloche_primitives::backend();
    assert_eq!(step(steps), Step::Connecting);
    let (client_id, kp_hash, knock_id) = next_knock(h);
    assert_eq!(step(steps), Step::Knocking);
    let room = h.room.clone();
    let f = KnockFields {
        room_id: &room,
        client_id: &client_id,
        kp_hash,
        knock_id,
    };
    let kp = fetch_key_package(origin, &room, &h.token, &client_id).unwrap();
    assert_eq!(p.sha256(&kp).unwrap(), kp_hash);
    let added = h
        .mls
        .add_member(room.as_bytes(), &kp, client_id.as_bytes())
        .unwrap();
    commit(h, &added.commit);
    let admit = host_admit(p, &h.keys, &f, &added.welcome).unwrap();
    h.signal
        .send(&Message {
            to: client_id.clone(),
            data: b64(&added.welcome),
            admit: Some(admit),
            ..Message::of(TYPE_MLS_WELCOME)
        })
        .unwrap();

    assert_eq!(step(steps), Step::Joining);
    assert_eq!(step(steps), Step::InRoom);
    let announced = h.signal.recv_kind(TYPE_MEMBER_JOINED, T).unwrap();
    assert_eq!(
        announced.client_id, client_id,
        "the server let the guest in"
    );
    client_id
}

#[test]
#[ignore = "needs a running meet-signal: scripts/e2e-signal.sh"]
fn the_host_lets_the_guest_in_and_the_guest_leaves() {
    let origin = std::env::var("CLOCHE_E2E_ORIGIN").expect("CLOCHE_E2E_ORIGIN");
    let mut h = host(&origin);
    let (door, steps, walk) = guest(h.link.clone());
    let_in(&mut h, &origin, &steps);
    door.cancel();
    assert_eq!(walk.join().unwrap(), End::Left);
    h.signal.close();
}

/// The guest skips the add the Welcome covers, follows the host's next add,
/// and so can process the commit that removes it. Had it lost step, the
/// removal would not decrypt and the walk would end `OutOfStep`.
#[test]
#[ignore = "needs a running meet-signal: scripts/e2e-signal.sh"]
fn the_guest_follows_the_hosts_commits_until_removed() {
    let origin = std::env::var("CLOCHE_E2E_ORIGIN").expect("CLOCHE_E2E_ORIGIN");
    let mut h = host(&origin);
    let (_door, steps, walk) = guest(h.link.clone());
    let client_id = let_in(&mut h, &origin, &steps);

    let room = h.room.clone();
    let other = cloche_mls::Client::new(b"other").unwrap();
    let add = h
        .mls
        .add_member(room.as_bytes(), &other.key_package().unwrap(), b"other")
        .unwrap();
    commit(&mut h, &add.commit);

    let leaf = h
        .mls
        .members(room.as_bytes())
        .unwrap()
        .into_iter()
        .find(|m| m.identity == client_id.as_bytes())
        .unwrap()
        .index;
    let remove = h.mls.remove_members(room.as_bytes(), &[leaf]).unwrap();
    commit(&mut h, &remove);
    assert_eq!(walk.join().unwrap(), End::Removed);
    h.signal.close();
}

/// Ruling k: the host leaves for good, and the guest the server names admin
/// removes its leaf, so the other guest's group, and its room code, move on
/// without the host.
#[test]
#[ignore = "needs a running meet-signal: scripts/e2e-signal.sh"]
fn the_admin_guest_removes_a_host_who_left() {
    let origin = std::env::var("CLOCHE_E2E_ORIGIN").expect("CLOCHE_E2E_ORIGIN");
    let mut h = host(&origin);
    let (a_door, a_steps, a_events, a_walk) = talking_guest(h.link.clone());
    let a = let_in(&mut h, &origin, &a_steps);
    let (b_door, b_steps, b_events, b_walk) = talking_guest(h.link.clone());
    let b = let_in(&mut h, &origin, &b_steps);
    // Both guests see three in the room before the host goes.
    for events in [&a_events, &b_events] {
        heard(events, |e| match e {
            RoomEvent::People(p) if p.len() == 3 => Some(()),
            _ => None,
        });
    }

    h.signal.send(&Message::of(TYPE_LEAVE)).unwrap();
    h.signal.close();

    // Each guest's room comes down to the two of them, at the same code.
    let mut codes = Vec::new();
    for events in [&a_events, &b_events] {
        let mut code = String::new();
        let ids = heard(events, |e| match e {
            RoomEvent::RoomCode { code: c, .. } => {
                code.clone_from(c);
                None
            }
            RoomEvent::People(p) if p.len() == 2 => {
                Some(p.iter().map(|x| x.id.clone()).collect::<Vec<_>>())
            }
            _ => None,
        });
        assert!(ids.contains(&a) && ids.contains(&b), "{ids:?}");
        codes.push(code);
    }
    assert!(!codes[0].is_empty() && codes[0] == codes[1], "{codes:?}");

    a_door.cancel();
    b_door.cancel();
    assert_eq!(a_walk.join().unwrap(), End::Left);
    assert_eq!(b_walk.join().unwrap(), End::Left);
}

#[test]
#[ignore = "needs a running meet-signal: scripts/e2e-signal.sh"]
fn a_commit_the_guest_cannot_process_ends_the_session() {
    let origin = std::env::var("CLOCHE_E2E_ORIGIN").expect("CLOCHE_E2E_ORIGIN");
    let mut h = host(&origin);
    let (_door, steps, walk) = guest(h.link.clone());
    let_in(&mut h, &origin, &steps);
    commit(&mut h, b"not an MLS message");
    assert_eq!(walk.join().unwrap(), End::OutOfStep);
    h.signal.close();
}

#[test]
#[ignore = "needs a running meet-signal: scripts/e2e-signal.sh"]
fn the_guest_and_the_host_talk_in_the_room() {
    let origin = std::env::var("CLOCHE_E2E_ORIGIN").expect("CLOCHE_E2E_ORIGIN");
    let mut h = host(&origin);
    let (door, steps, events, walk) = talking_guest(h.link.clone());
    let guest_id = let_in(&mut h, &origin, &steps);

    // Getting in, the guest says its camera and mic.
    assert_eq!(
        host_hears(&mut h),
        (
            guest_id.clone(),
            Said::State {
                camera: true,
                mic: Some(false),
                tone: None,
                names: None,
                away: false,
                notes: None,
                capture: None,
                files: None,
            }
        )
    );

    // The host names everyone, says hello, and raises its hand.
    let host_id = String::from_utf8(h.mls.latch_host(h.room.as_bytes()).unwrap().1).unwrap();
    let names = BTreeMap::from([
        (host_id.clone(), "Hal".to_owned()),
        (guest_id.clone(), "Ama".to_owned()),
    ]);
    host_says(
        &mut h,
        &talk::state(true, true, None, false, Some(&names), None).unwrap(),
    );
    host_says(
        &mut h,
        &talk::message("h1", 1, "hello, Ama", Some("Hal")).unwrap(),
    );
    host_says(&mut h, &talk::hand(true));

    let (from_name, from_host, body) = heard(&events, |e| match e {
        RoomEvent::Message {
            from_name,
            from_host,
            body,
            ..
        } => Some((from_name.clone(), *from_host, body.clone())),
        _ => None,
    });
    assert_eq!(from_name.as_deref(), Some("Hal"));
    assert!(from_host);
    assert_eq!(body, "hello, Ama");
    heard(&events, |e| match e {
        RoomEvent::People(people) => people
            .iter()
            .any(|p| p.id == host_id && p.host && p.hand && p.name.as_deref() == Some("Hal"))
            .then_some(()),
        _ => None,
    });

    // The guest answers; its echo says the room got it.
    let id = door.say("hi, Hal").unwrap();
    let (from, said) = host_hears(&mut h);
    assert_eq!(from, guest_id);
    assert!(
        matches!(&said, Said::Message { body, name, .. } if body == "hi, Hal" && name.as_deref() == Some("Ama")),
        "{said:?}"
    );
    heard(&events, |e| {
        (*e == RoomEvent::Delivered { id, crossed: false }).then_some(())
    });

    assert!(door.react("👏"));
    assert_eq!(host_hears(&mut h), (guest_id.clone(), Said::Reaction("👏")));
    assert!(!door.react("🔥"), "not one of the four");

    door.cancel();
    assert_eq!(walk.join().unwrap(), End::Left);
    assert!(door.say("too late").is_err(), "out of the room");
    h.signal.close();
}

/// A changed host app can put `captureDeterrence` in its state in any room. A
/// guest follows it in a paid room only.
#[test]
#[ignore = "needs a running meet-signal, with and without the paid-room gate: scripts/e2e-signal.sh"]
fn a_guest_follows_capture_deterrence_only_in_a_paid_room() {
    let origin = std::env::var("CLOCHE_E2E_ORIGIN").expect("CLOCHE_E2E_ORIGIN");
    let mut h = host(&origin);
    let (door, steps, events, walk) = talking_guest(h.link.clone());
    let_in(&mut h, &origin, &steps);
    let on = talk::Switches {
        notes: false,
        capture: true,
        files: None,
    };
    host_says(
        &mut h,
        &talk::state(true, true, None, false, None, Some(on)).unwrap(),
    );
    host_says(&mut h, &talk::message("h1", 1, "after it", None).unwrap());
    let (mut paid, mut captures) = (false, vec![]);
    heard(&events, |e| {
        match e {
            RoomEvent::Room(s) => paid = s.paid,
            RoomEvent::CaptureDeterrence(on) => captures.push(*on),
            RoomEvent::Message { .. } => return Some(()),
            _ => {}
        }
        None
    });
    println!("the room is {}", if paid { "paid" } else { "free" });
    assert_eq!(captures, if paid { vec![true] } else { vec![] });
    door.cancel();
    assert_eq!(walk.join().unwrap(), End::Left);
    h.signal.close();
}

#[test]
#[ignore = "needs a running meet-signal: scripts/e2e-signal.sh"]
fn the_host_says_not_now() {
    let origin = std::env::var("CLOCHE_E2E_ORIGIN").expect("CLOCHE_E2E_ORIGIN");
    let p = cloche_primitives::backend();
    let mut h = host(&origin);
    let (_door, _steps, walk) = guest(h.link.clone());
    let (client_id, kp_hash, knock_id) = next_knock(&mut h);
    let f = KnockFields {
        room_id: &h.room,
        client_id: &client_id,
        kp_hash,
        knock_id,
    };
    let outcome = host_outcome(p, &h.keys, &f, Decision::NotNow).unwrap();
    h.signal
        .send(&Message {
            outcome: Some(outcome),
            ..Message::of(TYPE_OUTCOME)
        })
        .unwrap();
    assert_eq!(walk.join().unwrap(), End::Host(Decision::NotNow));
    h.signal.close();
}

#[test]
#[ignore = "needs a running meet-signal: scripts/e2e-signal.sh"]
fn the_guest_stops_knocking() {
    let origin = std::env::var("CLOCHE_E2E_ORIGIN").expect("CLOCHE_E2E_ORIGIN");
    let mut h = host(&origin);
    let (door, steps, walk) = guest(h.link.clone());
    next_knock(&mut h);
    assert_eq!(step(&steps), Step::Connecting);
    assert_eq!(step(&steps), Step::Knocking);
    door.cancel();
    assert_eq!(walk.join().unwrap(), End::Left);
    h.signal.close();
}

#[test]
#[ignore = "needs a running meet-signal: scripts/e2e-signal.sh"]
fn the_door_turns_away_a_revoked_invite() {
    // meet-signal's door check (cloche e42a65c): the guest shows its invite in
    // its first message, and one the host revoked ends the visit there, as a
    // knock the server refused for it, before any knock.
    let origin = std::env::var("CLOCHE_E2E_ORIGIN").expect("CLOCHE_E2E_ORIGIN");
    let mut h = host(&origin);
    h.signal
        .send(&Message {
            all: true,
            ..Message::of(TYPE_INVITE_REVOKE)
        })
        .unwrap();
    h.signal.recv_kind(TYPE_INVITE_REVOKED, T).unwrap();
    let (_door, steps, walk) = guest(h.link.clone());
    assert_eq!(
        walk.join().unwrap(),
        End::Server(ServerOutcome::InviteInvalid)
    );
    let steps: Vec<Step> = steps.try_iter().collect();
    assert_eq!(steps, [Step::Connecting], "it never knocked");
    h.signal.close();
}

#[test]
fn a_link_that_is_not_an_invite_ends_at_once() {
    let door = Door::new();
    let mut steps = Vec::new();
    let end = door.enter("https://example.org/not-a-room", "Ama", &mut |s| {
        steps.push(s)
    });
    assert_eq!(end, End::BadInvite);
    assert!(steps.is_empty(), "nothing was sent");
}

/// The engine hosts a room with no host token and asks for room rules, a
/// Together action. A server that checks host tokens calls the room free and
/// refuses them as `needs-paid-room`; one without (payment not set up) calls
/// every room paid and sets them. Either way the room goes on until the host
/// ends it.
#[test]
#[ignore = "needs a running meet-signal with the paid-room gate: scripts/e2e-signal.sh"]
fn room_rules_follow_whether_the_room_is_paid_and_the_host_stays() {
    use cloche_session::{Directive, RoomRules, Rule};
    let origin = std::env::var("CLOCHE_E2E_ORIGIN").expect("CLOCHE_E2E_ORIGIN");
    let door = Arc::new(Door::new());
    let (steps, steps_rx) = mpsc::channel();
    let (events, events_rx) = mpsc::channel();
    let d = Arc::clone(&door);
    let walk = thread::spawn(move || d.host(&origin, "Host", &mut Heard { steps, events }));
    while step(&steps_rx) != Step::InRoom {}
    let paid = heard(&events_rx, |e| match e {
        RoomEvent::Room(s) => Some(s.paid),
        _ => None,
    });
    let rules = RoomRules {
        camera: Rule::On,
        mic: Rule::Any,
    };
    assert!(door.direct(Directive {
        action: "set_room_rules".into(),
        rules: Some(rules),
        ..Directive::default()
    }));
    if paid {
        heard(&events_rx, |e| match e {
            RoomEvent::Room(s) if s.rules == rules => Some(()),
            _ => None,
        });
    } else {
        heard(&events_rx, |e| {
            (*e == RoomEvent::NeedsPaidRoom).then_some(())
        });
    }
    // Still in the room: the host can end it for everyone.
    assert!(door.end_for_all());
    assert_eq!(walk.join().unwrap(), End::Ended);
}

/// Opens `h`'s room again from its host link, on its own thread.
fn host_again(
    origin: &str,
    h: &Host,
) -> (
    Arc<Door>,
    mpsc::Receiver<Step>,
    mpsc::Receiver<RoomEvent>,
    thread::JoinHandle<End>,
) {
    let link = host_link_for(origin, &h.room, &h.secret, &h.creator);
    let link = parse_host_link(link.as_str()).unwrap();
    let door = Arc::new(Door::new());
    let (steps, steps_rx) = mpsc::channel();
    let (events, events_rx) = mpsc::channel();
    let d = Arc::clone(&door);
    let walk = thread::spawn(move || d.host_again(&link, "Sam", &mut Heard { steps, events }));
    (door, steps_rx, events_rx, walk)
}

/// The host's app closed without a leave, alone: the host link takes the seat
/// back, the room goes on, and a fresh host link comes with it.
#[test]
#[ignore = "needs a running meet-signal: scripts/e2e-signal.sh"]
fn a_host_link_takes_back_a_lone_hosts_seat() {
    let origin = std::env::var("CLOCHE_E2E_ORIGIN").expect("CLOCHE_E2E_ORIGIN");
    let h = host(&origin);
    let (door, steps, events, walk) = host_again(&origin, &h);
    h.signal.close();
    assert_eq!(step(&steps), Step::Connecting);
    assert_eq!(step(&steps), Step::InRoom);
    let link = heard(&events, |e| match e {
        RoomEvent::HostLink(l) => Some(l.clone()),
        _ => None,
    });
    assert!(parse_host_link(link.as_str()).is_ok());
    assert_eq!(
        format!("{:?}", RoomEvent::HostLink(link)),
        "HostLink(HostLinkText(..))"
    );
    door.cancel();
    assert_eq!(walk.join().unwrap(), End::Left);
}

/// The host's app closed with a guest still in the room: the host link stops
/// at the pass door, and its Close the room ends the meeting for the guest.
#[test]
#[ignore = "needs a running meet-signal: scripts/e2e-signal.sh"]
fn a_host_link_with_people_in_can_close_the_room() {
    let origin = std::env::var("CLOCHE_E2E_ORIGIN").expect("CLOCHE_E2E_ORIGIN");
    let mut h = host(&origin);
    let (_guest, guest_steps, guest_walk) = guest(h.link.clone());
    let_in(&mut h, &origin, &guest_steps);
    let back = host_again(&origin, &h);
    let (door, _steps, events, walk) = back;
    h.signal.close();
    heard(&events, |e| {
        matches!(e, RoomEvent::BackAsHost).then_some(())
    });
    assert!(door.end_for_all());
    assert_eq!(walk.join().unwrap(), End::Ended);
    assert_eq!(guest_walk.join().unwrap(), End::Ended);
}

/// A room that has ended: its host link says so, without trying for long.
#[test]
#[ignore = "needs a running meet-signal: scripts/e2e-signal.sh"]
fn a_host_link_to_an_ended_room_finds_no_host() {
    let origin = std::env::var("CLOCHE_E2E_ORIGIN").expect("CLOCHE_E2E_ORIGIN");
    let mut h = host(&origin);
    h.signal
        .send(&Message::of(rustwinui_engine::protocol::TYPE_LEAVE))
        .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let (_door, _steps, _events, walk) = host_again(&origin, &h);
    assert_eq!(walk.join().unwrap(), End::Server(ServerOutcome::NoHost));
    h.signal.close();
}
