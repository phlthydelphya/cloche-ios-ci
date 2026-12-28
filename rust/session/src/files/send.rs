//! One file to everyone who accepted it (the web's `fileSend.ts`). Each
//! receiver has a place of its own, so one with no credit is passed over and
//! caught up later, and never holds the others.
//!
//! The engine never opens the file: it asks the shell for the bytes a little
//! ahead ([`Act::Need`]) and [`Sending::push`] brings them.

use std::collections::{BTreeMap, VecDeque};

use cloche_primitives::Primitives;
use rustwinui_engine::files::{
    CancelReason, Fault, FileAck, FileHash, FileId, FileKey, FileSealer, CHUNK_BYTES,
};
use zeroize::Zeroizing;

use super::policy::{SendPace, MAX_WINDOW};

const STALL_MS: u64 = 30_000;
/// After `busy`, how long the chunk waits before it goes again.
const BUSY_MS: u64 = 500;
/// Chunks asked of the shell ahead of need.
const AHEAD: u32 = 4;
const REFS: usize = 1_024;

/// How one receiver finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Over {
    Verified,
    Ended(CancelReason),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Act {
    /// The shell reads these bytes of the file.
    Need {
        at: u32,
        len: u32,
    },
    Chunk {
        reference: u64,
        tos: Vec<String>,
        frame: Vec<u8>,
    },
    Hash {
        to: String,
        hash: FileHash,
    },
    Over {
        to: String,
        how: Over,
    },
}

#[derive(Default)]
struct Receiver {
    /// The next chunk to send it, and the furthest it was ever sent.
    cursor: u32,
    sent_to: u32,
    opened: u32,
    limit: u32,
    moved_at: u64,
    served_at: u64,
    not_before: u64,
    rewound: Option<(u32, u64)>,
    /// Chunks sent again.
    again: u32,
    hash_said: bool,
}

impl Receiver {
    /// The end of what may be sent to it. The window is this side's own
    /// bound: credit past it is a receiver that does not play fair.
    fn may(&self, count: u32) -> u32 {
        self.limit.min(count).min(self.opened + MAX_WINDOW)
    }

    fn wants(&self, count: u32, now: u64) -> bool {
        self.cursor < self.may(count) && self.not_before <= now
    }
}

pub struct Sending {
    size: u32,
    sealer: FileSealer,
    receivers: BTreeMap<String, Receiver>,
    /// Asked of the shell, and when; brought by it.
    asked: BTreeMap<u32, u64>,
    ready: BTreeMap<u32, Zeroizing<Vec<u8>>>,
    refs: VecDeque<(u64, u32, Vec<String>)>,
    paused_until: u64,
    turn: u64,
    over: bool,
}

impl Sending {
    pub fn new(fid: FileId, size: u32, key: FileKey) -> Result<Self, Fault> {
        Ok(Self {
            size,
            sealer: FileSealer::new(fid, size, key)?,
            receivers: BTreeMap::new(),
            asked: BTreeMap::new(),
            ready: BTreeMap::new(),
            refs: VecDeque::new(),
            paused_until: 0,
            turn: 0,
            over: false,
        })
    }

    /// Nobody more may have it.
    pub fn closed(&self) -> bool {
        self.over
    }

    pub fn moving(&self) -> bool {
        !self.receivers.is_empty()
    }

    pub fn has(&self, id: &str) -> bool {
        self.receivers.contains_key(id)
    }

    /// The shell owes bytes, since this time.
    pub fn owed_since(&self) -> Option<u64> {
        self.asked.values().min().copied()
    }

    /// File bytes the furthest-behind receiver has opened.
    pub fn progress(&self) -> u32 {
        let opened = self.receivers.values().map(|r| r.opened).min().unwrap_or(0);
        opened.saturating_mul(CHUNK_BYTES as u32).min(self.size)
    }

    /// The caller has checked the receiver cap and sent it the key.
    pub fn add(&mut self, to: &str, now: u64) {
        if !self.over {
            self.receivers.entry(to.to_owned()).or_insert(Receiver {
                moved_at: now,
                ..Receiver::default()
            });
        }
    }

    pub fn heard(&mut self, from: &str, ack: &FileAck, now: u64, acts: &mut Vec<Act>) {
        let count = self.sealer.count();
        let Some(r) = self.receivers.get_mut(from) else {
            return;
        };
        if ack.next < r.opened || ack.next > r.sent_to || ack.limit > count {
            return; // old, or not possible
        }
        if ack.next > r.opened || ack.limit > r.limit {
            r.moved_at = now;
        }
        r.opened = ack.next;
        r.cursor = r.cursor.max(ack.next); // it had them after all
        r.limit = r.limit.max(ack.limit);
        if ack.verified && ack.next == count && r.hash_said {
            self.finish(from, Over::Verified, acts);
        } else if ack.resend {
            self.go_back(from, ack.next, 0, now, acts);
        }
    }

    /// The server refused the frame `reference`, for `to` or for everyone.
    pub fn refused(
        &mut self,
        reference: u64,
        reason: &str,
        to: Option<&str>,
        now: u64,
        acts: &mut Vec<Act>,
    ) {
        let Some((_, idx, tos)) = self.refs.iter().find(|r| r.0 == reference).cloned() else {
            return;
        };
        let hold = match reason {
            "size" => return self.cancel(CancelReason::Bad, acts),
            "rate" => {
                self.paused_until = now + 1_000;
                0
            }
            "budget" => {
                self.paused_until = now + 10_000;
                0
            }
            "busy" => BUSY_MS,
            "gone" => 0,
            _ => return,
        };
        for id in tos.iter().filter(|id| to.is_none_or(|t| t == *id)) {
            if reason == "gone" {
                self.finish(id, Over::Ended(CancelReason::Left), acts);
            } else {
                self.go_back(id, idx, hold, now, acts);
            }
        }
    }

    /// Everything after a lost chunk goes again too: a receiver opens chunks
    /// in order only.
    fn go_back(&mut self, to: &str, idx: u32, hold: u64, now: u64, acts: &mut Vec<Act>) {
        let count = self.sealer.count();
        let Some(r) = self.receivers.get_mut(to) else {
            return;
        };
        let just_did = r
            .rewound
            .is_some_and(|(i, at)| i == idx && now.saturating_sub(at) < BUSY_MS);
        if idx >= r.cursor || idx < r.opened || just_did {
            return;
        }
        r.again += r.cursor - idx;
        if r.again > count + 256 {
            return self.finish(to, Over::Ended(CancelReason::Bad), acts); // asking for ever
        }
        r.cursor = idx;
        r.rewound = Some((idx, now));
        r.not_before = now + hold;
    }

    /// Drops those who have not moved for [`STALL_MS`] while it was their
    /// turn to, and gives up when the shell does not bring the bytes.
    pub fn tick(&mut self, now: u64, acts: &mut Vec<Act>) {
        if self.owed_since().is_some_and(|at| now - at >= STALL_MS) {
            return self.cancel(CancelReason::Bad, acts);
        }
        let mut stalled = Vec::new();
        for (id, r) in &mut self.receivers {
            let owes = r.cursor > r.opened || r.cursor >= r.limit;
            if !owes {
                r.moved_at = now; // it has given credit; the wait is this side's
            } else if now.saturating_sub(r.moved_at) >= STALL_MS {
                stalled.push(id.clone());
            }
        }
        for id in stalled {
            self.finish(&id, Over::Ended(CancelReason::Expired), acts);
        }
    }

    fn bytes_in(&self, idx: u32) -> u32 {
        let at = u64::from(idx) * CHUNK_BYTES as u64;
        u64::from(self.size)
            .saturating_sub(at)
            .min(CHUNK_BYTES as u64) as u32
    }

    /// The bytes at `at`, as the shell read them. What was not asked for is
    /// dropped.
    pub fn push(&mut self, at: u32, bytes: Zeroizing<Vec<u8>>) {
        let idx = at / CHUNK_BYTES as u32;
        if at.is_multiple_of(CHUNK_BYTES as u32) && self.asked.remove(&idx).is_some() {
            self.ready.insert(idx, bytes);
        }
    }

    /// Sends what can go now, then asks for what comes next.
    pub fn pump(
        &mut self,
        p: &dyn Primitives,
        pace: &mut SendPace,
        now: u64,
        next_ref: &mut u64,
        acts: &mut Vec<Act>,
    ) {
        while self.step(p, pace, now, next_ref, acts) {}
        self.ask(now, acts);
    }

    fn step(
        &mut self,
        p: &dyn Primitives,
        pace: &mut SendPace,
        now: u64,
        next_ref: &mut u64,
        acts: &mut Vec<Act>,
    ) -> bool {
        if self.over || now < self.paused_until || pace.wait(now) > 0 {
            return false;
        }
        let count = self.sealer.count();
        let next = self
            .receivers
            .values()
            .filter(|r| r.wants(count, now))
            .filter(|r| self.ready.contains_key(&r.cursor) || self.bytes_in(r.cursor) == 0)
            .min_by_key(|r| r.served_at)
            .map(|r| r.cursor);
        let Some(idx) = next else {
            return false;
        };
        let data = self.ready.remove(&idx).unwrap_or_default();
        // Unreadable or altered: this key must never cover other bytes, so
        // the whole transfer ends.
        let Ok(frame) = self.sealer.seal(p, idx, &data) else {
            self.cancel(CancelReason::Bad, acts);
            return false;
        };
        pace.took(now);
        self.turn += 1;
        *next_ref += 1;
        let mut tos = Vec::new();
        let mut last = Vec::new();
        for (id, r) in &mut self.receivers {
            if r.cursor != idx || !r.wants(count, now) {
                continue;
            }
            if r.cursor == r.opened {
                r.moved_at = now; // nothing was owed until now
            }
            r.cursor += 1;
            r.sent_to = r.sent_to.max(r.cursor);
            r.served_at = self.turn;
            if r.cursor == count && !std::mem::replace(&mut r.hash_said, true) {
                last.push(id.clone());
            }
            tos.push(id.clone());
        }
        self.refs.push_back((*next_ref, idx, tos.clone()));
        if self.refs.len() > REFS {
            self.refs.pop_front();
        }
        acts.push(Act::Chunk {
            reference: *next_ref,
            tos,
            frame,
        });
        if !last.is_empty() {
            // Whoever has the last chunk was sent every one before it.
            let Some(hash) = self.sealer.hash(p) else {
                self.cancel(CancelReason::Bad, acts);
                return false;
            };
            acts.extend(last.into_iter().map(|to| Act::Hash { to, hash }));
        }
        true
    }

    /// Each receiver's next chunk is always asked for; those after it only
    /// while few are held.
    fn ask(&mut self, now: u64, acts: &mut Vec<Act>) {
        if self.over {
            return;
        }
        let count = self.sealer.count();
        let ranges: Vec<(u32, u32)> = self
            .receivers
            .values()
            .map(|r| (r.cursor, r.may(count).min(r.cursor + AHEAD)))
            .collect();
        self.ready
            .retain(|idx, _| ranges.iter().any(|(from, to)| (from..to).contains(&idx)));
        for step in 0..AHEAD {
            for (from, to) in &ranges {
                let idx = from + step;
                let held = self.asked.len() + self.ready.len();
                if idx >= *to
                    || self.bytes_in(idx) == 0
                    || self.asked.contains_key(&idx)
                    || self.ready.contains_key(&idx)
                    || (step > 0 && held >= AHEAD as usize)
                {
                    continue;
                }
                self.asked.insert(idx, now);
                acts.push(Act::Need {
                    at: idx * CHUNK_BYTES as u32,
                    len: self.bytes_in(idx),
                });
            }
        }
    }

    /// One receiver left, was removed or cancelled.
    pub fn drop_one(&mut self, to: &str, why: CancelReason, acts: &mut Vec<Act>) {
        self.finish(to, Over::Ended(why), acts);
    }

    /// Ends it for everyone and forgets the key.
    pub fn cancel(&mut self, why: CancelReason, acts: &mut Vec<Act>) {
        self.over = true;
        self.sealer.close();
        self.ready.clear();
        self.asked.clear();
        for to in std::mem::take(&mut self.receivers).into_keys() {
            acts.push(Act::Over {
                to,
                how: Over::Ended(why),
            });
        }
    }

    fn finish(&mut self, to: &str, how: Over, acts: &mut Vec<Act>) {
        if self.receivers.remove(to).is_none() {
            return;
        }
        if self.receivers.is_empty() {
            self.ready.clear();
            self.asked.clear();
        }
        acts.push(Act::Over {
            to: to.to_owned(),
            how,
        });
    }
}
