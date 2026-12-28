//! The door while a guest waits (the door note, WR-1 headcount, WR-3 the
//! peephole): the host's note, the waiting room's coarse size, and the
//! sealed snapshots a waiting guest sends the host and co-hosts about every
//! 2 s (app.js `startPeeks`, `sendPeek`, `onDoorNote`, `sendDoorNote`;
//! `admission/note.ts`, `peek.ts`). meet-signal relays only ciphertext.

use std::time::{Duration, Instant};

use cloche_primitives::Primitives;
use rustwinui_engine::admission::{
    open_note, seal_note, seal_peek, AdmissionKeys, PeekContext, PeekSnapshot, MAX_NOTE_LENGTH,
    MAX_PEEK_IMAGE, SEALED_NOTE_LEN,
};
use rustwinui_engine::protocol::{
    b64, unb64, unb64_vec, Message, Peek, RoomRules, Rule, TYPE_PEEK,
};

use crate::End;

/// How often a waiting guest sends a peek (app.js `PEEK_EVERY_MS`).
const PEEK_EVERY: Duration = Duration::from_secs(2);

/// About how many wait at the door, as the server tells a waiting guest
/// (doorcount.go): never the exact count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DoorCount {
    /// 1
    JustYou,
    /// 2 to 5
    Few,
    /// 6 to 12
    Several,
    /// 13 and up
    Many,
}

impl DoorCount {
    /// A bucket as sent; anything else is ignored.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "just-you" => Some(Self::JustYou),
            "few" => Some(Self::Few),
            "several" => Some(Self::Several),
            "many" => Some(Self::Many),
            _ => None,
        }
    }
}

/// A `door-note`'s text, cleaned as every body the room shows. `None`: the
/// note was taken down, or does not open (app.js `onDoorNote`).
pub(crate) fn note_of(
    p: &dyn Primitives,
    keys: &AdmissionKeys,
    room_id: &str,
    m: &Message,
) -> Option<String> {
    let sealed = unb64_vec(&m.data, SEALED_NOTE_LEN)?;
    open_note(p, keys, room_id, &sealed).map(|t| crate::talk::neutralise_body(&t))
}

/// The host's note as a `door_note` directive's `note` (app.js
/// `sendDoorNote`): trimmed and cut to [`MAX_NOTE_LENGTH`] UTF-16 units; a
/// blank one is empty, which takes the note down. `None` if it can't be sealed.
pub(crate) fn sealed_note(
    p: &dyn Primitives,
    keys: &AdmissionKeys,
    room_id: &str,
    text: &str,
) -> Option<String> {
    let mut units = 0;
    let note: String = text
        .trim()
        .chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= MAX_NOTE_LENGTH
        })
        .collect();
    let note = note.trim_end();
    if note.is_empty() {
        return Some(String::new());
    }
    seal_note(p, keys, room_id, note).ok().map(|s| b64(&s))
}

/// Whether the camera and mic meet the room's rules (app.js `rulesMetNow`).
fn rules_met(rules: RoomRules, camera: bool, mic: bool) -> bool {
    let ok = |rule: Rule, on: bool| match rule {
        Rule::On => on,
        Rule::Off => !on,
        Rule::Any => true,
    };
    ok(rules.camera, camera) && ok(rules.mic, mic)
}

/// What a waiting guest shows through the peephole now.
pub(crate) struct Showing<'a> {
    pub camera: bool,
    pub mic: bool,
    /// The guest turned the preview off: status only.
    pub preview_off: bool,
    /// The shell's latest small JPEG of the camera.
    pub image: Option<&'a [u8]>,
}

/// One knock's side of the door, from the guest's seat.
pub(crate) struct GuestDoor {
    room_id: String,
    client_id: String,
    keys: AdmissionKeys,
    knock_id: [u8; 16],
    /// The knock id as the knock sent it.
    knock_id_sent: String,
    seq: u64,
    next_at: Instant,
    rules: RoomRules,
}

impl GuestDoor {
    /// The door of the knock `knock` sent, under the room secret's keys, with
    /// the rules `joined` told.
    pub fn new(
        p: &dyn Primitives,
        (secret, room_id): (&[u8; 16], &str),
        client_id: &str,
        knock: &Message,
        rules: Option<RoomRules>,
    ) -> Result<Self, End> {
        let sent = knock.knock.as_ref().map(|k| k.knock_id.clone());
        let knock_id = sent.as_deref().and_then(unb64::<16>).ok_or(End::Local)?;
        Ok(Self {
            room_id: room_id.to_owned(),
            client_id: client_id.to_owned(),
            keys: AdmissionKeys::derive(p, secret, room_id).map_err(|_| End::Local)?,
            knock_id,
            knock_id_sent: sent.unwrap_or_default(),
            seq: 0,
            next_at: Instant::now(),
            rules: rules.unwrap_or_default(),
        })
    }

    /// `room-rules`: the rules changed while this guest waits.
    pub fn on_rules(&mut self, m: &Message) {
        if let Some(r) = m.rules {
            self.rules = r;
        }
    }

    /// The host's note as it stands now.
    pub fn note(&self, p: &dyn Primitives, m: &Message) -> Option<String> {
        note_of(p, &self.keys, &self.room_id, m)
    }

    /// A peek is due: the first at once, then every [`PEEK_EVERY`].
    pub fn due(&self) -> bool {
        Instant::now() >= self.next_at
    }

    /// The next peek (app.js `sendPeek`): the camera's picture only while it
    /// is on and the preview allowed. `None` if it can't be sealed.
    pub fn peek(&mut self, p: &dyn Primitives, s: &Showing<'_>) -> Option<Message> {
        self.next_at = Instant::now() + PEEK_EVERY;
        let image = (s.camera && !s.preview_off)
            .then_some(s.image)
            .flatten()
            .filter(|i| i.len() <= MAX_PEEK_IMAGE);
        let snap = PeekSnapshot {
            camera: s.camera,
            mic: s.mic,
            rules_met: rules_met(self.rules, s.camera, s.mic),
            preview_off: s.preview_off,
            image: image.map(<[u8]>::to_vec),
        };
        let seq = self.seq + 1;
        let who = PeekContext {
            room_id: &self.room_id,
            client_id: &self.client_id,
            knock_id: &self.knock_id,
            seq,
        };
        let ct = seal_peek(p, &self.keys, &who, &snap).ok()?;
        self.seq = seq;
        Some(Message {
            peek: Some(Peek {
                knock_id: self.knock_id_sent.clone(),
                seq,
                ct: b64(&ct),
            }),
            ..Message::of(TYPE_PEEK)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustwinui_engine::admission::open_peek;
    use rustwinui_engine::protocol::Knock;

    const ROOM: &str = "AbCdEfGhIjKlMnOpQrStUv";

    fn door(rules: Option<RoomRules>) -> GuestDoor {
        let p = cloche_primitives::backend();
        let knock = Message {
            knock: Some(Knock {
                knock_id: b64(&[5; 16]),
                ..Knock::default()
            }),
            ..Message::default()
        };
        GuestDoor::new(p, (&[7; 16], ROOM), "g1", &knock, rules).unwrap()
    }

    fn opened(d: &GuestDoor, m: &Message) -> PeekSnapshot {
        let p = cloche_primitives::backend();
        let peek = m.peek.as_ref().unwrap();
        let keys = AdmissionKeys::derive(p, &[7; 16], ROOM).unwrap();
        let knock_id = unb64::<16>(&peek.knock_id).unwrap();
        let who = PeekContext {
            room_id: ROOM,
            client_id: "g1",
            knock_id: &knock_id,
            seq: peek.seq,
        };
        assert_eq!(knock_id, d.knock_id);
        open_peek(p, &keys, &who, &unb64_vec(&peek.ct, 8192).unwrap()).unwrap()
    }

    #[test]
    fn peeks_rise_and_carry_the_picture_only_when_allowed() {
        let p = cloche_primitives::backend();
        let rules = RoomRules {
            camera: Rule::On,
            mic: Rule::Any,
        };
        let mut d = door(Some(rules));
        assert!(d.due());
        let jpeg = [0xff, 0xd8, 0xff, 0xd9];
        let show = |camera, preview_off| Showing {
            camera,
            mic: true,
            preview_off,
            image: Some(&jpeg),
        };
        let a = d.peek(p, &show(true, false)).unwrap();
        assert!(!d.due());
        assert_eq!(a.peek.as_ref().unwrap().seq, 1);
        let snap = opened(&d, &a);
        assert!(snap.camera && snap.mic && snap.rules_met && !snap.preview_off);
        assert_eq!(snap.image.as_deref(), Some(&jpeg[..]));

        let b = d.peek(p, &show(true, true)).unwrap();
        assert_eq!(b.peek.as_ref().unwrap().seq, 2);
        let snap = opened(&d, &b);
        assert!(snap.preview_off && snap.image.is_none());

        let c = d.peek(p, &show(false, false)).unwrap();
        let snap = opened(&d, &c);
        assert!(!snap.camera && !snap.rules_met && snap.image.is_none());
    }

    #[test]
    fn notes_open_cleaned_and_a_blank_one_clears() {
        let p = cloche_primitives::backend();
        let d = door(None);
        let sealed = sealed_note(p, &d.keys, ROOM, "  Back\u{7} soon  ").unwrap();
        let m = Message {
            data: sealed,
            ..Message::default()
        };
        assert_eq!(d.note(p, &m).as_deref(), Some("Back\u{FFFD} soon"));
        assert_eq!(sealed_note(p, &d.keys, ROOM, "   ").as_deref(), Some(""));
        assert_eq!(d.note(p, &Message::default()), None);
        // Cut to 280 UTF-16 units, never inside a character.
        let long = "😀".repeat(200);
        let m = Message {
            data: sealed_note(p, &d.keys, ROOM, &long).unwrap(),
            ..Message::default()
        };
        assert_eq!(d.note(p, &m).unwrap().chars().count(), 140);
        assert_eq!(DoorCount::parse("few"), Some(DoorCount::Few));
        assert_eq!(DoorCount::parse("3"), None);
    }
}
