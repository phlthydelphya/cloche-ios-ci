//! A native guest in a real call, for proving the bridge path by hand or from
//! a script: knocks on `LINK` as `NAME`, joins the call once let in, sends a
//! 440 Hz tone and a moving test pattern, and each second prints how many
//! frames it has opened and, per member, how many video frames it decoded
//! and their size. Three seconds in, it says hello to the room and raises its
//! hand, and it prints what it hears there (`person`, `message`, `delivered`,
//! `speaker NAME` when someone takes the stage, `sharing NAME,...` when the
//! sharers change). When the room says "Share your screen" it shares a moving
//! test screen (`myshare On`), and "Stop sharing" stops it; "Mute" turns its
//! mic off (`mic false`), and "Unmute" on again. Made co-host, it prints the
//! door (`waiting NAME busy=B`, `knocks N`); "Let in NAME", "Not today NAME"
//! and "Admit all" answer it (`answered ... true`), and `do ACTION [ARG]`
//! runs a co-host's tool on the member named ARG (`did ACTION ARG true`).
//! At the door it shows the peephole a small test picture, and prints the
//! host's note (`doornote TEXT`, `-` for none) and the waiting room's size
//! (`doorcount JustYou`). Leaves after `SECONDS` (default 30).
//!
//!   export LK_CUSTOM_WEBRTC="$(scripts/fetch-webrtc.sh x86_64-unknown-linux-gnu)"
//!   cargo run -p cloche-session --example guest \
//!     --features media,cloche-primitives/rustcrypto,rustwinui-engine/dev-links -- LINK NAME 30

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cloche_rtc::libwebrtc::video_frame::{I420Buffer, VideoFrame, VideoRotation};
use cloche_rtc::libwebrtc::video_source::native::NativeVideoSource;
use cloche_rtc::ShareSound;
use cloche_session::{Answer, CallVideo, Directive, Door, Listener, RoomEvent, Screen, Step};
use feeds::FPS;

#[path = "common/feeds.rs"]
mod feeds;
const SCREEN_WIDTH: u32 = 1280;
const SCREEN_HEIGHT: u32 = 720;

/// Prints each step and what happens in the room, one line each, and
/// answers a direct message with one of its own.
struct Print {
    in_room: Arc<AtomicBool>,
    door: Arc<Door>,
    /// Each member's name, from the roster.
    names: BTreeMap<String, String>,
    /// Co-host: who waits at the door, by name.
    knocks: BTreeMap<String, String>,
    /// The test screen, and its sound, fed while `screen_on`.
    screen: NativeVideoSource,
    screen_sound: ShareSound,
    screen_on: Arc<AtomicBool>,
}

impl Print {
    /// A co-host's answer or tool, from a message in the room.
    fn co_host(&self, body: &str) {
        let knock = |name: &str| self.knocks.get(name).map_or("", String::as_str);
        if let Some(name) = body.strip_prefix("Let in ") {
            println!(
                "answered LetIn {}",
                self.door.answer(knock(name), Answer::LetIn)
            );
        } else if let Some(name) = body.strip_prefix("Not today ") {
            println!(
                "answered Deny {}",
                self.door.answer(knock(name), Answer::Deny)
            );
        } else if body == "Admit all" {
            println!("answered all {}", self.door.admit_all());
        } else if let Some(cmd) = body.strip_prefix("do ") {
            let (action, name) = cmd.split_once(' ').unwrap_or((cmd, ""));
            let target = self
                .names
                .iter()
                .find(|(_, n)| n.as_str() == name)
                .map(|(id, _)| id.clone())
                .unwrap_or_default();
            let enabled = matches!(
                action,
                "disable_guest_share" | "disable_guest_chat" | "cover_all"
            )
            .then_some(name == "on");
            let did = self.door.direct(Directive {
                action: action.to_owned(),
                target: if enabled.is_some() {
                    String::new()
                } else {
                    target
                },
                enabled,
                ..Directive::default()
            });
            println!("did {action} {name} {did}");
        }
    }
}

impl Listener for Print {
    fn step(&mut self, step: Step) {
        if step == Step::InRoom {
            self.in_room.store(true, Ordering::SeqCst);
        }
        println!("step {step:?}");
    }

    fn room(&mut self, event: RoomEvent) {
        match event {
            RoomEvent::People(people) => {
                self.names = people
                    .iter()
                    .filter_map(|p| Some((p.id.clone(), p.name.clone()?)))
                    .collect();
                if let Some(me) = people.iter().find(|p| p.you) {
                    println!("me {}", me.id);
                }
                for p in people.iter().filter(|p| !p.you) {
                    println!(
                        "person {} name={} host={} hand={} camera={:?} mic={:?}",
                        p.id,
                        p.name.as_deref().unwrap_or("-"),
                        p.host,
                        p.hand,
                        p.camera,
                        p.mic
                    );
                }
            }
            RoomEvent::Message {
                from,
                from_name,
                claimed_name,
                body,
                direct,
                ..
            } => {
                let name = from_name.or(claimed_name).unwrap_or_else(|| "-".into());
                if direct {
                    println!("direct {name}|{body}");
                    println!("said-to {:?}", self.door.say_to(&from, "Just for you too"));
                } else {
                    println!("message {name}|{body}");
                }
                // The cue to share, in the room or one to one.
                let share = match body.as_str() {
                    "Share your screen" => Some(true),
                    "Stop sharing" => Some(false),
                    _ => None,
                };
                if let Some(on) = share {
                    self.screen_on.store(on, Ordering::SeqCst);
                    let asked = self.door.share(on.then(|| Screen {
                        video: self.screen.clone(),
                        sound: Some(self.screen_sound.clone()),
                    }));
                    println!("share-asked {on} {asked}");
                }
                let mic = match body.as_str() {
                    "Mute" => Some(false),
                    "Unmute" => Some(true),
                    _ => None,
                };
                if let Some(on) = mic {
                    self.door.set_devices(true, on);
                    println!("mic {on}");
                }
                self.co_host(&body);
            }
            RoomEvent::Knocks(waiting) => {
                self.knocks.clear();
                for w in &waiting {
                    let name = w.name.clone().unwrap_or_else(|| "-".into());
                    println!("waiting {name} busy={}", w.busy);
                    self.knocks.insert(name, w.id.clone());
                }
                println!("knocks {}", waiting.len());
            }
            RoomEvent::Delivered { id, crossed } => println!("delivered {id} crossed={crossed}"),
            RoomEvent::Refused { id, reason, .. } => println!("refused {id} {reason:?}"),
            RoomEvent::Speakers {
                active: Some(id), ..
            } => println!(
                "speaker {}",
                self.names.get(&id).map_or("-", String::as_str)
            ),
            RoomEvent::MyShare(state) => println!("myshare {state:?}"),
            RoomEvent::Room(s) => {
                // A shell silences the room under its cover (it never lifts it here).
                self.door.hear_room(!s.covered);
                println!(
                "directives locked={} chat-off={} share-off={} covered={} rules={:?}/{:?} spotlight={} cohosts={}",
                s.locked,
                s.guest_chat_off,
                s.guest_share_off,
                s.covered,
                s.rules.camera,
                s.rules.mic,
                s.spotlight.join(","),
                s.cohosts.join(",")
                )
            }
            RoomEvent::TurnedOff { camera, mic, by } => {
                println!("turned-off camera={camera} mic={mic} by={by:?}")
            }
            RoomEvent::Sharing(ids) => {
                let names: Vec<&str> = ids
                    .iter()
                    .map(|id| self.names.get(id).map_or("-", String::as_str))
                    .collect();
                println!("sharing {}", names.join(","));
            }
            RoomEvent::RoomCode { code, .. } => println!("code {code}"),
            RoomEvent::VerifyAsk => println!("verify-ask"),
            RoomEvent::DoorNote(note) => println!("doornote {}", note.as_deref().unwrap_or("-")),
            RoomEvent::DoorCount(count) => println!("doorcount {count:?}"),
            other => println!("room {other:?}"),
        }
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let link = args.next().expect("usage: guest LINK [NAME] [SECONDS]");
    let name = args.next().unwrap_or_else(|| "Native".into());
    let seconds: u64 = args.next().map_or(30, |s| s.parse().expect("SECONDS"));

    let audio = feeds::tone();
    let camera = feeds::pattern();
    // The test screen: wide orange stripes marching down navy, while shared.
    let screen = cloche_rtc::screen_source(SCREEN_WIDTH, SCREEN_HEIGHT).expect("screen source");
    let screen_on = Arc::new(AtomicBool::new(false));
    let (screen_feed, feeding) = (screen.clone(), screen_on.clone());
    std::thread::spawn(move || {
        let start = Instant::now();
        let mut n = 0u64;
        loop {
            std::thread::sleep(Duration::from_millis(1000 / FPS));
            if !feeding.load(Ordering::SeqCst) {
                continue;
            }
            n += 1;
            let mut buffer = I420Buffer::new(SCREEN_WIDTH, SCREEN_HEIGHT);
            let (stride_y, _, _) = buffer.strides();
            let (y, u, v) = buffer.data_mut();
            y.fill(40);
            u.fill(160);
            v.fill(110);
            for (i, row) in y.chunks_mut(stride_y as usize).enumerate() {
                if (i as u64 + n * 6) % 120 < 24 {
                    row.fill(180);
                }
            }
            let mut frame = VideoFrame::new(VideoRotation::VideoRotation0, buffer);
            frame.timestamp_us = start.elapsed().as_micros() as i64;
            screen_feed.capture_frame(&frame);
        }
    });
    // The test screen's sound: a 660 Hz tone in both ears, while shared.
    let screen_sound = ShareSound::new();
    let (sound_feed, sounding) = (screen_sound.clone(), screen_on.clone());
    std::thread::spawn(move || {
        let mut phase = 0f32;
        let start = Instant::now();
        let mut tick = 0u64;
        loop {
            tick += 1;
            if let Some(wait) = Duration::from_millis(10 * tick).checked_sub(start.elapsed()) {
                std::thread::sleep(wait);
            }
            if !sounding.load(Ordering::SeqCst) {
                continue;
            }
            let mut feed = [0i16; ShareSound::FEED];
            for pair in feed.chunks_mut(2) {
                phase += 660.0 * std::f32::consts::TAU / ShareSound::RATE as f32;
                pair.fill((phase.sin() * 8_000.0) as i16);
            }
            sound_feed.feed(&feed);
        }
    });
    // Per member: frames decoded, and the latest frame's width and height.
    type Seen = BTreeMap<String, (u64, u32, u32)>;
    let seen: Arc<Mutex<Seen>> = Arc::default();
    let shown = seen.clone();
    let video = CallVideo {
        camera: Some(camera),
        sink: Some(Box::new(move |member, frame| {
            let mut seen = shown.lock().unwrap();
            let entry = seen.entry(member.to_owned()).or_default();
            *entry = (entry.0 + 1, frame.buffer.width(), frame.buffer.height());
        })),
    };

    let door = Arc::new(Door::new());
    door.set_devices(true, true);
    door.peek_image(Some(include_bytes!("common/peek.jpg").to_vec()));
    let watch = door.clone();
    let in_room = Arc::new(AtomicBool::new(false));
    let inside = in_room.clone();
    std::thread::spawn(move || {
        let start = Instant::now();
        let mut entered: Option<Instant> = None;
        let mut greeted = false;
        while start.elapsed() < Duration::from_secs(seconds) {
            if inside.load(Ordering::SeqCst) {
                let at = *entered.get_or_insert_with(Instant::now);
                if !greeted && at.elapsed() >= Duration::from_secs(3) {
                    greeted = true;
                    println!("said {:?}", watch.say("Hello from the native guest"));
                    println!("hand {}", watch.raise_hand(true));
                }
            }
            std::thread::sleep(Duration::from_secs(1));
            println!("opened {}", watch.frames_opened());
            for (member, (n, w, h)) in seen.lock().unwrap().iter() {
                println!("video {member} {n} {w}x{h}");
            }
        }
        watch.cancel();
    });

    let end = door.enter_call(
        &link,
        &name,
        cloche_rtc::Audio::Fed(audio),
        video,
        &mut Print {
            in_room,
            door: door.clone(),
            names: BTreeMap::new(),
            knocks: BTreeMap::new(),
            screen,
            screen_sound,
            screen_on,
        },
    );
    println!("end {end:?} opened {}", door.frames_opened());
}
