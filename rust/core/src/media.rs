//! The media authority for one sender serial: what the web's
//! `client/crypto-worker.js` holds, for a native shell (media-v2 contract
//! sections 2 and 4, RFC 9605 contract section 4).
//!
//! One [`Media`] owns one serial's frame counter, which never resets or wraps,
//! across every encoder and every epoch. Each committed epoch is installed
//! once, in order; the send key it yields has its own usage budget. Received
//! frames are checked against the retained epochs and their rosters, opened
//! with keys derived from that epoch's base key, and filtered for replay.
//! Calls take `&mut self`, so installs, sends and receives are serialized by
//! construction. Nothing here is stored anywhere.

use std::collections::{BTreeMap, HashMap, HashSet};

use cloche_primitives::Primitives;
use zeroize::Zeroizing;

use crate::sframe::{
    self, blocks_for, compose_kid, kid_parts, Drop, KeySalt, Shape, COUNTER_LIMIT, LEAF_LIMIT,
    MAX_FRAME,
};

/// Encryptions one send key permits.
pub const MAX_ATTEMPTS: u64 = 1 << 20;
/// AES-GCM blocks one send key permits.
pub const MAX_BLOCKS: u64 = 1 << 28;
/// Epochs kept for receiving: the current one and 15 before it.
pub const RETAINED_EPOCHS: usize = 16;
/// Derived receive keys kept, least recently used dropped first.
pub const KEY_CACHE_LIMIT: usize = 256;
pub const MAX_ROSTER: usize = 1024;
/// Replay windows per retained epoch.
pub const MAX_REPLAY_WINDOWS: usize = 1024;
/// Counters one replay window remembers.
pub const REPLAY_WINDOW: u64 = 1024;

/// The technical reason behind the "We changed the locks" card.
pub const USAGE_LIMIT: &str = "media key usage limit reached; rejoin required";

/// One committed epoch to install, from the MLS media descriptor.
pub struct Epoch {
    pub epoch: u64,
    pub context_hash: [u8; 32],
    pub self_leaf: u32,
    pub roster: Vec<u32>,
    pub base_key: Zeroizing<Vec<u8>>,
}

/// Why a frame was not sent. Only `Exhausted` ends the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendError {
    /// No epoch installed yet, or the authority is dead.
    NotReady,
    /// Shorter than its clear prefix or longer than 2^20 bytes: dropped, nothing burnt.
    BadFrame,
    /// The counter or the key's budget is spent ([`USAGE_LIMIT`]). Sticky.
    Exhausted,
    /// The crypto backend failed; the reservation stays burnt.
    Crypto,
}

/// Drop counts. Never keys, identifiers, frame bytes or plaintext.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stats {
    pub decoded: u64,
    pub dropped: HashMap<Drop, u64>,
}

struct Send {
    kid: u64,
    material: KeySalt,
    attempts: u64,
    blocks: u64,
}

/// 1,024 counters below the highest accepted: bit `k` of `bits` is `highest - k`.
#[derive(Clone)]
struct Window {
    highest: u64,
    bits: [u64; 16],
}

impl Window {
    fn new(ctr: u64) -> Self {
        let mut bits = [0; 16];
        bits[0] = 1;
        Self { highest: ctr, bits }
    }

    fn has(&self, behind: u64) -> bool {
        let k = behind as usize;
        self.bits[k / 64] >> (k % 64) & 1 == 1
    }

    /// Why `ctr` cannot be accepted, if it cannot.
    fn check(&self, ctr: u64) -> Option<Drop> {
        if ctr > self.highest {
            return None;
        }
        let behind = self.highest - ctr;
        if behind >= REPLAY_WINDOW {
            Some(Drop::TooOld)
        } else if self.has(behind) {
            Some(Drop::Replayed)
        } else {
            None
        }
    }

    /// Marks `ctr`, which `check` passed.
    fn mark(&mut self, ctr: u64) {
        if ctr > self.highest {
            let shift = ctr - self.highest;
            self.bits = shift_up(&self.bits, shift);
            self.bits[0] |= 1;
            self.highest = ctr;
        } else {
            let k = (self.highest - ctr) as usize;
            self.bits[k / 64] |= 1 << (k % 64);
        }
    }
}

/// Moves every bit `n` places towards the old end; bits past 1,024 fall off.
fn shift_up(bits: &[u64; 16], n: u64) -> [u64; 16] {
    let mut out = [0u64; 16];
    if n >= REPLAY_WINDOW {
        return out;
    }
    let (w, b) = ((n / 64) as usize, (n % 64) as u32);
    for i in w..16 {
        out[i] = bits[i - w] << b;
        if b > 0 && i > w {
            out[i] |= bits[i - w - 1] >> (64 - b);
        }
    }
    out
}

struct Retained {
    hash: [u8; 32],
    self_leaf: u32,
    roster: HashSet<u32>,
    base_key: Zeroizing<Vec<u8>>,
    /// `(kid, codec)` to its window.
    replay: HashMap<(u64, u8), Window>,
}

/// One serial's sending and receiving state.
pub struct Media {
    serial: u32,
    next_ctr: u64,
    dead: bool,
    exhausted: bool,
    bound_leaf: Option<u32>,
    latest: Option<u64>,
    send: Option<Send>,
    epochs: BTreeMap<u64, Retained>,
    /// Low eight epoch bits to the full epoch they name.
    selectors: HashMap<u8, u64>,
    /// `(epoch, kid)` to its material, most recently used last.
    keys: Vec<((u64, u64), KeySalt)>,
    stats: Stats,
}

impl std::fmt::Debug for Media {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Media")
            .field("serial", &self.serial)
            .field("latest", &self.latest)
            .field("dead", &self.dead)
            .field("exhausted", &self.exhausted)
            .finish_non_exhaustive()
    }
}

impl Media {
    /// The authority for `serial`, which the MLS client issued.
    pub fn new(serial: u32) -> Self {
        Self {
            serial,
            next_ctr: 0,
            dead: false,
            exhausted: false,
            bound_leaf: None,
            latest: None,
            send: None,
            epochs: BTreeMap::new(),
            selectors: HashMap::new(),
            keys: Vec::new(),
            stats: Stats::default(),
        }
    }

    /// Installs a committed epoch. Reinstalling the current epoch with the same
    /// context is a no-op (no counter or budget reset). A different context at
    /// an installed epoch, an older epoch, a changed self leaf or a malformed
    /// descriptor is fatal: everything is wiped and the session must end.
    /// `removal` (the commit removed someone) wipes every retained epoch and
    /// key before the new one goes in.
    pub fn install(
        &mut self,
        p: &dyn Primitives,
        e: Epoch,
        removal: bool,
    ) -> Result<(), &'static str> {
        if self.dead {
            return Err("the media authority is closed");
        }
        let result = self.try_install(p, e, removal);
        if result.is_err() {
            self.close();
        }
        result
    }

    fn try_install(
        &mut self,
        p: &dyn Primitives,
        e: Epoch,
        removal: bool,
    ) -> Result<(), &'static str> {
        if e.base_key.len() != 16 {
            return Err("invalid descriptor key material");
        }
        let roster: HashSet<u32> = e.roster.iter().copied().collect();
        if e.roster.len() > MAX_ROSTER
            || roster.len() != e.roster.len()
            || e.roster.iter().any(|l| *l >= LEAF_LIMIT)
            || !roster.contains(&e.self_leaf)
        {
            return Err("invalid roster");
        }
        if self.bound_leaf.is_some_and(|l| l != e.self_leaf) {
            return Err("self leaf changed");
        }
        if let (Some(have), false) = (self.epochs.get(&e.epoch), removal) {
            return if have.hash == e.context_hash {
                Ok(())
            } else {
                Err("context hash conflict at an installed epoch")
            };
        }
        if self.latest.is_some_and(|l| e.epoch <= l) {
            return Err("refusing to activate an older epoch");
        }
        let kid = compose_kid(self.serial, e.self_leaf, e.epoch).ok_or("invalid KID")?;
        let material =
            KeySalt::derive(p, &e.base_key, kid).map_err(|_| "send key derivation failed")?;
        if removal {
            self.epochs.clear();
            self.selectors.clear();
            self.keys.clear();
        }
        let selector = (e.epoch & 0xff) as u8;
        if let Some(old) = self.selectors.get(&selector).copied() {
            self.purge(old);
        }
        self.epochs.insert(
            e.epoch,
            Retained {
                hash: e.context_hash,
                self_leaf: e.self_leaf,
                roster,
                base_key: e.base_key,
                replay: HashMap::new(),
            },
        );
        self.selectors.insert(selector, e.epoch);
        while self.epochs.len() > RETAINED_EPOCHS {
            let oldest = *self.epochs.keys().next().expect("more than 16 epochs");
            self.purge(oldest);
        }
        self.bound_leaf = Some(e.self_leaf);
        self.latest = Some(e.epoch);
        self.send = Some(Send {
            kid,
            material,
            attempts: 0,
            blocks: 0,
        });
        Ok(())
    }

    fn purge(&mut self, epoch: u64) {
        if self.epochs.remove(&epoch).is_some() {
            let selector = (epoch & 0xff) as u8;
            if self.selectors.get(&selector) == Some(&epoch) {
                self.selectors.remove(&selector);
            }
            self.keys.retain(|((e, _), _)| *e != epoch);
        }
    }

    /// Wipes every key and epoch; nothing sends or opens again (leave, removal of self,
    /// or a fatal install).
    pub fn close(&mut self) {
        self.dead = true;
        self.send = None;
        self.epochs.clear();
        self.selectors.clear();
        self.keys.clear();
    }

    /// Whether a budget or the counter is spent: the session must end with [`USAGE_LIMIT`].
    pub fn exhausted(&self) -> bool {
        self.exhausted
    }

    pub fn stats(&self) -> &Stats {
        &self.stats
    }

    /// Seals one encoded frame at the current epoch. The counter and the key's
    /// budget are reserved first; a failure after that keeps them burnt.
    pub fn seal(
        &mut self,
        p: &dyn Primitives,
        shape: Shape,
        frame: &[u8],
    ) -> Result<Vec<u8>, SendError> {
        if self.dead || self.exhausted {
            return Err(if self.exhausted {
                SendError::Exhausted
            } else {
                SendError::NotReady
            });
        }
        let Some(send) = self.send.as_mut() else {
            return Err(SendError::NotReady);
        };
        if frame.len() < shape.prefix || frame.len() > MAX_FRAME {
            return Err(SendError::BadFrame);
        }
        let ctr = self.next_ctr;
        if ctr >= COUNTER_LIMIT {
            self.exhausted = true;
            return Err(SendError::Exhausted);
        }
        let header_len = sframe::encode_header(send.kid, ctr).len();
        let charge = blocks_for(frame.len() - shape.prefix, header_len + 2 + shape.prefix);
        if send.attempts >= MAX_ATTEMPTS || send.blocks + charge > MAX_BLOCKS {
            self.exhausted = true;
            return Err(SendError::Exhausted);
        }
        self.next_ctr += 1;
        send.attempts += 1;
        send.blocks += charge;
        sframe::seal(p, &send.material, send.kid, ctr, shape, frame).map_err(|_| SendError::Crypto)
    }

    /// Opens a frame another member sealed. Every refusal is counted in [`Media::stats`].
    pub fn open(
        &mut self,
        p: &dyn Primitives,
        shape: Shape,
        wire: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, Drop> {
        let result = self.try_open(p, shape, wire);
        match &result {
            Ok(_) => self.stats.decoded += 1,
            Err(d) => *self.stats.dropped.entry(*d).or_default() += 1,
        }
        result
    }

    fn try_open(
        &mut self,
        p: &dyn Primitives,
        shape: Shape,
        wire: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, Drop> {
        if self.dead || self.latest.is_none() {
            return Err(Drop::NotEnabled);
        }
        let parsed = sframe::parse(wire, shape)?;
        let (kid, ctr) = (parsed.header.kid, parsed.header.ctr);
        let parts = kid_parts(kid);
        let epoch = *self
            .selectors
            .get(&parts.epoch_selector)
            .ok_or(Drop::UnknownEpoch)?;
        let retained = self.epochs.get(&epoch).ok_or(Drop::UnknownEpoch)?;
        if parts.leaf == retained.self_leaf || !retained.roster.contains(&parts.leaf) {
            return Err(Drop::UnknownLeaf);
        }
        let id = (kid, shape.codec as u8);
        match retained.replay.get(&id) {
            Some(w) => w.check(ctr).map_or(Ok(()), Err)?,
            None if retained.replay.len() >= MAX_REPLAY_WINDOWS => {
                return Err(Drop::ReplayTableFull)
            }
            None => {}
        }
        let cached = self.keys.iter().position(|(k, _)| *k == (epoch, kid));
        let material = match cached {
            Some(i) => self.keys.remove(i).1,
            None => KeySalt::derive(p, &retained.base_key, kid).map_err(|_| Drop::AuthFailed)?,
        };
        let opened = sframe::open(p, &material, wire, parsed);
        if opened.is_ok() || cached.is_some() {
            // Only a key that has authenticated a frame enters the cache.
            self.remember((epoch, kid), material);
        }
        let frame = opened?;
        let retained = self.epochs.get_mut(&epoch).expect("still retained");
        match retained.replay.get_mut(&id) {
            Some(w) => w.mark(ctr),
            None => {
                retained.replay.insert(id, Window::new(ctr));
            }
        }
        Ok(frame)
    }

    fn remember(&mut self, id: (u64, u64), material: KeySalt) {
        self.keys.push((id, material));
        if self.keys.len() > KEY_CACHE_LIMIT {
            self.keys.remove(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sframe::{decode_header, MAX_KID};

    fn p() -> &'static dyn Primitives {
        cloche_primitives::all_backends()[0]
    }

    /// Epoch `n`'s descriptor; its hash and base key are unique to the full epoch.
    fn epoch(n: u64, self_leaf: u32, roster: &[u32]) -> Epoch {
        let b = n.to_be_bytes();
        let mut context_hash = [0xc0; 32];
        context_hash[..8].copy_from_slice(&b);
        Epoch {
            epoch: n,
            context_hash,
            self_leaf,
            roster: roster.to_vec(),
            base_key: Zeroizing::new([b, b].concat()),
        }
    }

    /// Two members, leaves 0 and 1, both at epoch `n`.
    fn pair(n: u64) -> (Media, Media) {
        let (mut a, mut b) = (Media::new(0), Media::new(0));
        a.install(p(), epoch(n, 0, &[0, 1]), false).unwrap();
        b.install(p(), epoch(n, 1, &[0, 1]), false).unwrap();
        (a, b)
    }

    const FRAME: &[u8] = b"\xfcan opus frame";

    #[test]
    fn a_member_opens_anothers_frames_once() {
        for p in cloche_primitives::all_backends() {
            let (mut a, mut b) = (Media::new(7), Media::new(0));
            a.install(p, epoch(1, 0, &[0, 1]), false).unwrap();
            b.install(p, epoch(1, 1, &[0, 1]), false).unwrap();
            let wire = a.seal(p, Shape::OPUS, FRAME).unwrap();
            let kid = decode_header(&wire[1..]).unwrap().kid;
            assert_eq!(kid, compose_kid(7, 0, 1).unwrap());
            assert_eq!(*b.open(p, Shape::OPUS, &wire).unwrap(), FRAME);
            assert_eq!(b.open(p, Shape::OPUS, &wire), Err(Drop::Replayed));
            // Its own frame names its own leaf.
            assert_eq!(a.open(p, Shape::OPUS, &wire), Err(Drop::UnknownLeaf));
            assert_eq!(b.stats().decoded, 1);
            assert_eq!(b.stats().dropped[&Drop::Replayed], 1);
        }
    }

    #[test]
    fn nothing_moves_before_an_epoch_or_after_close() {
        let mut a = Media::new(0);
        assert_eq!(a.seal(p(), Shape::OPUS, FRAME), Err(SendError::NotReady));
        assert_eq!(a.open(p(), Shape::OPUS, &[0; 40]), Err(Drop::NotEnabled));
        let (mut a, mut b) = pair(1);
        let wire = a.seal(p(), Shape::OPUS, FRAME).unwrap();
        b.close();
        assert_eq!(b.open(p(), Shape::OPUS, &wire), Err(Drop::NotEnabled));
        a.close();
        assert_eq!(a.seal(p(), Shape::OPUS, FRAME), Err(SendError::NotReady));
        assert!(a.install(p(), epoch(2, 0, &[0, 1]), false).is_err());
    }

    #[test]
    fn the_counter_runs_across_epochs_and_old_epochs_still_open() {
        let (mut a, mut b) = pair(1);
        let first = a.seal(p(), Shape::OPUS, FRAME).unwrap();
        a.install(p(), epoch(2, 0, &[0, 1]), false).unwrap();
        b.install(p(), epoch(2, 1, &[0, 1]), false).unwrap();
        let second = a.seal(p(), Shape::OPUS, FRAME).unwrap();
        assert_eq!(decode_header(&second[1..]).unwrap().ctr, 1, "no reset");
        // Arrives late, from the epoch before: still retained.
        assert!(b.open(p(), Shape::OPUS, &second).is_ok());
        assert!(b.open(p(), Shape::OPUS, &first).is_ok());
    }

    #[test]
    fn sixteen_epochs_are_retained_then_the_oldest_goes() {
        let (mut a, mut b) = pair(1);
        let first = a.seal(p(), Shape::OPUS, FRAME).unwrap();
        for n in 2..=16 {
            b.install(p(), epoch(n, 1, &[0, 1]), false).unwrap();
        }
        assert!(b.open(p(), Shape::OPUS, &first).is_ok(), "16 retained");
        let again = a.seal(p(), Shape::OPUS, FRAME).unwrap();
        b.install(p(), epoch(17, 1, &[0, 1]), false).unwrap();
        assert_eq!(b.open(p(), Shape::OPUS, &again), Err(Drop::UnknownEpoch));
    }

    #[test]
    fn a_reused_epoch_selector_replaces_the_old_epoch() {
        let (mut a, mut b) = pair(1);
        let old = a.seal(p(), Shape::OPUS, FRAME).unwrap();
        // Epoch 257 has the same low byte as epoch 1.
        b.install(p(), epoch(257, 1, &[0, 1]), false).unwrap();
        assert_eq!(b.open(p(), Shape::OPUS, &old), Err(Drop::AuthFailed));
    }

    #[test]
    fn a_removal_wipes_every_retained_epoch() {
        let (mut a, mut b) = pair(1);
        let old = a.seal(p(), Shape::OPUS, FRAME).unwrap();
        b.install(p(), epoch(2, 1, &[1, 2]), true).unwrap();
        assert_eq!(b.open(p(), Shape::OPUS, &old), Err(Drop::UnknownEpoch));
    }

    #[test]
    fn leaves_outside_the_roster_are_refused() {
        let (mut a, _) = pair(1);
        let mut c = Media::new(0);
        c.install(p(), epoch(1, 2, &[1, 2]), false).unwrap();
        let wire = a.seal(p(), Shape::OPUS, FRAME).unwrap();
        assert_eq!(c.open(p(), Shape::OPUS, &wire), Err(Drop::UnknownLeaf));
    }

    #[test]
    fn installs_are_idempotent_ordered_and_fatal_on_conflict() {
        let (mut a, _) = pair(1);
        a.seal(p(), Shape::OPUS, FRAME).unwrap();
        a.install(p(), epoch(1, 0, &[0, 1]), false).unwrap();
        let w = a.seal(p(), Shape::OPUS, FRAME).unwrap();
        assert_eq!(
            decode_header(&w[1..]).unwrap().ctr,
            1,
            "no reset on reinstall"
        );

        let mut conflict = epoch(1, 0, &[0, 1]);
        conflict.context_hash = [9; 32];
        assert_eq!(
            a.install(p(), conflict, false),
            Err("context hash conflict at an installed epoch")
        );
        assert_eq!(
            a.seal(p(), Shape::OPUS, FRAME),
            Err(SendError::NotReady),
            "closed"
        );

        let (mut a, _) = pair(5);
        assert_eq!(
            a.install(p(), epoch(4, 0, &[0, 1]), false),
            Err("refusing to activate an older epoch")
        );
        let (mut a, _) = pair(1);
        assert_eq!(
            a.install(p(), epoch(2, 1, &[0, 1]), false),
            Err("self leaf changed")
        );
        for bad in [
            epoch(2, 0, &[1]),
            epoch(2, 0, &[0, 0]),
            epoch(2, 0, &[0, LEAF_LIMIT]),
            Epoch {
                base_key: Zeroizing::new(vec![0; 15]),
                ..epoch(2, 0, &[0])
            },
        ] {
            let (mut a, _) = pair(1);
            assert!(a.install(p(), bad, false).is_err());
        }
        let big: Vec<u32> = (0..=MAX_ROSTER as u32).collect();
        assert!(Media::new(0)
            .install(p(), epoch(1, 0, &big), false)
            .is_err());
    }

    #[test]
    fn budgets_and_the_counter_end_the_session() {
        let (mut a, _) = pair(1);
        a.send.as_mut().unwrap().attempts = MAX_ATTEMPTS;
        assert_eq!(a.seal(p(), Shape::OPUS, FRAME), Err(SendError::Exhausted));
        assert!(a.exhausted());
        // A new epoch does not lift it: the session ends.
        a.install(p(), epoch(2, 0, &[0, 1]), false).unwrap();
        assert_eq!(a.seal(p(), Shape::OPUS, FRAME), Err(SendError::Exhausted));

        let (mut a, _) = pair(1);
        a.send.as_mut().unwrap().blocks = MAX_BLOCKS - 1;
        assert_eq!(a.seal(p(), Shape::OPUS, FRAME), Err(SendError::Exhausted));

        let (mut a, mut b) = pair(1);
        a.next_ctr = COUNTER_LIMIT - 1;
        let last = a.seal(p(), Shape::OPUS, FRAME).unwrap();
        assert!(b.open(p(), Shape::OPUS, &last).is_ok());
        assert_eq!(a.seal(p(), Shape::OPUS, FRAME), Err(SendError::Exhausted));

        // A malformed frame burns nothing.
        let (mut a, _) = pair(1);
        assert_eq!(
            a.seal(p(), Shape::VP8_KEY, &[0; 9]),
            Err(SendError::BadFrame)
        );
        let w = a.seal(p(), Shape::OPUS, FRAME).unwrap();
        assert_eq!(decode_header(&w[1..]).unwrap().ctr, 0);
    }

    #[test]
    fn replay_windows_remember_1024_counters() {
        let mut w = Window::new(5000);
        assert_eq!(w.check(5000), Some(Drop::Replayed));
        assert_eq!(w.check(5000 - 1023), None);
        assert_eq!(w.check(5000 - 1024), Some(Drop::TooOld));
        w.mark(4990);
        assert_eq!(w.check(4990), Some(Drop::Replayed));
        w.mark(5070);
        assert_eq!(w.highest, 5070);
        assert_eq!(
            w.check(4990),
            Some(Drop::Replayed),
            "kept across a shift of 70"
        );
        assert_eq!(w.check(5000), Some(Drop::Replayed));
        assert_eq!(w.check(4991), None);
        w.mark(5070 + 2000);
        assert_eq!(w.check(5070), Some(Drop::TooOld));
        assert_eq!(w.check(5070 + 1999), None, "a long jump clears the window");
        let all = [u64::MAX; 16];
        let s = shift_up(&all, 65);
        assert_eq!((s[0], s[1], s[2]), (0, u64::MAX << 1, u64::MAX));
    }

    #[test]
    fn replay_windows_are_per_kid_and_codec_and_bounded() {
        let (mut a, mut b) = pair(1);
        let audio = a.seal(p(), Shape::OPUS, FRAME).unwrap();
        let video = a
            .seal(p(), Shape::VP8_DELTA, b"\x00\x01\x02 video")
            .unwrap();
        assert!(b.open(p(), Shape::OPUS, &audio).is_ok());
        assert!(b.open(p(), Shape::VP8_DELTA, &video).is_ok());
        let retained = b.epochs.get_mut(&1).unwrap();
        assert_eq!(retained.replay.len(), 2);
        for kid in 0..MAX_REPLAY_WINDOWS as u64 {
            retained
                .replay
                .insert((MAX_KID - 1 - kid, 9), Window::new(0));
        }
        // VP8 key and delta frames share their KID's one video window, so a
        // new window needs a new KID: the same member's second serial.
        let mut a2 = Media::new(1);
        a2.install(p(), epoch(1, 0, &[0, 1]), false).unwrap();
        let next = a2.seal(p(), Shape::VP8_KEY, &[0u8; 12]).unwrap();
        assert_eq!(
            b.open(p(), Shape::VP8_KEY, &next),
            Err(Drop::ReplayTableFull)
        );
        // A window that exists still takes new counters.
        let more = a.seal(p(), Shape::OPUS, FRAME).unwrap();
        assert!(b.open(p(), Shape::OPUS, &more).is_ok());
    }

    #[test]
    fn the_key_cache_holds_256_authenticated_keys() {
        let mut b = Media::new(0);
        let roster: Vec<u32> = (0..300).collect();
        b.install(p(), epoch(1, 0, &roster), false).unwrap();
        for leaf in 1..300 {
            let mut a = Media::new(0);
            a.install(p(), epoch(1, leaf, &roster), false).unwrap();
            let w = a.seal(p(), Shape::OPUS, FRAME).unwrap();
            assert!(b.open(p(), Shape::OPUS, &w).is_ok());
        }
        assert_eq!(b.keys.len(), KEY_CACHE_LIMIT);
        let evicted = (1, compose_kid(0, 1, 1).unwrap());
        assert!(
            !b.keys.iter().any(|(k, _)| *k == evicted),
            "the first key left"
        );
        // A forged frame for that KID, at a counter not yet seen, derives a key
        // but never caches it.
        let mut forged = Media::new(0);
        forged.install(p(), epoch(1, 1, &roster), false).unwrap();
        forged.next_ctr = 5;
        let mut w = forged.seal(p(), Shape::OPUS, FRAME).unwrap();
        let last = w.len() - 1;
        w[last] ^= 1;
        assert_eq!(b.open(p(), Shape::OPUS, &w), Err(Drop::AuthFailed));
        assert!(!b.keys.iter().any(|(k, _)| *k == evicted));
        assert_eq!(b.keys.len(), KEY_CACHE_LIMIT);
    }

    #[test]
    fn debug_shows_no_keys() {
        let (a, _) = pair(1);
        let s = format!("{a:?}");
        assert!(s.starts_with("Media {") && !s.contains("material") && !s.contains("base_key"));
    }
}
