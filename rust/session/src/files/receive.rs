//! One accepted file (the web's `fileReceive.ts`). Nothing is whole until
//! every chunk opened, the shell wrote it and the sender's hash matched.

use cloche_primitives::Primitives;
use rustwinui_engine::files::{
    Fault, FileAck, FileHash, FileId, FileKey, FileOpener, CHUNK_BYTES, FID_BYTES, FRAME_BYTES,
};
use zeroize::Zeroizing;

use super::policy::Credit;

const ASK_AGAIN_MS: u64 = 2_000;

/// The sender broke the rules, or the file is not the one it vouched for.
#[derive(Debug, PartialEq, Eq)]
pub struct Bad;

pub struct Receiving {
    fid: FileId,
    size: u32,
    opener: FileOpener,
    opened: u32,
    /// File bytes the shell has written.
    wrote: u32,
    pub credit: Credit,
    hash: Option<FileHash>,
    asked_at: Option<u64>,
    /// An ack is due, and whether it asks for a chunk again.
    due: bool,
    resend: bool,
    /// When bytes last went to the shell or came back written.
    moved_at: u64,
}

impl Receiving {
    pub fn new(fid: FileId, size: u32, key: FileKey, now: u64) -> Result<Self, Fault> {
        let opener = FileOpener::new(fid, size, key)?;
        Ok(Self {
            fid,
            size,
            credit: Credit::new(opener.count()),
            opener,
            opened: 0,
            wrote: 0,
            hash: None,
            asked_at: None,
            due: false,
            resend: false,
            moved_at: now,
        })
    }

    fn opened_bytes(&self) -> u32 {
        self.opened
            .saturating_mul(CHUNK_BYTES as u32)
            .min(self.size)
    }

    pub fn progress(&self) -> u32 {
        self.wrote
    }

    /// The shell has bytes still to write, since this time.
    pub fn owed_since(&self) -> Option<u64> {
        (self.wrote < self.opened_bytes()).then_some(self.moved_at)
    }

    pub fn offer_credit(&mut self, now: u64, share: u32, free: u32) {
        self.due |= self.credit.grant(now, share, free);
    }

    /// The next chunk's bytes and where they go, for the shell to write.
    /// None: a repeat, one out of turn, or padding.
    #[allow(clippy::type_complexity)]
    pub fn chunk(
        &mut self,
        p: &dyn Primitives,
        frame: &[u8],
        now: u64,
    ) -> Result<Option<(u32, Zeroizing<Vec<u8>>)>, Bad> {
        let idx = match frame.get(FID_BYTES..FID_BYTES + 4) {
            Some(b) if frame.len() == FRAME_BYTES => u32::from_be_bytes([b[0], b[1], b[2], b[3]]),
            _ => return Ok(None),
        };
        if idx < self.opened {
            return Ok(None); // sent twice
        }
        if idx >= self.credit.limit {
            return Err(Bad); // more than it was allowed
        }
        if idx > self.opened {
            if self.asked_at.is_none_or(|at| now - at >= ASK_AGAIN_MS) {
                self.asked_at = Some(now);
                self.due = true;
                self.resend = true;
            }
            return Ok(None);
        }
        let at = self.opened_bytes();
        let data = self.opener.open(p, frame).map_err(|_| Bad)?;
        self.opened += 1;
        self.asked_at = None;
        self.moved_at = now;
        self.settle(now);
        Ok((!data.is_empty()).then_some((at, data)))
    }

    /// The shell wrote every byte before `upto`.
    pub fn wrote(&mut self, upto: u32, now: u64) {
        if upto > self.wrote && upto <= self.opened_bytes() {
            self.wrote = upto;
            self.moved_at = now;
            self.settle(now);
        }
    }

    /// Counts the chunks written: only then does the sender get more credit,
    /// so a slow disk slows it.
    fn settle(&mut self, now: u64) {
        let written = if self.wrote >= self.size {
            self.opened
        } else {
            self.wrote / CHUNK_BYTES as u32
        };
        while self.credit.written < written {
            self.credit.took(now);
            self.due = true;
        }
    }

    /// The hash the offer's sender gave, in the two-person group. The first
    /// one stands.
    pub fn said(&mut self, hash: FileHash) {
        self.hash.get_or_insert(hash);
    }

    /// True once the file is whole, written and the one its sender vouched for.
    pub fn whole(&mut self, p: &dyn Primitives) -> Result<bool, Bad> {
        let Some(hash) = self.hash.as_ref() else {
            return Ok(false);
        };
        if !self.opener.all_here() || self.credit.written < self.opener.count() {
            return Ok(false);
        }
        self.opener.check(p, hash).map(|()| true).map_err(|_| Bad)
    }

    /// The ack that is due, if any.
    pub fn ack(&mut self) -> Option<FileAck> {
        std::mem::take(&mut self.due).then(|| FileAck {
            resend: std::mem::take(&mut self.resend),
            ..self.place()
        })
    }

    /// The last ack was lost: say it again.
    pub fn ack_again(&mut self, resend: bool) {
        self.due = true;
        self.resend |= resend;
    }

    pub fn place(&self) -> FileAck {
        FileAck {
            fid: self.fid,
            next: self.opened,
            limit: self.credit.limit,
            resend: false,
            verified: false,
        }
    }
}
