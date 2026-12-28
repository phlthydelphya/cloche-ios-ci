//! File share on the wire (app.js's file line): offers go out as chat or a
//! direct message, every other word through a two-person group in a `file`
//! frame of kind `ctl`, and chunks and acks beside them. What it all means is
//! [`crate::files`]'s.
//!
//! No `file` frame is sent unless `joined` said the server takes them: an
//! older one closes the line on a frame it does not know.

use std::collections::VecDeque;
use std::ops::{Deref, DerefMut};
use std::time::{Duration, Instant};

use rustwinui_engine::files::{FileAck, FileEnvelope, FileId, FileOffer, FRAME_BYTES};
use rustwinui_engine::protocol::{b64, unb64_vec, Message, TYPE_FILE};

use super::direct::Line;
use super::{Io, Kind, Refusal, RoomEvent, Talk};
use crate::files::{FileAsk, Files, Frame, Rest};
use crate::End;

const CTL: &str = "ctl";
const CHUNK: &str = "chunk";
const ACK: &str = "ack";
/// A ctl frame's first byte says what the rest is: 1, 2, 3 or 4.
const WORDS: [&str; 4] = ["kp-request", "kp", "welcome", "msg"];
/// The server's cap on a ctl frame's base64 (file.go).
const MAX_CTL_DATA: usize = 12_288;
/// Under the server's 64 at once, then under its 10 a second.
const CTL_BURST: f64 = 48.0;
const CTL_EVERY_MS: f64 = 125.0;
const CTL_TRIES: u32 = 5;
const CTL_WAIT_MS: u64 = 500;
const CTL_SENT: usize = 256;
/// Direct messages the engine numbers itself: far past any the shell's
/// messages reach, and exact as a JavaScript number.
const OFFER_IDS: u64 = 1 << 40;

#[derive(Clone)]
struct Word {
    to: String,
    data: String,
    tries: u32,
}

pub(super) struct FileTalk {
    files: Files,
    started: Instant,
    /// Words in order, and at the server's pace, so a drop's worth of keys is
    /// never refused or shuffled.
    words: VecDeque<Word>,
    words_sent: VecDeque<(u64, Word)>,
    tokens: f64,
    paced_at: u64,
    held_until: u64,
    /// This member's direct offers, by the number each went out under.
    direct: VecDeque<(u64, FileId)>,
    next_direct: u64,
    #[cfg(test)]
    pub skew: u64,
}

impl Deref for FileTalk {
    type Target = Files;
    fn deref(&self) -> &Files {
        &self.files
    }
}

impl DerefMut for FileTalk {
    fn deref_mut(&mut self) -> &mut Files {
        &mut self.files
    }
}

impl FileTalk {
    /// Off until [`Talk::with_files`] says the server takes files.
    pub fn new(me: &str) -> Self {
        Self {
            files: Files::new(cloche_primitives::backend(), false, false, me),
            started: Instant::now(),
            words: VecDeque::new(),
            words_sent: VecDeque::new(),
            tokens: CTL_BURST,
            paced_at: 0,
            held_until: 0,
            direct: VecDeque::new(),
            next_direct: OFFER_IDS,
            #[cfg(test)]
            skew: 0,
        }
    }

    fn now(&self) -> u64 {
        let now = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        #[cfg(test)]
        let now = now + self.skew;
        now
    }

    pub fn echoed(&mut self, fid: FileId, crossed: bool) {
        let now = self.now();
        self.files.echoed(fid, crossed, now);
    }

    pub fn unsaid(&mut self, fid: FileId, wait: Option<Duration>) {
        let now = self.now();
        let wait = wait.map(|w| u64::try_from(w.as_millis()).unwrap_or(u64::MAX));
        self.files.unsaid(fid, wait, now);
    }

    pub fn heard_switch(&mut self, share: Option<bool>) {
        let now = self.now();
        self.files.heard_switch(share, now);
    }

    /// The words that may go now, each under its number.
    fn due_words(&mut self) -> Vec<(u64, Word)> {
        let now = self.now();
        let since = now.saturating_sub(self.paced_at) as f64;
        self.tokens = CTL_BURST.min(self.tokens + since / CTL_EVERY_MS);
        self.paced_at = now;
        let mut due = Vec::new();
        while now >= self.held_until && self.tokens >= 1.0 {
            let Some(word) = self.words.pop_front() else {
                break;
            };
            if !self.files.is_here(&word.to) {
                continue;
            }
            self.tokens -= 1.0;
            let reference = self.files.reference();
            self.words_sent.push_back((reference, word.clone()));
            if self.words_sent.len() > CTL_SENT {
                self.words_sent.pop_front();
            }
            due.push((reference, word));
        }
        due
    }
}

impl Talk {
    /// Whether the server relays files, and whether the room is paid. Set
    /// before [`Talk::start`].
    pub fn with_files(mut self, server: bool, paid: bool) -> Self {
        self.files.files = Files::new(cloche_primitives::backend(), server, paid, &self.self_id);
        self
    }

    /// Host: back in the room after its line dropped.
    pub fn files_line_back(&mut self, server: bool) {
        let now = self.files.now();
        self.files.line_back(server, now);
    }

    pub(super) fn files_roster(&mut self) {
        let (now, is_host) = (self.files.now(), self.self_id == self.host_id);
        self.files.files.roster(&self.members, is_host, now);
    }

    /// One thing the shell asked about files.
    pub fn ask_file(&mut self, ask: FileAsk) {
        let now = self.files.now();
        self.files.ask(cloche_primitives::backend(), ask, now);
        self.state_due |= std::mem::take(&mut self.files.share_due);
    }

    pub(super) fn offer_heard(&mut self, io: &mut Io, from: &str, offer: FileOffer, direct: bool) {
        let now = self.files.now();
        let name = self.names.get(from).cloned();
        let how = ((io.silenced)(from), direct);
        self.files.offer_heard(from, name, how, offer, now);
    }

    /// One word of the pair with `from`, opened.
    pub(super) fn heard_word(&mut self, from: &str, plain: &[u8]) {
        if let Some(word) = FileEnvelope::parse(plain) {
            let now = self.files.now();
            self.files
                .word(cloche_primitives::backend(), from, word, now);
        }
    }

    /// One frame of a file pair, to go out in its turn.
    pub(super) fn queue_word(&mut self, to: &str, kind: &str, data: &[u8]) {
        let Some(at) = WORDS.iter().position(|w| *w == kind) else {
            return;
        };
        let frame = [&[at as u8 + 1], data].concat();
        self.files.words.push_back(Word {
            to: to.to_owned(),
            data: b64(&frame),
            tries: 0,
        });
    }

    /// Moves the transfers, then sends and says what came of it.
    pub(super) fn tick_files(&mut self, io: &mut Io) -> Result<(), End> {
        let now = self.files.now();
        self.files.silenced = (io.silenced)(&self.self_id);
        self.files.tick(cloche_primitives::backend(), now);
        if self.files.live() {
            self.say_offer(io, now)?;
            for (to, word) in std::mem::take(&mut self.files.tells) {
                if let Some(bytes) = word.build() {
                    self.say_pair(io, Line::File, 0, to, bytes)?;
                }
            }
            for (reference, word) in self.files.due_words() {
                (io.send)(&Message {
                    to: word.to,
                    direct_kind: CTL.to_owned(),
                    reference,
                    data: word.data,
                    ..Message::of(TYPE_FILE)
                })?;
            }
            for frame in std::mem::take(&mut self.files.frames) {
                if let Some(m) = message(frame) {
                    (io.send)(&m)?;
                }
            }
        }
        for e in std::mem::take(&mut self.files.events) {
            (io.event)(RoomEvent::File(e));
        }
        Ok(())
    }

    fn say_offer(&mut self, io: &mut Io, now: u64) -> Result<(), End> {
        let Some((fid, to, offer)) = self.files.next_offer(now) else {
            return Ok(());
        };
        let Some(bytes) = offer.build() else {
            self.files.unsaid(fid, None);
            return Ok(());
        };
        match to {
            None => {
                if self.seal(io, Kind::Offer(fid), &bytes)? {
                    self.files.saying(fid, true, now);
                } else {
                    self.files.unsaid(fid, None);
                }
            }
            Some(to) => {
                self.files.next_direct += 1;
                let id = self.files.next_direct;
                self.files.direct.push_back((id, fid));
                self.files.saying(fid, false, now);
                self.say_pair(io, Line::Direct, id, to, bytes)?;
            }
        }
        Ok(())
    }

    /// A direct message did not go out: this member's own, or an offer.
    pub(super) fn refused_direct(&mut self, io: &mut Io, id: u64, reason: Refusal, wait: u64) {
        if id < OFFER_IDS {
            return (io.event)(RoomEvent::Refused {
                id,
                reason,
                retry_after_ms: wait,
            });
        }
        if let Some(at) = self.files.direct.iter().position(|d| d.0 == id) {
            if let Some((_, fid)) = self.files.direct.remove(at) {
                let wait = (reason == Refusal::Rate).then_some(Duration::from_millis(wait));
                self.files.unsaid(fid, wait);
            }
        }
    }

    /// A `file` frame from another member. Anything that fails is dropped.
    pub fn on_file(&mut self, io: &mut Io, m: &Message) -> Result<(), End> {
        if !self.files.live() || m.from == self.self_id || !self.members.contains(&m.from) {
            return Ok(());
        }
        let now = self.files.now();
        match m.direct_kind.as_str() {
            CTL => {
                let Some(mut data) = unb64_vec(&m.data, MAX_CTL_DATA).filter(|d| !d.is_empty())
                else {
                    return Ok(());
                };
                let rest = data.split_off(1);
                let kind = usize::from(data[0]).checked_sub(1);
                if let Some(kind) = kind.and_then(|k| WORDS.get(k)) {
                    self.on_pair(io, Line::File, &m.from, kind, Some(rest))?;
                }
            }
            CHUNK => {
                if let Some(frame) = unb64_vec(&m.data, FRAME_BYTES) {
                    self.files
                        .chunk(cloche_primitives::backend(), &m.from, &frame, now);
                }
            }
            ACK => {
                let ack = unb64_vec(&m.data, 48).and_then(|d| FileAck::parse(&d));
                if let Some(ack) = ack {
                    self.files.ack_heard(&m.from, &ack, now);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// `file-refused`: a word goes again after the wait; chunks and acks are
    /// the transfer's own affair.
    pub fn on_file_refused(&mut self, m: &Message) {
        let now = self.files.now();
        let sent = &mut self.files.words_sent;
        let Some(at) = sent.iter().position(|w| w.0 == m.reference) else {
            let to = Some(m.to.as_str()).filter(|to| !to.is_empty());
            return self.files.refused(m.reference, &m.reason, to, now);
        };
        let Some((_, mut word)) = sent.remove(at) else {
            return;
        };
        word.tries += 1;
        if matches!(m.reason.as_str(), "rate" | "busy") && word.tries < CTL_TRIES {
            self.files.words.push_front(word);
            self.files.held_until = now
                + if m.retry_after_ms > 0 {
                    m.retry_after_ms
                } else {
                    CTL_WAIT_MS
                };
        }
    }

    /// How long the room may wait for its next message.
    pub fn file_rest(&mut self) -> Rest {
        let now = self.files.now();
        self.files.rest(now)
    }
}

fn message(frame: Frame) -> Option<Message> {
    Some(match frame {
        Frame::Chunk {
            reference,
            tos,
            data,
        } => Message {
            direct_kind: CHUNK.to_owned(),
            reference,
            tos,
            data: b64(&data),
            ..Message::of(TYPE_FILE)
        },
        Frame::Ack { reference, to, ack } => Message {
            direct_kind: ACK.to_owned(),
            reference,
            to,
            data: b64(&ack.build()?),
            ..Message::of(TYPE_FILE)
        },
    })
}
