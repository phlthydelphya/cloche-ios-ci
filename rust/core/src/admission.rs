//! Admission: the keys, knock proofs, authenticators, decision tags and sealed
//! names a guest and host exchange before anyone is let in.
//!
//! Byte-for-byte the web client's `client/src/admission/` (spec 1.2 to 1.9):
//! `keys.ts`, `proof.ts`, `decision.ts`, `name.ts`. Every variable field is
//! length-prefixed (`LP`); fixed-width fields are written raw at their width,
//! which the types here enforce. Keys are zeroized on drop, every check is
//! constant time, and a failed name decryption is `None` with no reason, so a
//! host cannot be made to reveal whether a knocker held the key.

use cloche_primitives::{constant_time_eq, Error, Primitives, Result, GCM_NONCE_LEN, GCM_TAG_LEN};
use zeroize::Zeroizing;

pub const SECRET_LEN: usize = 16;
pub const KEY_LEN: usize = 32;
pub const KP_HASH_LEN: usize = 32;
pub const KNOCK_ID_LEN: usize = 16;
pub const WELCOME_HASH_LEN: usize = 32;
pub const MAC_LEN: usize = 32;

const ADMIT_KEY_LABEL: &str = "latch/admit/v1";
const NAME_KEY_LABEL: &str = "latch/name/v1";
const PEEK_KEY_LABEL: &str = "latch/peek/v1";
const NOTE_KEY_LABEL: &str = "latch/note/v1";
const KNOCK_LABEL: &str = "latch/knock/v1";
const ADMIT_LABEL: &str = "latch/admit/v1";
const DECISION_LABEL: &str = "latch/decision/v1";
const NAME_AAD_LABEL: &str = "latch/name-aad/v1";
const NOTE_AAD_LABEL: &str = "latch/note-aad/v1";
const PEEK_AAD_LABEL: &str = "latch/peek-aad/v1";

/// The one size of a sealed door note (`note.ts` `SEALED_NOTE_BYTES`, doornote.go).
pub const SEALED_NOTE_LEN: usize = 1024;
const NOTE_PLAIN_LEN: usize = SEALED_NOTE_LEN - GCM_NONCE_LEN - GCM_TAG_LEN;
/// The longest door note in UTF-16 units, as a textarea's maxLength counts
/// them (`note.ts` `MAX_NOTE_LENGTH`). At most three UTF-8 bytes each, so any
/// note this long fits.
pub const MAX_NOTE_LENGTH: usize = 280;
/// The cap on a sealed peek (`peek.ts` `MAX_PEEK_BYTES`, peephole.go).
pub const MAX_PEEK_LEN: usize = 8 << 10;
/// The most JPEG a peek can carry and still fit under the cap.
pub const MAX_PEEK_IMAGE: usize = MAX_PEEK_LEN - GCM_NONCE_LEN - GCM_TAG_LEN - 1;

const PEEK_CAMERA: u8 = 1;
const PEEK_MIC: u8 = 2;
const PEEK_RULES_MET: u8 = 4;
const PEEK_PREVIEW_OFF: u8 = 8;

/// `LP(x) = uint16be(len(x)) || x`, appended to `out`.
fn lp(out: &mut Vec<u8>, value: &[u8]) -> Result<()> {
    let len = u16::try_from(value.len()).map_err(|_| Error::InvalidInput)?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(value);
    Ok(())
}

/// The four keys admission runs on, each HKDF-SHA256 over S, salted with the room id.
pub struct AdmissionKeys {
    admit: Zeroizing<[u8; KEY_LEN]>,
    name: Zeroizing<[u8; KEY_LEN]>,
    peek: Zeroizing<[u8; KEY_LEN]>,
    note: Zeroizing<[u8; KEY_LEN]>,
}

impl std::fmt::Debug for AdmissionKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AdmissionKeys(..)")
    }
}

impl AdmissionKeys {
    /// `K_x = HKDF-SHA256(ikm = S, salt = roomId, info = LP(label))`, 256 bits each.
    pub fn derive(p: &dyn Primitives, secret: &[u8; SECRET_LEN], room_id: &str) -> Result<Self> {
        let one = |label: &str| -> Result<Zeroizing<[u8; KEY_LEN]>> {
            let mut info = Vec::with_capacity(2 + label.len());
            lp(&mut info, label.as_bytes())?;
            let mut key = Zeroizing::new([0u8; KEY_LEN]);
            p.hkdf_sha256(room_id.as_bytes(), secret, &info, &mut *key)?;
            Ok(key)
        };
        Ok(Self {
            admit: one(ADMIT_KEY_LABEL)?,
            name: one(NAME_KEY_LABEL)?,
            peek: one(PEEK_KEY_LABEL)?,
            note: one(NOTE_KEY_LABEL)?,
        })
    }

    /// `K_peek`, for the waiting room's peephole snapshots.
    pub fn peek_key(&self) -> &[u8; KEY_LEN] {
        &self.peek
    }

    /// `K_note`, for the host's note to the waiting room.
    pub fn note_key(&self) -> &[u8; KEY_LEN] {
        &self.note
    }
}

/// The fields every knock is bound to.
#[derive(Debug, Clone, Copy)]
pub struct KnockFields<'a> {
    pub room_id: &'a str,
    pub client_id: &'a str,
    /// SHA-256 of the guest's KeyPackage bytes.
    pub kp_hash: [u8; KP_HASH_LEN],
    /// 128 random bits, new for every knock including a re-knock.
    pub knock_id: [u8; KNOCK_ID_LEN],
}

fn knock_input(label: &str, f: &KnockFields<'_>, tail: &[u8]) -> Result<Vec<u8>> {
    let mut v = Vec::with_capacity(64 + f.room_id.len() + f.client_id.len() + tail.len());
    lp(&mut v, label.as_bytes())?;
    lp(&mut v, f.room_id.as_bytes())?;
    lp(&mut v, f.client_id.as_bytes())?;
    v.extend_from_slice(&f.kp_hash);
    v.extend_from_slice(&f.knock_id);
    v.extend_from_slice(tail);
    Ok(v)
}

/// A fresh `knockId`.
pub fn new_knock_id(p: &dyn Primitives) -> Result<[u8; KNOCK_ID_LEN]> {
    let mut id = [0u8; KNOCK_ID_LEN];
    p.random(&mut id)?;
    Ok(id)
}

/// `proof = HMAC(K_admit, LP("latch/knock/v1") || LP(roomId) || LP(clientId) || kpHash || knockId)`.
pub fn knock_proof(
    p: &dyn Primitives,
    keys: &AdmissionKeys,
    f: &KnockFields<'_>,
) -> Result<[u8; MAC_LEN]> {
    p.hmac_sha256(&*keys.admit, &knock_input(KNOCK_LABEL, f, &[])?)
}

/// The host's first check (1.7), constant time.
pub fn verify_knock_proof(
    p: &dyn Primitives,
    keys: &AdmissionKeys,
    f: &KnockFields<'_>,
    proof: &[u8],
) -> Result<bool> {
    Ok(constant_time_eq(&knock_proof(p, keys, f)?, proof))
}

/// `admitAuth = HMAC(K_admit, LP("latch/admit/v1") || LP(roomId) || LP(clientId) || kpHash || knockId || welcomeHash)`.
pub fn admit_auth(
    p: &dyn Primitives,
    keys: &AdmissionKeys,
    f: &KnockFields<'_>,
    welcome_hash: &[u8; WELCOME_HASH_LEN],
) -> Result<[u8; MAC_LEN]> {
    p.hmac_sha256(&*keys.admit, &knock_input(ADMIT_LABEL, f, welcome_hash)?)
}

/// The guest's check that an S-holder admitted it at this Welcome, constant time.
pub fn verify_admit_auth(
    p: &dyn Primitives,
    keys: &AdmissionKeys,
    f: &KnockFields<'_>,
    welcome_hash: &[u8; WELCOME_HASH_LEN],
    tag: &[u8],
) -> Result<bool> {
    Ok(constant_time_eq(
        &admit_auth(p, keys, f, welcome_hash)?,
        tag,
    ))
}

/// Host-tagged decisions (3.3). One raw byte on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    NotNow = 0x01,
    Denied = 0x02,
    Password = 0x03,
    IncompatibleClient = 0x04,
}

/// `tag = HMAC(K_admit, LP("latch/decision/v1") || LP(roomId) || LP(clientId) || kpHash || knockId || decision)`.
pub fn decision_tag(
    p: &dyn Primitives,
    keys: &AdmissionKeys,
    f: &KnockFields<'_>,
    d: Decision,
) -> Result<[u8; MAC_LEN]> {
    p.hmac_sha256(&*keys.admit, &knock_input(DECISION_LABEL, f, &[d as u8])?)
}

/// The guest's check of a host decision, constant time.
pub fn verify_decision_tag(
    p: &dyn Primitives,
    keys: &AdmissionKeys,
    f: &KnockFields<'_>,
    d: Decision,
    tag: &[u8],
) -> Result<bool> {
    Ok(constant_time_eq(&decision_tag(p, keys, f, d)?, tag))
}

fn name_aad(room_id: &str, client_id: &str) -> Result<Vec<u8>> {
    let mut v = Vec::new();
    lp(&mut v, NAME_AAD_LABEL.as_bytes())?;
    lp(&mut v, room_id.as_bytes())?;
    lp(&mut v, client_id.as_bytes())?;
    Ok(v)
}

/// A knocker's display name sealed under `K_name`: `nonce(12) || ciphertext || tag(16)`.
pub fn seal_display_name(
    p: &dyn Primitives,
    keys: &AdmissionKeys,
    room_id: &str,
    client_id: &str,
    name: &str,
) -> Result<Vec<u8>> {
    let mut nonce = [0u8; GCM_NONCE_LEN];
    p.random(&mut nonce)?;
    let body = p.aes_gcm_seal(
        &*keys.name,
        &nonce,
        &name_aad(room_id, client_id)?,
        name.as_bytes(),
    )?;
    let mut out = Vec::with_capacity(GCM_NONCE_LEN + body.len());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&body);
    Ok(out)
}

/// Opens a sealed display name. Every failure (short, tampered, wrong room or
/// client, not UTF-8) is `None`, and the caller shows a placeholder (spec 1.4).
pub fn open_display_name(
    p: &dyn Primitives,
    keys: &AdmissionKeys,
    room_id: &str,
    client_id: &str,
    sealed: &[u8],
) -> Option<String> {
    if sealed.len() < GCM_NONCE_LEN + GCM_TAG_LEN {
        return None;
    }
    let (nonce, body) = sealed.split_at(GCM_NONCE_LEN);
    let nonce: &[u8; GCM_NONCE_LEN] = nonce.try_into().ok()?;
    let plain = p
        .aes_gcm_open(
            &*keys.name,
            nonce,
            &name_aad(room_id, client_id).ok()?,
            body,
        )
        .ok()?;
    String::from_utf8(plain.to_vec()).ok()
}

/// `nonce(12) || AES-GCM(key, nonce, aad, plain)`.
fn seal_with(
    p: &dyn Primitives,
    key: &[u8; KEY_LEN],
    nonce: &[u8; GCM_NONCE_LEN],
    aad: &[u8],
    plain: &[u8],
) -> Result<Vec<u8>> {
    let body = p.aes_gcm_seal(key, nonce, aad, plain)?;
    let mut out = Vec::with_capacity(GCM_NONCE_LEN + body.len());
    out.extend_from_slice(nonce);
    out.extend_from_slice(&body);
    Ok(out)
}

/// A fresh random nonce: never a counter, as a repeat under one key loses
/// both plaintexts.
fn fresh_nonce(p: &dyn Primitives) -> Result<[u8; GCM_NONCE_LEN]> {
    let mut nonce = [0u8; GCM_NONCE_LEN];
    p.random(&mut nonce)?;
    Ok(nonce)
}

/// Opens `nonce || ciphertext || tag`; every failure is `None`.
fn open_with(
    p: &dyn Primitives,
    key: &[u8; KEY_LEN],
    aad: &[u8],
    sealed: &[u8],
) -> Option<Zeroizing<Vec<u8>>> {
    if sealed.len() < GCM_NONCE_LEN + GCM_TAG_LEN {
        return None;
    }
    let (nonce, body) = sealed.split_at(GCM_NONCE_LEN);
    let nonce: &[u8; GCM_NONCE_LEN] = nonce.try_into().ok()?;
    p.aes_gcm_open(key, nonce, aad, body)
        .ok()
        .map(|plain| Zeroizing::new(plain.to_vec()))
}

fn note_aad(room_id: &str) -> Result<Vec<u8>> {
    let mut v = Vec::new();
    lp(&mut v, NOTE_AAD_LABEL.as_bytes())?;
    lp(&mut v, room_id.as_bytes())?;
    Ok(v)
}

/// A note's plaintext: `uint16be(len) || UTF-8 || zeros`, one fixed size, so
/// the ciphertext doesn't give the length away.
fn note_plain(text: &str) -> Result<Zeroizing<Vec<u8>>> {
    let units = text.encode_utf16().count();
    if units == 0 || units > MAX_NOTE_LENGTH {
        return Err(Error::InvalidInput);
    }
    let len = u16::try_from(text.len()).map_err(|_| Error::InvalidInput)?;
    let mut plain = Zeroizing::new(vec![0u8; NOTE_PLAIN_LEN]);
    plain[..2].copy_from_slice(&len.to_be_bytes());
    plain[2..2 + text.len()].copy_from_slice(text.as_bytes());
    Ok(plain)
}

/// The host's note to the waiting room, sealed under `K_note` (`note.ts`
/// `sealNote`): exactly [`SEALED_NOTE_LEN`] bytes. An empty or too-long note
/// is `InvalidInput`.
pub fn seal_note(
    p: &dyn Primitives,
    keys: &AdmissionKeys,
    room_id: &str,
    text: &str,
) -> Result<Vec<u8>> {
    seal_with(
        p,
        &keys.note,
        &fresh_nonce(p)?,
        &note_aad(room_id)?,
        &note_plain(text)?,
    )
}

/// Opens a relayed note (`note.ts` `openNote`); anything that is not one is `None`.
pub fn open_note(
    p: &dyn Primitives,
    keys: &AdmissionKeys,
    room_id: &str,
    sealed: &[u8],
) -> Option<String> {
    if sealed.len() != SEALED_NOTE_LEN {
        return None;
    }
    let plain = open_with(p, &keys.note, &note_aad(room_id).ok()?, sealed)?;
    let len = usize::from(u16::from_be_bytes([plain[0], plain[1]]));
    if len == 0 || len > NOTE_PLAIN_LEN - 2 {
        return None;
    }
    let text = std::str::from_utf8(&plain[2..2 + len]).ok()?;
    (text.encode_utf16().count() <= MAX_NOTE_LENGTH).then(|| text.to_owned())
}

/// Whose peek, as the receiving host knows them: built from what it already
/// holds, never from fields inside the peek, so a peek can't be replayed onto
/// another knock or room.
#[derive(Debug, Clone, Copy)]
pub struct PeekContext<'a> {
    pub room_id: &'a str,
    pub client_id: &'a str,
    pub knock_id: &'a [u8; KNOCK_ID_LEN],
    /// Positive, rising with each peek of one knock.
    pub seq: u64,
}

/// A waiting guest's peephole snapshot (`peek.ts` `PeekSnapshot`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PeekSnapshot {
    pub camera: bool,
    pub mic: bool,
    pub rules_met: bool,
    /// The guest turned the preview off: status only.
    pub preview_off: bool,
    /// A small JPEG, or `None` with the camera resting or the preview off.
    pub image: Option<Vec<u8>>,
}

fn peek_aad(who: &PeekContext<'_>) -> Result<Vec<u8>> {
    let mut v = Vec::new();
    lp(&mut v, PEEK_AAD_LABEL.as_bytes())?;
    lp(&mut v, who.room_id.as_bytes())?;
    lp(&mut v, who.client_id.as_bytes())?;
    lp(&mut v, who.knock_id)?;
    lp(&mut v, who.seq.to_string().as_bytes())?;
    Ok(v)
}

fn peek_plain(who: &PeekContext<'_>, snap: &PeekSnapshot) -> Result<Vec<u8>> {
    let image = snap.image.as_deref().unwrap_or_default();
    if who.seq == 0 || image.len() > MAX_PEEK_IMAGE {
        return Err(Error::InvalidInput);
    }
    let flags = [
        (snap.camera, PEEK_CAMERA),
        (snap.mic, PEEK_MIC),
        (snap.rules_met, PEEK_RULES_MET),
        (snap.preview_off, PEEK_PREVIEW_OFF),
    ]
    .iter()
    .filter(|(on, _)| *on)
    .fold(0u8, |acc, (_, bit)| acc | bit);
    let mut plain = Vec::with_capacity(1 + image.len());
    plain.push(flags);
    plain.extend_from_slice(image);
    Ok(plain)
}

/// A waiting guest's snapshot sealed under `K_peek` (`peek.ts` `sealPeek`).
/// A zero seq or an image over [`MAX_PEEK_IMAGE`] is `InvalidInput`.
pub fn seal_peek(
    p: &dyn Primitives,
    keys: &AdmissionKeys,
    who: &PeekContext<'_>,
    snap: &PeekSnapshot,
) -> Result<Vec<u8>> {
    seal_with(
        p,
        &keys.peek,
        &fresh_nonce(p)?,
        &peek_aad(who)?,
        &peek_plain(who, snap)?,
    )
}

/// Opens a relayed peek (`peek.ts` `openPeek`); anything that is not one is
/// `None`, and the host shows "No preview".
pub fn open_peek(
    p: &dyn Primitives,
    keys: &AdmissionKeys,
    who: &PeekContext<'_>,
    sealed: &[u8],
) -> Option<PeekSnapshot> {
    if sealed.len() < GCM_NONCE_LEN + GCM_TAG_LEN + 1 || sealed.len() > MAX_PEEK_LEN {
        return None;
    }
    let plain = open_with(p, &keys.peek, &peek_aad(who).ok()?, sealed)?;
    let flags = plain[0];
    if flags > 15 {
        return None;
    }
    Some(PeekSnapshot {
        camera: flags & PEEK_CAMERA != 0,
        mic: flags & PEEK_MIC != 0,
        rules_met: flags & PEEK_RULES_MET != 0,
        preview_off: flags & PEEK_PREVIEW_OFF != 0,
        image: (plain.len() > 1).then(|| plain[1..].to_vec()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Produced by the web client's own code (client/src/admission keys.ts, proof.ts,
    // decision.ts, name.ts) under Node on 2026-12-09.
    const SECRET: &str = "a0a1a2a3a4a5a6a7a8a9aaabacadaeaf";
    const ROOM: &str = "AbCdEfGhIjKlMnOpQrStUv";
    const CLIENT: &str = "c-7f3e9a1b";
    const KP_HASH: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
    const KNOCK_ID: &str = "f0efeeedecebeae9e8e7e6e5e4e3e2e1";
    const WELCOME_HASH: &str = "55545756515053525d5c5f5e59585b5a45444746414043424d4c4f4e49484b4a";
    const KNOCK_PROOF: &str = "28ac2f01d915cfea2a0274ded1c5e490cc45627d67c3b69859841a8527ce6132";
    const ADMIT_AUTH: &str = "9a33d3c58afe70052924292122000e784487221ad59e436551db34a9f3f4c4e3";
    const TAGS: [(Decision, &str); 4] = [
        (
            Decision::NotNow,
            "a725d98290aaa696db4bd4a3800d13f881b7819ffdf68c116819ef4de61252fc",
        ),
        (
            Decision::Denied,
            "bf2dcd20358ead02b1f8ecb4544ae866f4efe18ae9d921c3da9e87801e46df03",
        ),
        (
            Decision::Password,
            "50bf36ba8582a80af84f47cb8bffa212fe15aff6ffcb9447ff8ea2207043d970",
        ),
        (
            Decision::IncompatibleClient,
            "dd8e586e46149041b9f3a5a6838052db9c2c179f6d4456e91ba85808aa5a2fe9",
        ),
    ];
    const NAME_SEALED: &str =
        "101112131415161718191a1b29112733dbf2ba769b8c9cfbd895e11e68902867b244a08e320368";

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    fn arr<const N: usize>(s: &str) -> [u8; N] {
        hex(s).try_into().unwrap()
    }

    fn fields() -> KnockFields<'static> {
        KnockFields {
            room_id: ROOM,
            client_id: CLIENT,
            kp_hash: arr(KP_HASH),
            knock_id: arr(KNOCK_ID),
        }
    }

    #[test]
    fn matches_web_client_vectors_on_every_backend() {
        for p in cloche_primitives::all_backends() {
            let keys = AdmissionKeys::derive(p, &arr(SECRET), ROOM).unwrap();
            let f = fields();
            assert_eq!(
                knock_proof(p, &keys, &f).unwrap().to_vec(),
                hex(KNOCK_PROOF),
                "{}",
                p.name()
            );
            assert_eq!(
                admit_auth(p, &keys, &f, &arr(WELCOME_HASH))
                    .unwrap()
                    .to_vec(),
                hex(ADMIT_AUTH),
                "{}",
                p.name()
            );
            for (d, tag) in TAGS {
                assert_eq!(
                    decision_tag(p, &keys, &f, d).unwrap().to_vec(),
                    hex(tag),
                    "{} {d:?}",
                    p.name()
                );
                assert!(verify_decision_tag(p, &keys, &f, d, &hex(tag)).unwrap());
            }
            assert_eq!(
                open_display_name(p, &keys, ROOM, CLIENT, &hex(NAME_SEALED)).as_deref(),
                Some("Mina Okafor")
            );
        }
    }

    #[test]
    fn checks_fail_closed() {
        for p in cloche_primitives::all_backends() {
            let keys = AdmissionKeys::derive(p, &arr(SECRET), ROOM).unwrap();
            let f = fields();
            let proof = knock_proof(p, &keys, &f).unwrap();
            assert!(verify_knock_proof(p, &keys, &f, &proof).unwrap());
            assert!(!verify_knock_proof(p, &keys, &f, &proof[..16]).unwrap());
            let mut forged = proof;
            forged[31] ^= 1;
            assert!(!verify_knock_proof(p, &keys, &f, &forged).unwrap());

            // A different room's secret, client or knock never verifies.
            let other = AdmissionKeys::derive(p, &arr(SECRET), "ZZZZZZZZZZZZZZZZZZZZZZ").unwrap();
            assert!(!verify_knock_proof(p, &other, &f, &proof).unwrap());
            let mut g = f;
            g.knock_id[0] ^= 1;
            assert!(!verify_knock_proof(p, &keys, &g, &proof).unwrap());
            assert!(!verify_admit_auth(p, &keys, &f, &[0; 32], &hex(ADMIT_AUTH)).unwrap());
            assert!(!verify_decision_tag(p, &keys, &f, Decision::Denied, &hex(TAGS[0].1)).unwrap());

            // Names: wrong client, tampered, or short all read as no name.
            let sealed = hex(NAME_SEALED);
            assert_eq!(
                open_display_name(p, &keys, ROOM, "someone-else", &sealed),
                None
            );
            let mut t = sealed.clone();
            t[20] ^= 1;
            assert_eq!(open_display_name(p, &keys, ROOM, CLIENT, &t), None);
            assert_eq!(
                open_display_name(p, &keys, ROOM, CLIENT, &sealed[..27]),
                None
            );
        }
    }

    #[test]
    fn seal_round_trips_with_fresh_nonces() {
        for p in cloche_primitives::all_backends() {
            let keys = AdmissionKeys::derive(p, &arr(SECRET), ROOM).unwrap();
            let a = seal_display_name(p, &keys, ROOM, CLIENT, "Théo").unwrap();
            let b = seal_display_name(p, &keys, ROOM, CLIENT, "Théo").unwrap();
            assert_ne!(a[..12], b[..12], "nonces differ");
            assert_eq!(
                open_display_name(p, &keys, ROOM, CLIENT, &a).as_deref(),
                Some("Théo")
            );
            assert_ne!(new_knock_id(p).unwrap(), new_knock_id(p).unwrap());
        }
    }

    // Produced by the web client's own note.ts and peek.ts under Node on
    // 2026-12-11, with getRandomValues pinned to these nonces.
    const NOTE_NONCE: &str = "202122232425262728292a2b";
    const NOTE_TEXT: &str = "Back in five — grab a tea ☕";
    const PEEK_NONCE: &str = "303132333435363738393a3b";
    const PEEK_IMAGE: &str = "ffd8ffe000104a464946ffd9";
    const PEEK_SEALED: &str =
        "303132333435363738393a3b2d53d93067dbe32e8f25ff85b7743a2cf2f8bf08ab7aa6c4f828c4d8c2";
    const PEEK2_NONCE: &str = "404142434445464748494a4b";
    const PEEK2_SEALED: &str = "404142434445464748494a4b690765b8b274c67b3ac51d1296eae14f3e";

    fn note_sealed() -> Vec<u8> {
        hex(include_str!("testdata/door-note.hex").trim())
    }

    fn peek_who(seq: u64) -> ([u8; 16], u64) {
        (arr(KNOCK_ID), seq)
    }

    #[test]
    fn notes_match_the_web_client() {
        for p in cloche_primitives::all_backends() {
            let keys = AdmissionKeys::derive(p, &arr(SECRET), ROOM).unwrap();
            let sealed = note_sealed();
            assert_eq!(sealed.len(), SEALED_NOTE_LEN);
            let made = seal_with(
                p,
                &keys.note,
                &arr(NOTE_NONCE),
                &note_aad(ROOM).unwrap(),
                &note_plain(NOTE_TEXT).unwrap(),
            )
            .unwrap();
            assert_eq!(made, sealed, "{}", p.name());
            assert_eq!(
                open_note(p, &keys, ROOM, &sealed).as_deref(),
                Some(NOTE_TEXT)
            );
            let fresh = seal_note(p, &keys, ROOM, "Running 5 minutes late").unwrap();
            assert_eq!(fresh.len(), SEALED_NOTE_LEN);
            assert_eq!(
                open_note(p, &keys, ROOM, &fresh).as_deref(),
                Some("Running 5 minutes late")
            );
        }
    }

    #[test]
    fn notes_fail_closed() {
        let p = cloche_primitives::all_backends()[0];
        let keys = AdmissionKeys::derive(p, &arr(SECRET), ROOM).unwrap();
        let sealed = note_sealed();
        assert_eq!(open_note(p, &keys, "ZZZZZZZZZZZZZZZZZZZZZZ", &sealed), None);
        let mut t = sealed.clone();
        t[40] ^= 1;
        assert_eq!(open_note(p, &keys, ROOM, &t), None);
        assert_eq!(open_note(p, &keys, ROOM, &sealed[..1023]), None);
        assert!(seal_note(p, &keys, ROOM, "").is_err());
        // 280 UTF-16 units fit, even at three UTF-8 bytes each; 281 do not.
        let long = "☕".repeat(MAX_NOTE_LENGTH);
        let sealed = seal_note(p, &keys, ROOM, &long).unwrap();
        assert_eq!(open_note(p, &keys, ROOM, &sealed), Some(long.clone()));
        assert!(seal_note(p, &keys, ROOM, &format!("{long}a")).is_err());
    }

    #[test]
    fn peeks_match_the_web_client() {
        for p in cloche_primitives::all_backends() {
            let keys = AdmissionKeys::derive(p, &arr(SECRET), ROOM).unwrap();
            let (knock_id, seq) = peek_who(7);
            let who = PeekContext {
                room_id: ROOM,
                client_id: CLIENT,
                knock_id: &knock_id,
                seq,
            };
            let snap = PeekSnapshot {
                camera: true,
                mic: false,
                rules_met: true,
                preview_off: false,
                image: Some(hex(PEEK_IMAGE)),
            };
            let made = seal_with(
                p,
                &keys.peek,
                &arr(PEEK_NONCE),
                &peek_aad(&who).unwrap(),
                &peek_plain(&who, &snap).unwrap(),
            )
            .unwrap();
            assert_eq!(made, hex(PEEK_SEALED), "{}", p.name());
            assert_eq!(open_peek(p, &keys, &who, &hex(PEEK_SEALED)), Some(snap));

            let who2 = PeekContext { seq: 8, ..who };
            let snap2 = PeekSnapshot {
                camera: false,
                mic: true,
                rules_met: false,
                preview_off: true,
                image: None,
            };
            let made = seal_with(
                p,
                &keys.peek,
                &arr(PEEK2_NONCE),
                &peek_aad(&who2).unwrap(),
                &peek_plain(&who2, &snap2).unwrap(),
            )
            .unwrap();
            assert_eq!(made, hex(PEEK2_SEALED), "{}", p.name());
            assert_eq!(open_peek(p, &keys, &who2, &hex(PEEK2_SEALED)), Some(snap2));
        }
    }

    #[test]
    fn peeks_fail_closed() {
        let p = cloche_primitives::all_backends()[0];
        let keys = AdmissionKeys::derive(p, &arr(SECRET), ROOM).unwrap();
        let (knock_id, seq) = peek_who(7);
        let who = PeekContext {
            room_id: ROOM,
            client_id: CLIENT,
            knock_id: &knock_id,
            seq,
        };
        let sealed = hex(PEEK_SEALED);
        // Another seq, client or knock: a replay opens as nothing.
        assert_eq!(
            open_peek(p, &keys, &PeekContext { seq: 8, ..who }, &sealed),
            None
        );
        assert_eq!(
            open_peek(
                p,
                &keys,
                &PeekContext {
                    client_id: "x",
                    ..who
                },
                &sealed
            ),
            None
        );
        let other = [0u8; 16];
        assert_eq!(
            open_peek(
                p,
                &keys,
                &PeekContext {
                    knock_id: &other,
                    ..who
                },
                &sealed
            ),
            None
        );
        assert_eq!(open_peek(p, &keys, &who, &sealed[..28]), None);
        let big = PeekSnapshot {
            image: Some(vec![0; MAX_PEEK_IMAGE + 1]),
            ..PeekSnapshot::default()
        };
        assert!(seal_peek(p, &keys, &who, &big).is_err());
        assert!(seal_peek(
            p,
            &keys,
            &PeekContext { seq: 0, ..who },
            &PeekSnapshot::default()
        )
        .is_err());
        let full = PeekSnapshot {
            image: Some(vec![9; MAX_PEEK_IMAGE]),
            ..PeekSnapshot::default()
        };
        let sealed = seal_peek(p, &keys, &who, &full).unwrap();
        assert_eq!(sealed.len(), MAX_PEEK_LEN);
        assert_eq!(open_peek(p, &keys, &who, &sealed), Some(full));
    }

    #[test]
    fn debug_never_shows_keys() {
        let p = cloche_primitives::all_backends()[0];
        let keys = AdmissionKeys::derive(p, &arr(SECRET), ROOM).unwrap();
        assert_eq!(format!("{keys:?}"), "AdmissionKeys(..)");
    }
}
