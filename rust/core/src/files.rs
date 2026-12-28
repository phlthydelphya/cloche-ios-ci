//! File share: what members say to each other about a file, and the file
//! itself as AES-256-GCM chunks under a key used for that one file. The web's
//! twins are `client/src/meeting/files/fileEnvelope.ts` and `fileCrypto.ts` in
//! the Cloche repo; `tests/vectors/files` holds the two together.
//!
//! The six envelopes travel inside MLS as the same `v: 2` JSON as chat, padded
//! the same way. Chunks do not:
//!
//! ```text
//! frame = fid (16) || idx (u32) || flags (u8, 1 = last) || ciphertext || tag (16)
//! nonce = 4 zero bytes || idx (u64)
//! AAD   = "cloche-file-v1" || fid || idx (u32) || flags (u8) || n (u32)
//! ```
//!
//! Integers are big-endian and every chunk carries [`CHUNK_BYTES`] of
//! plaintext, zero-padded.
//!
//! Everyone who accepts a file holds its key, so a tag proves only that one of
//! them made the chunk. The sender proves the file is its own with a
//! [`FileHash`], sealed to each accepter in their two-person group:
//!
//! ```text
//! leaf i = SHA-256(chunk i's CHUNK_BYTES of plaintext, padding included)
//! hash   = SHA-256(leaf 0 || leaf 1 || ... || leaf n - 1)
//! ```
//!
//! Pure: no MLS, no network, no filesystem. Who is
//! offered what, credits and timeouts belong to the session.

use std::fmt;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use cloche_primitives::{Primitives, GCM_NONCE_LEN, GCM_TAG_LEN, SHA256_LEN};
use serde::Serialize;
use serde_json::{Map, Value};
use zeroize::Zeroizing;

use crate::text::neutralise_name;

/// Plaintext bytes in every chunk, padding included.
pub const CHUNK_BYTES: usize = 65_536;
/// Chunk counts are rounded up to this many (1 MiB), so the relay sees size
/// only to the MiB.
const CHUNKS_PER_STEP: u32 = 16;
const MIB: u32 = 1 << 20;
pub const MAX_FILE_FREE: u32 = 25 * MIB;
pub const MAX_FILE_TOGETHER: u32 = 100 * MIB;
pub const MAX_DROP_FILES: u32 = 20;
pub const MAX_FILE_NAME_BYTES: usize = 255;
pub const MAX_MIME_BYTES: usize = 127;
/// How long an offer stands, and the longest one may ask for.
pub const OFFER_LIFETIME_MS: u32 = 600_000;
pub const FID_BYTES: usize = 16;
pub const KEY_BYTES: usize = 32;
/// chatEnvelope.ts MAX_PLAINTEXT and PAD_TO.
const MAX_PLAINTEXT: usize = 4608;
const PAD_TO: usize = 256;
/// An extension longer than this is not kept when a long name is cut.
const MAX_EXTENSION_BYTES: usize = 32;

const HEADER_BYTES: usize = FID_BYTES + 4 + 1;
/// One chunk on the wire.
pub const FRAME_BYTES: usize = HEADER_BYTES + CHUNK_BYTES + GCM_TAG_LEN;
const LABEL: &[u8; 14] = b"cloche-file-v1";

/// Whether this build may share files. Not in a FIPS build: a chunk's nonce is
/// chosen here and not by the validated module, which finding F3 of
/// docs/FIPS-DECISION-PACKAGE.md has yet to clear. The sealer and the opener
/// refuse too, so nothing above them can turn it back on.
pub fn allowed(p: &dyn Primitives) -> bool {
    !p.validated()
}

/// Names one transfer. Random; a file shared again gets a new one.
pub type FileId = [u8; FID_BYTES];

/// The key of one file. Wiped on drop and never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct FileKey(Zeroizing<[u8; KEY_BYTES]>);

impl FileKey {
    pub fn random(p: &dyn Primitives) -> cloche_primitives::Result<Self> {
        let mut key = Self(Zeroizing::new([0; KEY_BYTES]));
        p.random(&mut key.0[..])?;
        Ok(key)
    }
}

impl fmt::Debug for FileKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FileKey(..)")
    }
}

/// What the sender says a whole file is, padding included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileHash([u8; SHA256_LEN]);

impl FileHash {
    fn of(p: &dyn Primitives, leaves: &[[u8; SHA256_LEN]]) -> Result<Self, Fault> {
        p.sha256(leaves.as_flattened())
            .map(Self)
            .map_err(|_| Fault::Backend)
    }
}

/// A [`FileId`] as the envelopes write it, and as a shell holds it.
pub fn fid_text(fid: &FileId) -> String {
    URL_SAFE_NO_PAD.encode(fid)
}

pub fn fid_from_text(text: &str) -> Option<FileId> {
    URL_SAFE_NO_PAD.decode(text).ok()?.try_into().ok()
}

pub fn random_id(p: &dyn Primitives) -> cloche_primitives::Result<FileId> {
    let mut fid = [0; FID_BYTES];
    p.random(&mut fid)?;
    Ok(fid)
}

/// Which file of a Together drop this is: `index` counts from 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DropPlace {
    pub id: [u8; FID_BYTES],
    pub index: u32,
    pub count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileOffer {
    pub fid: FileId,
    pub name: String,
    pub size: u32,
    /// For display only.
    pub mime: String,
    pub expires_ms: u32,
    pub drop: Option<DropPlace>,
}

impl FileOffer {
    /// Whether a room of this kind takes the offer. A receiver checks it too,
    /// so a modified sender gains nothing. The total of a drop is the
    /// session's to add up.
    pub fn fits_room(&self, paid: bool) -> bool {
        if paid {
            self.size <= MAX_FILE_TOGETHER
        } else {
            self.size <= MAX_FILE_FREE && self.drop.is_none()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelReason {
    Sender,
    Receiver,
    Left,
    Off,
    Expired,
    Bad,
}

impl CancelReason {
    const ALL: [Self; 6] = [
        Self::Sender,
        Self::Receiver,
        Self::Left,
        Self::Off,
        Self::Expired,
        Self::Bad,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sender => "sender",
            Self::Receiver => "receiver",
            Self::Left => "left",
            Self::Off => "off",
            Self::Expired => "expired",
            Self::Bad => "bad",
        }
    }
}

/// One thing a member said about a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileEnvelope {
    Offer(FileOffer),
    Accept {
        fid: FileId,
    },
    Decline {
        fid: FileId,
    },
    Key {
        fid: FileId,
        key: FileKey,
    },
    Cancel {
        fid: FileId,
        why: CancelReason,
    },
    /// Taken only from the offer's sender, in the two-person group.
    Hash {
        fid: FileId,
        hash: FileHash,
    },
}

/// Chunks on the wire for a file of `size` bytes, padding included. An empty
/// file still fills one step.
pub fn chunk_count(size: u32) -> u32 {
    size.div_ceil(MIB).max(1) * CHUNKS_PER_STEP
}

/// A file name as it may be shown and suggested: chat's name rule, and no path
/// separators. None when nothing usable is left.
pub fn clean_file_name(name: &str) -> Option<String> {
    let clean = neutralise_name(name).replace(['/', '\\'], "\u{FFFD}");
    let usable = !clean.trim().is_empty() && clean != "." && clean != "..";
    usable.then_some(clean)
}

fn fit_bytes(text: &str, max: usize) -> &str {
    let mut end = max.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Cuts a long name to MAX_FILE_NAME_BYTES from the middle, so the true
/// extension still shows.
fn fit_file_name(name: &str) -> String {
    if name.len() <= MAX_FILE_NAME_BYTES {
        return name.to_owned();
    }
    let extension = match name.rfind('.') {
        Some(dot) if dot > 0 && name.len() - dot <= MAX_EXTENSION_BYTES => &name[dot..],
        _ => "",
    };
    let stem = &name[..name.len() - extension.len()];
    let kept = fit_bytes(stem, MAX_FILE_NAME_BYTES - extension.len());
    format!("{kept}{extension}")
}

/// Fields go out in this order, as the web's `JSON.stringify` writes them.
#[derive(Serialize, Default)]
struct Out<'a> {
    v: u8,
    kind: &'static str,
    fid: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    size: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mime: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    n: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cs: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    exp: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    drop: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    di: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dn: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    key: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    why: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hash: Option<String>,
}

impl FileEnvelope {
    pub fn fid(&self) -> &FileId {
        match self {
            Self::Offer(offer) => &offer.fid,
            Self::Accept { fid }
            | Self::Decline { fid }
            | Self::Key { fid, .. }
            | Self::Cancel { fid, .. }
            | Self::Hash { fid, .. } => fid,
        }
    }

    /// The padded plaintext to seal; None when a field is not one a receiver
    /// would take. The name is cleaned and cut to fit; a `mime` that is too
    /// long is left empty.
    pub fn build(&self) -> Option<Zeroizing<Vec<u8>>> {
        let mut out = Out {
            v: 2,
            fid: URL_SAFE_NO_PAD.encode(self.fid()),
            ..Out::default()
        };
        let mut key_text = Zeroizing::new(String::new());
        match self {
            Self::Offer(offer) => {
                let name = clean_file_name(&offer.name)?;
                if offer.size > MAX_FILE_TOGETHER
                    || !(1..=OFFER_LIFETIME_MS).contains(&offer.expires_ms)
                {
                    return None;
                }
                let mime = neutralise_name(&offer.mime);
                out.kind = "file-offer";
                out.name = Some(fit_file_name(&name));
                out.size = Some(offer.size);
                out.mime = Some(if mime.len() <= MAX_MIME_BYTES {
                    mime
                } else {
                    String::new()
                });
                out.n = Some(chunk_count(offer.size));
                out.cs = Some(CHUNK_BYTES);
                out.exp = Some(offer.expires_ms);
                if let Some(place) = offer.drop {
                    if !(2..=MAX_DROP_FILES).contains(&place.count) || place.index >= place.count {
                        return None;
                    }
                    out.drop = Some(URL_SAFE_NO_PAD.encode(place.id));
                    out.di = Some(place.index);
                    out.dn = Some(place.count);
                }
            }
            Self::Accept { .. } => out.kind = "file-accept",
            Self::Decline { .. } => out.kind = "file-decline",
            Self::Key { key, .. } => {
                key_text.reserve_exact(KEY_BYTES.div_ceil(3) * 4);
                URL_SAFE_NO_PAD.encode_string(key.0.as_slice(), &mut key_text);
                out.kind = "file-key";
                out.key = Some(&key_text);
            }
            Self::Cancel { why, .. } => {
                out.kind = "file-cancel";
                out.why = Some(why.as_str());
            }
            Self::Hash { hash, .. } => {
                out.kind = "file-hash";
                out.hash = Some(URL_SAFE_NO_PAD.encode(hash.0));
            }
        }
        // Room for any envelope, so growing never leaves a copy of a key behind.
        let mut bytes = Zeroizing::new(Vec::with_capacity(MAX_PLAINTEXT));
        serde_json::to_writer(&mut *bytes, &out).ok()?;
        let size = bytes.len().div_ceil(PAD_TO) * PAD_TO;
        bytes.resize(size, b' ');
        Some(bytes)
    }

    /// Accepts only the six kinds, whole and in range; everything else is
    /// None and is dropped.
    pub fn parse(data: &[u8]) -> Option<Self> {
        if data.len() > MAX_PLAINTEXT {
            return None;
        }
        let Ok(Value::Object(mut e)) = serde_json::from_slice::<Value>(data) else {
            return None;
        };
        // Wiped whatever becomes of the rest.
        let key_text = match e.remove("key") {
            Some(Value::String(s)) => Some(Zeroizing::new(s)),
            _ => None,
        };
        count(&e, "v", 2, 2)?;
        if e.contains_key("to") {
            return None;
        }
        let fid = id(&e, "fid")?;
        match e.get("kind")?.as_str()? {
            "file-offer" => parse_offer(fid, &e).map(Self::Offer),
            "file-accept" => Some(Self::Accept { fid }),
            "file-decline" => Some(Self::Decline { fid }),
            "file-key" => {
                let mut key = FileKey(Zeroizing::new([0; KEY_BYTES]));
                decode(&key_text?, &mut key.0[..])?;
                Some(Self::Key { fid, key })
            }
            "file-cancel" => {
                let said = e.get("why")?.as_str()?;
                let why = CancelReason::ALL.into_iter().find(|w| w.as_str() == said)?;
                Some(Self::Cancel { fid, why })
            }
            "file-hash" => {
                let mut hash = FileHash([0; SHA256_LEN]);
                decode(e.get("hash")?.as_str()?, &mut hash.0)?;
                Some(Self::Hash { fid, hash })
            }
            _ => None,
        }
    }
}

/// Fills `out` from canonical, unpadded base64url of exactly its length.
fn decode(text: &str, out: &mut [u8]) -> Option<()> {
    if text.len() != (out.len() * 4).div_ceil(3) {
        return None;
    }
    let written = URL_SAFE_NO_PAD.decode_slice(text, out).ok()?;
    (written == out.len()).then_some(())
}

fn id(e: &Map<String, Value>, field: &str) -> Option<[u8; FID_BYTES]> {
    let mut out = [0; FID_BYTES];
    decode(e.get(field)?.as_str()?, &mut out)?;
    Some(out)
}

/// A whole number in range, however JSON spelled it (`5`, `5.0`), as
/// JavaScript reads it.
fn count(e: &Map<String, Value>, field: &str, min: u32, max: u32) -> Option<u32> {
    let n = e.get(field)?.as_f64()?;
    let whole = n.fract() == 0.0 && n >= f64::from(min) && n <= f64::from(max);
    whole.then_some(n as u32)
}

fn text<'a>(e: &'a Map<String, Value>, field: &str, max: usize) -> Option<&'a str> {
    e.get(field)?.as_str().filter(|s| s.len() <= max)
}

fn parse_offer(fid: FileId, e: &Map<String, Value>) -> Option<FileOffer> {
    let name = clean_file_name(text(e, "name", MAX_FILE_NAME_BYTES)?)?;
    let mime = neutralise_name(text(e, "mime", MAX_MIME_BYTES)?);
    let size = count(e, "size", 0, MAX_FILE_TOGETHER)?;
    let expires_ms = count(e, "exp", 1, OFFER_LIFETIME_MS)?;
    count(e, "cs", CHUNK_BYTES as u32, CHUNK_BYTES as u32)?;
    let n = chunk_count(size);
    count(e, "n", n, n)?;
    let drop = if ["drop", "di", "dn"].iter().any(|f| e.contains_key(*f)) {
        let count_of = count(e, "dn", 2, MAX_DROP_FILES)?;
        Some(DropPlace {
            id: id(e, "drop")?,
            index: count(e, "di", 0, count_of - 1)?,
            count: count_of,
        })
    } else {
        None
    };
    Some(FileOffer {
        fid,
        name,
        size,
        mime,
        expires_ms,
        drop,
    })
}

/// A receiver's place in a file, as it goes to the sender in an `ack` frame.
/// Not sealed: the server could alter it, so it decides only what is sent
/// next, never whether a file is good.
///
/// ```text
/// fid (16) || next (u32) || limit (u32) || flags (u8, 1 = resend, 2 = verified)
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileAck {
    pub fid: FileId,
    /// The next chunk wanted: every one before it opened.
    pub next: u32,
    /// The sender may send every chunk below this one.
    pub limit: u32,
    /// A chunk is missing: go back to `next`.
    pub resend: bool,
    /// The hash matched.
    pub verified: bool,
}

pub const ACK_BYTES: usize = FID_BYTES + 4 + 4 + 1;

impl FileAck {
    /// None when `next` is past `limit`.
    pub fn build(&self) -> Option<[u8; ACK_BYTES]> {
        if self.next > self.limit {
            return None;
        }
        let mut out = [0; ACK_BYTES];
        out[..16].copy_from_slice(&self.fid);
        out[16..20].copy_from_slice(&self.next.to_be_bytes());
        out[20..24].copy_from_slice(&self.limit.to_be_bytes());
        out[24] = u8::from(self.resend) | u8::from(self.verified) << 1;
        Some(out)
    }

    pub fn parse(data: &[u8]) -> Option<Self> {
        let data: &[u8; ACK_BYTES] = data.try_into().ok()?;
        let (fid, rest) = data.split_first_chunk::<FID_BYTES>()?;
        let (next, rest) = rest.split_first_chunk::<4>()?;
        let (limit, flags) = rest.split_first_chunk::<4>()?;
        let ack = Self {
            fid: *fid,
            next: u32::from_be_bytes(*next),
            limit: u32::from_be_bytes(*limit),
            resend: flags[0] & 1 != 0,
            verified: flags[0] & 2 != 0,
        };
        (flags[0] <= 3 && ack.next <= ack.limit).then_some(ack)
    }
}

/// Why a chunk was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// The transfer is over: it finished, failed before or was closed.
    Closed,
    /// No such chunk, a file over every cap, or chunks still to come.
    Input,
    /// The file is not what it was when this chunk first went out.
    Changed,
    /// Not the next chunk of this file, altered on the way, or not the file
    /// its sender vouches for.
    Bad,
    /// The crypto backend failed.
    Backend,
    /// A FIPS build shares no files ([`allowed`]).
    Fips,
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Closed => "the transfer is over",
            Self::Input => "no such chunk",
            Self::Changed => "the file changed while it was sent",
            Self::Bad => "a chunk did not open",
            Self::Backend => "the crypto backend failed",
            Self::Fips => "file sharing is off in this build",
        })
    }
}

impl std::error::Error for Fault {}

/// What both ends know about one file's chunks.
struct Chunks {
    fid: FileId,
    size: usize,
    n: u32,
    /// None once the transfer is over.
    key: Option<FileKey>,
}

impl Chunks {
    fn new(fid: FileId, size: u32, key: FileKey) -> Result<Self, Fault> {
        if size > MAX_FILE_TOGETHER {
            return Err(Fault::Input);
        }
        Ok(Self {
            fid,
            size: size as usize,
            n: chunk_count(size),
            key: Some(key),
        })
    }

    /// File bytes, not padding, that chunk `idx` carries.
    fn bytes_in(&self, idx: u32) -> usize {
        self.size
            .saturating_sub(idx as usize * CHUNK_BYTES)
            .min(CHUNK_BYTES)
    }

    fn header(&self, idx: u32) -> [u8; HEADER_BYTES] {
        let mut header = [0; HEADER_BYTES];
        header[..FID_BYTES].copy_from_slice(&self.fid);
        header[FID_BYTES..FID_BYTES + 4].copy_from_slice(&idx.to_be_bytes());
        header[HEADER_BYTES - 1] = u8::from(idx + 1 == self.n);
        header
    }

    fn aad(&self, header: &[u8; HEADER_BYTES]) -> Vec<u8> {
        [LABEL.as_slice(), header, &self.n.to_be_bytes()].concat()
    }
}

fn nonce(idx: u32) -> [u8; GCM_NONCE_LEN] {
    let mut nonce = [0; GCM_NONCE_LEN];
    nonce[4..].copy_from_slice(&u64::from(idx).to_be_bytes());
    nonce
}

/// Seals one file's chunks. A chunk may be sealed again for a slow receiver,
/// but only to the same bytes: another plaintext under its nonce would break
/// the encryption, so a changed file closes the sealer and nothing of the new
/// chunk gets out.
pub struct FileSealer {
    chunks: Chunks,
    /// Each chunk's hash, from when it first went out.
    leaves: Vec<Option<[u8; SHA256_LEN]>>,
}

impl FileSealer {
    pub fn new(fid: FileId, size: u32, key: FileKey) -> Result<Self, Fault> {
        let chunks = Chunks::new(fid, size, key)?;
        let leaves = vec![None; chunks.n as usize];
        Ok(Self { chunks, leaves })
    }

    pub fn count(&self) -> u32 {
        self.chunks.n
    }

    /// `data` is the file's bytes at `idx * CHUNK_BYTES`: a full chunk, the
    /// file's tail, or nothing for a padding chunk.
    pub fn seal(&mut self, p: &dyn Primitives, idx: u32, data: &[u8]) -> Result<Vec<u8>, Fault> {
        if !allowed(p) {
            self.close();
            return Err(Fault::Fips);
        }
        let key = self.chunks.key.as_ref().ok_or(Fault::Closed)?;
        if idx >= self.chunks.n {
            return Err(Fault::Input);
        }
        if data.len() != self.chunks.bytes_in(idx) {
            self.close(); // the file grew or shrank
            return Err(Fault::Changed);
        }
        let mut plain = Zeroizing::new(vec![0; CHUNK_BYTES]);
        plain[..data.len()].copy_from_slice(data);
        let leaf = p.sha256(&plain).map_err(|_| Fault::Backend)?;
        if *self.leaves[idx as usize].get_or_insert(leaf) != leaf {
            self.close();
            return Err(Fault::Changed);
        }
        let header = self.chunks.header(idx);
        let aad = self.chunks.aad(&header);
        let sealed = p
            .aes_gcm_seal(key.0.as_slice(), &nonce(idx), &aad, &plain)
            .map_err(|_| Fault::Backend)?;
        Ok([header.as_slice(), &sealed].concat())
    }

    /// What to tell each accepter once every chunk has gone out; None before
    /// that, or after the file changed.
    pub fn hash(&self, p: &dyn Primitives) -> Option<FileHash> {
        self.chunks.key.as_ref()?;
        let leaves: Option<Vec<_>> = self.leaves.iter().copied().collect();
        FileHash::of(p, &leaves?).ok()
    }

    /// Wipes the key. Nothing seals after.
    pub fn close(&mut self) {
        self.chunks.key = None;
    }
}

/// Opens one file's chunks, in order and once each. Anything else closes it
/// for good. The chunks alone don't prove who made them: the file is good only
/// once [`check`](Self::check) has passed.
pub struct FileOpener {
    chunks: Chunks,
    /// The hash of each chunk opened so far.
    leaves: Vec<[u8; SHA256_LEN]>,
    done: bool,
}

impl FileOpener {
    pub fn new(fid: FileId, size: u32, key: FileKey) -> Result<Self, Fault> {
        let chunks = Chunks::new(fid, size, key)?;
        Ok(Self {
            chunks,
            leaves: Vec::new(),
            done: false,
        })
    }

    pub fn count(&self) -> u32 {
        self.chunks.n
    }

    /// Every chunk arrived and opened. What is left is the sender's hash.
    pub fn all_here(&self) -> bool {
        self.leaves.len() == self.chunks.n as usize
    }

    /// Every chunk arrived and the sender vouched for them. Only now may the
    /// file be saved, kept or a stream finished.
    pub fn done(&self) -> bool {
        self.done
    }

    /// The file bytes in the next chunk, without padding (none in a padding
    /// chunk).
    pub fn open(&mut self, p: &dyn Primitives, frame: &[u8]) -> Result<Zeroizing<Vec<u8>>, Fault> {
        let opened = self.open_next(p, frame);
        if opened.is_err() {
            self.close();
        }
        opened
    }

    /// Checks the file against the hash its sender gave. One that comes before
    /// the last chunk is `Input` and harmless: keep it and check again then.
    pub fn check(&mut self, p: &dyn Primitives, hash: &FileHash) -> Result<(), Fault> {
        if self.chunks.key.is_none() {
            return Err(Fault::Closed);
        }
        if !self.all_here() {
            return Err(Fault::Input);
        }
        let same = FileHash::of(p, &self.leaves).map(|ours| ours == *hash);
        self.close();
        self.done = same?;
        self.done.then_some(()).ok_or(Fault::Bad)
    }

    fn open_next(&mut self, p: &dyn Primitives, frame: &[u8]) -> Result<Zeroizing<Vec<u8>>, Fault> {
        if !allowed(p) {
            return Err(Fault::Fips);
        }
        let key = self.chunks.key.as_ref().ok_or(Fault::Closed)?;
        if self.all_here() {
            return Err(Fault::Bad);
        }
        let idx = self.leaves.len() as u32;
        let header = self.chunks.header(idx);
        let sealed = frame
            .strip_prefix(header.as_slice())
            .filter(|_| frame.len() == FRAME_BYTES)
            .ok_or(Fault::Bad)?;
        let aad = self.chunks.aad(&header);
        let mut plain = p
            .aes_gcm_open(key.0.as_slice(), &nonce(idx), &aad, sealed)
            .map_err(|_| Fault::Bad)?;
        let real = self.chunks.bytes_in(idx);
        if plain.len() != CHUNK_BYTES || plain[real..].iter().any(|b| *b != 0) {
            return Err(Fault::Bad);
        }
        self.leaves
            .push(p.sha256(&plain).map_err(|_| Fault::Backend)?);
        plain.truncate(real); // what it cuts is zeros
        Ok(plain)
    }

    /// Wipes the key. Nothing opens after.
    pub fn close(&mut self) {
        self.chunks.key = None;
    }
}

#[cfg(test)]
mod tests;
