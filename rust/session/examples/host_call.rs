//! A native host in a real call, for proving the host's path from a script:
//! opens a room on `ORIGIN` as `NAME`, prints its invite link (`link URL`),
//! and answers each knock (`knock ID NAME`): "Not now" to anyone who knocks
//! as "Wait", none to a name that starts "Ask" (a co-host answers those),
//! and Let in to everyone else. It sends a 440 Hz tone and a
//! moving test pattern, and each second prints how many frames it has
//! opened and, per member, the video frames it decoded. It prints what it
//! hears in the room (`person`, `message`, `room` for the room's state),
//! says hello once someone is in, and "End for all" in the room ends the
//! meeting. A message `do ACTION [ARG]` runs one of the host's tools
//! (`did ACTION ARG true`): ARG `on` or `off`, or a member's name;
//! `do door_note TEXT` sets the note everyone waiting sees (bare, it takes
//! it down), and the server's copy prints as `doornote TEXT` (`-` for none);
//! `do renew_invite`, `do revoke_invites` and `do ask_verify` are the share
//! panel's and the room code's. Each epoch prints its room code (`code ...`).
//! Each knock prints and is answered once; its peephole prints as `peek NAME
//! camera=B mic=B rules=B off=B image=BYTES` (or `peek NAME unreadable`)
//! when it changes. Leaves after `SECONDS` (default 60).
//!
//!   export LK_CUSTOM_WEBRTC="$(scripts/fetch-webrtc.sh x86_64-unknown-linux-gnu)"
//!   cargo run -p cloche-session --example host_call \
//!     --features media,cloche-primitives/rustcrypto,rustwinui-engine/dev-links -- ORIGIN NAME 60

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cloche_session::{
    Answer, CallVideo, Directive, Door, InviteLink, Listener, Peephole, RoomEvent, Step,
};

#[path = "common/feeds.rs"]
mod feeds;

struct Print {
    door: Arc<Door>,
    /// Someone besides the host is in the room.
    company: Arc<AtomicBool>,
    /// Each member's id by name.
    ids: BTreeMap<String, String>,
    /// Each knock seen, by id, with its last peephole line.
    knocks: BTreeMap<String, String>,
}

impl Print {
    /// One of the host's tools, from `do ACTION [ARG]`.
    fn tool(&self, action: &str, arg: &str) -> bool {
        match action {
            "door_note" => return self.door.door_note(arg),
            "renew_invite" => return self.door.change_invites(true),
            "revoke_invites" => return self.door.change_invites(false),
            "ask_verify" => return self.door.ask_verify(),
            _ => {}
        }
        let enabled = match arg {
            "on" => Some(true),
            "off" => Some(false),
            _ => None,
        };
        let target = if enabled.is_none() {
            match self.ids.get(arg) {
                Some(id) => id.clone(),
                None if arg.is_empty() => String::new(),
                None => return false,
            }
        } else {
            String::new()
        };
        let op = if action == "spotlight" { "add" } else { "" };
        self.door.direct(Directive {
            action: action.to_owned(),
            op: op.to_owned(),
            target,
            enabled,
            ..Directive::default()
        })
    }
}

impl Listener for Print {
    fn step(&mut self, step: Step) {
        println!("step {step:?}");
    }

    fn room(&mut self, event: RoomEvent) {
        match event {
            RoomEvent::Invite(InviteLink::Live(link)) => println!("link {link}"),
            RoomEvent::Invite(link) => println!("link-state {link:?}"),
            RoomEvent::Knocks(waiting) => {
                // A knock that left and comes back (sent back to the door) is new again.
                self.knocks
                    .retain(|id, _| waiting.iter().any(|w| &w.id == id));
                for w in waiting {
                    let name = w.name.unwrap_or_else(|| "-".into());
                    let peek = match &w.peek {
                        None => String::new(),
                        Some(Peephole::Unreadable) => format!("peek {name} unreadable"),
                        Some(Peephole::Seen(s)) => format!(
                            "peek {name} camera={} mic={} rules={} off={} image={}",
                            s.camera,
                            s.mic,
                            s.rules_met,
                            s.preview_off,
                            s.image.as_ref().map_or(0, Vec::len)
                        ),
                    };
                    // Peeks come every 2 s: each knock is answered once.
                    match self.knocks.insert(w.id.clone(), peek.clone()) {
                        Some(last) => {
                            if last != peek {
                                println!("{peek}");
                            }
                            continue;
                        }
                        None if !peek.is_empty() => println!("{peek}"),
                        None => {}
                    }
                    println!("knock {} {name} returning={}", w.id, w.returning);
                    let answer = if name == "Wait" {
                        Answer::NotNow
                    } else if name.starts_with("Ask") {
                        continue;
                    } else {
                        Answer::LetIn
                    };
                    println!("answered {answer:?} {}", self.door.answer(&w.id, answer));
                }
            }
            RoomEvent::People(people) => {
                self.company.store(people.len() > 1, Ordering::SeqCst);
                self.ids = people
                    .iter()
                    .filter_map(|p| Some((p.name.clone()?, p.id.clone())))
                    .collect();
                for p in people.iter().filter(|p| !p.you) {
                    println!(
                        "person {} name={} host={} camera={:?} mic={:?}",
                        p.id,
                        p.name.as_deref().unwrap_or("-"),
                        p.host,
                        p.camera,
                        p.mic
                    );
                }
            }
            RoomEvent::Message {
                from_name,
                claimed_name,
                body,
                ..
            } => {
                let name = from_name.or(claimed_name).unwrap_or_else(|| "-".into());
                println!("message {name}|{body}");
                if body == "End for all" {
                    println!("ending {}", self.door.end_for_all());
                }
                if let Some(cmd) = body.strip_prefix("do ") {
                    let (action, arg) = cmd.split_once(' ').unwrap_or((cmd, ""));
                    println!("did {action} {arg} {}", self.tool(action, arg));
                }
            }
            RoomEvent::RoomCode { epoch, code } => {
                println!("epoch {epoch}");
                println!("code {code}");
            }
            RoomEvent::DoorNote(note) => println!("doornote {}", note.as_deref().unwrap_or("-")),
            RoomEvent::Line(up) => println!("line {}", if up { "back" } else { "dropped" }),
            RoomEvent::DoorNoteRefused => println!("doornote-refused"),
            RoomEvent::Room(s) => println!(
                "room spotlight={} locked={} covered={} cohosts={}",
                s.spotlight.len(),
                s.locked,
                s.covered,
                s.cohosts.len()
            ),
            _ => {}
        }
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args
        .next()
        .expect("usage: host_call ORIGIN [NAME] [SECONDS]");
    let name = args.next().unwrap_or_else(|| "Native host".into());
    let seconds: u64 = args.next().map_or(60, |s| s.parse().expect("SECONDS"));

    type Seen = BTreeMap<String, u64>;
    let seen: Arc<Mutex<Seen>> = Arc::default();
    let shown = seen.clone();
    let video = CallVideo {
        camera: Some(feeds::pattern()),
        sink: Some(Box::new(move |member, _frame| {
            *shown.lock().unwrap().entry(member.to_owned()).or_default() += 1;
        })),
    };

    let door = Arc::new(Door::new());
    door.set_devices(true, true);
    let company = Arc::new(AtomicBool::new(false));
    let (watch, with) = (door.clone(), company.clone());
    std::thread::spawn(move || {
        let start = Instant::now();
        let mut greeted = false;
        while start.elapsed() < Duration::from_secs(seconds) {
            std::thread::sleep(Duration::from_secs(1));
            if !greeted && with.load(Ordering::SeqCst) {
                greeted = true;
                println!("said {:?}", watch.say("Hello from the native host"));
            }
            println!("opened {}", watch.frames_opened());
            for (member, n) in seen.lock().unwrap().iter() {
                println!("video {member} {n}");
            }
        }
        watch.cancel();
    });

    // A server in private beta opens rooms only for a beta pass.
    door.set_beta_pass(std::env::var("CLOCHE_BETA_PASS").ok());
    let end = door.host_call(
        &origin,
        &name,
        cloche_rtc::Audio::Fed(feeds::tone()),
        video,
        &mut Print {
            door: door.clone(),
            company,
            ids: BTreeMap::new(),
            knocks: BTreeMap::new(),
        },
    );
    println!("end {end:?} opened {}", door.frames_opened());
}
