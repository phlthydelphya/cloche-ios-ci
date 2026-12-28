//! Who may send what, and when (the web's `filePolicy.ts`, `fileCredit.ts`).
//! Every receiver checks these too, so a modified sender gains nothing.
//! Times are milliseconds on one monotonic clock.

use std::collections::{HashMap, HashSet, VecDeque};

use rustwinui_engine::files::{FileId, FileOffer, CHUNK_BYTES};

const MIB: u64 = 1 << 20;
pub const MAX_DROP_BYTES: u64 = 500 * MIB;
/// Questions one person may have open with another; a drop is one.
pub const MAX_PENDING_PER_SENDER: usize = 4;

/// How many people one transfer may go to.
pub fn receivers_allowed(paid: bool) -> usize {
    if paid {
        10
    } else {
        8
    }
}

/// How many files one person sends at once.
pub fn sending_at_once(paid: bool) -> usize {
    if paid {
        3
    } else {
        1
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Taken {
    Yes,
    Repeat,
    Cap,
    Drop,
    TooMany,
}

/// Who asked, and what about: a drop's id, or a lone file's.
type Question = (String, FileId);

#[derive(Default)]
struct DropTotal {
    count: u32,
    bytes: u64,
    places: HashSet<u32>,
}

/// Offers waiting for an answer, and what each drop adds up to.
#[derive(Default)]
pub struct OfferBook {
    pending: HashMap<FileId, (Question, u64)>,
    drops: HashMap<Question, DropTotal>,
    seen: HashSet<FileId>,
}

impl OfferBook {
    /// Takes the offer, or says why the person never sees it.
    pub fn take(&mut self, from: &str, offer: &FileOffer, paid: bool, now: u64) -> Taken {
        if self.seen.contains(&offer.fid) {
            return Taken::Repeat;
        }
        if !offer.fits_room(paid) {
            return Taken::Cap;
        }
        self.expire(now);
        let size = u64::from(offer.size);
        let question = (from.to_owned(), offer.drop.map_or(offer.fid, |d| d.id));
        let known = offer.drop.and_then(|_| self.drops.get(&question));
        if let (Some(place), Some(total)) = (offer.drop, known) {
            if total.count != place.count
                || total.places.contains(&place.index)
                || total.bytes + size > MAX_DROP_BYTES
            {
                return Taken::Drop;
            }
        }
        if known.is_none() {
            let open: HashSet<&Question> = self
                .pending
                .values()
                .map(|(q, _)| q)
                .filter(|q| q.0 == from)
                .collect();
            if open.len() >= MAX_PENDING_PER_SENDER {
                return Taken::TooMany;
            }
        }
        self.seen.insert(offer.fid);
        if let Some(place) = offer.drop {
            let total = self.drops.entry(question.clone()).or_default();
            total.count = place.count;
            total.bytes += size;
            total.places.insert(place.index);
        }
        let until = now + u64::from(offer.expires_ms);
        self.pending.insert(offer.fid, (question, until));
        Taken::Yes
    }

    /// Whether an answer is still in time. The offer stops waiting either way.
    pub fn answer(&mut self, fid: &FileId, now: u64) -> bool {
        self.expire(now);
        self.pending.remove(fid).is_some()
    }

    fn expire(&mut self, now: u64) {
        self.pending.retain(|_, (_, until)| *until > now);
    }
}

const WINDOW_MS: u64 = 600_000;

/// The server's pace for one sender, kept here too so an honest client is not
/// refused. A chunk counts once, however many people it goes to.
pub struct SendPace {
    per_second: f64,
    /// Bytes in any ten minutes; None when unlimited.
    window: Option<u64>,
    sent: VecDeque<u64>,
    tokens: f64,
    last: Option<u64>,
}

impl SendPace {
    pub fn new(paid: bool) -> Self {
        let per_second = if paid { 4.0 } else { 1.5 } * MIB as f64;
        Self {
            per_second,
            window: (!paid).then_some(64 * MIB),
            sent: VecDeque::new(),
            tokens: per_second,
            last: None,
        }
    }

    /// Milliseconds until the next chunk may go; 0 is now.
    pub fn wait(&mut self, now: u64) -> u64 {
        let chunk = CHUNK_BYTES as f64;
        let since = now.saturating_sub(self.last.unwrap_or(now)) as f64;
        self.tokens = (self.tokens + since / 1000.0 * self.per_second).min(self.per_second);
        self.last = Some(now);
        while self.sent.front().is_some_and(|at| at + WINDOW_MS <= now) {
            self.sent.pop_front();
        }
        let next = (self.sent.len() as u64 + 1) * CHUNK_BYTES as u64;
        let for_window = match (self.window, self.sent.front()) {
            (Some(most), Some(first)) if next > most => first + WINDOW_MS - now,
            _ => 0,
        };
        let for_rate = if self.tokens < chunk {
            ((chunk - self.tokens) / self.per_second * 1000.0).ceil() as u64
        } else {
            0
        };
        for_window.max(for_rate)
    }

    pub fn took(&mut self, now: u64) {
        self.tokens -= CHUNK_BYTES as f64;
        if self.window.is_some() {
            self.sent.push_back(now);
        }
    }
}

/// The server holds 48 chunks for a receiver, so this member never lets more
/// be on the way in total, whoever is sending.
pub const MAX_IN_FLIGHT: u32 = 48;
pub const MAX_WINDOW: u32 = 16;
/// Small to begin with, and small on a slow line: the call's own messages
/// wait behind every chunk already on its way.
const START_WINDOW: u32 = 2;
/// A chunk back sooner than this lets the window grow; later than
/// [`SLOW_MS`] halves it.
const QUICK_MS: u64 = 600;
const SLOW_MS: u64 = 1_500;

/// One transfer's credit: the sender may send every chunk below `limit`.
pub struct Credit {
    count: u32,
    /// Chunks opened and written.
    pub written: u32,
    pub limit: u32,
    window: u32,
    halved_at: u32,
    /// When each chunk from `written` up to `limit` was allowed.
    granted: VecDeque<u64>,
}

impl Credit {
    pub fn new(count: u32) -> Self {
        Self {
            count,
            written: 0,
            limit: 0,
            window: START_WINDOW,
            halved_at: 0,
            granted: VecDeque::new(),
        }
    }

    pub fn in_flight(&self) -> u32 {
        self.limit - self.written
    }

    /// Raises the limit as far as the window, this transfer's `share` and
    /// the `free` part of [`MAX_IN_FLIGHT`] allow. True when it moved.
    pub fn grant(&mut self, now: u64, share: u32, free: u32) -> bool {
        let want = self
            .count
            .min(self.written + self.window.min(share.max(1)))
            .min(self.limit + free);
        let more = want.saturating_sub(self.limit);
        self.granted.extend(std::iter::repeat_n(now, more as usize));
        self.limit += more;
        more > 0
    }

    /// The next chunk is written.
    pub fn took(&mut self, now: u64) {
        let waited = now.saturating_sub(self.granted.pop_front().unwrap_or(now));
        self.written += 1;
        if waited < QUICK_MS {
            self.window = MAX_WINDOW.min(self.window + 1);
        } else if waited > SLOW_MS && self.written > self.halved_at {
            self.window = 1.max(self.window / 2);
            // Once per window: those already on the way are as late.
            self.halved_at = self.limit;
        }
    }
}
