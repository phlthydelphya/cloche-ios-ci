//! A native host for trying a guest app by hand (the Android app on an
//! emulator, say). Opens a room on `ORIGIN`, prints its invite link, lets in
//! every knock, and prints who is in the room. No call: `host_call` is the
//! host in one.
//!
//!   cargo run -p cloche-session --example host --features cloche-primitives/rustcrypto -- http://localhost:18089
//!
//! For an emulator, `adb reverse tcp:18089 tcp:18089` makes the same origin work there.

use std::sync::Arc;

use cloche_session::{Answer, Door, InviteLink, Listener, RoomEvent, Step};

struct Print(Arc<Door>);

impl Listener for Print {
    fn step(&mut self, step: Step) {
        eprintln!("step {step:?}");
    }

    fn room(&mut self, event: RoomEvent) {
        match event {
            RoomEvent::Invite(InviteLink::Live(link)) => println!("{link}"),
            RoomEvent::Knocks(waiting) => {
                for w in waiting {
                    self.0.answer(&w.id, Answer::LetIn);
                    println!("let in {} ({})", w.id, w.name.as_deref().unwrap_or("-"));
                }
            }
            RoomEvent::People(people) => {
                let names: Vec<String> = people
                    .iter()
                    .filter(|p| !p.you)
                    .map(|p| p.name.clone().unwrap_or_else(|| p.id.clone()))
                    .collect();
                println!("in the room: {}", names.join(", "));
            }
            _ => {}
        }
    }
}

fn main() {
    let origin = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "http://localhost:18089".into());
    let door = Arc::new(Door::new());
    let end = door.host(&origin, "Native host", &mut Print(door.clone()));
    eprintln!("connection ended: {end:?}");
}
