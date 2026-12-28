//! RFC 9605 SFrame for Cloche media, byte for byte as the web's
//! `client/crypto-worker.js` and mls-wasm (contract
//! `docs/superpowers/specs/2026-12-05-sframe-rfc9605-contract.md` in the Cloche repo).
//!
//! Profile: cipher suite `AES_128_GCM_SHA256_128` (0x0004) only, MLS KIDs with
//! S = 16 and E = 8. There is no other format, no plaintext path and no
//! fallback.
//!
//! ```text
//! wire     = clear_prefix || SFrame_header || AES-GCM ciphertext || 16-byte tag
//! metadata = u8(codec) || u8(prefix_length) || clear_prefix
//! AAD      = SFrame_header || metadata
//! ```
//!
//! This module is the codec: KIDs, the compact header, key derivation and one
//! frame in or out. Who may send, counters, budgets, epochs and replay windows
//! belong to the media authority that holds it.

use std::fmt;

use cloche_primitives::{Error, Primitives, Result, GCM_NONCE_LEN, GCM_TAG_LEN};
use zeroize::Zeroizing;

/// SFrame cipher suite `AES_128_GCM_SHA256_128`.
pub const SUITE: u16 = 0x0004;
/// Largest encoded frame (clear prefix included) Cloche seals or accepts.
pub const MAX_FRAME: usize = 1 << 20;
/// Longest Cloche header: config byte, 7 KID bytes, 4 CTR bytes.
pub const MAX_HEADER: usize = 12;
/// Largest wire frame accepted.
pub const MAX_WIRE: usize = MAX_FRAME + MAX_HEADER + GCM_TAG_LEN;
/// KIDs are below 2^56 (32-bit serial, 16-bit leaf, 8-bit epoch).
pub const MAX_KID: u64 = 1 << 56;
/// Frame counters are below 2^32; the session ends before.
pub const COUNTER_LIMIT: u64 = 1 << 32;
/// Leaf indices are below 2^16 (S = 16).
pub const LEAF_LIMIT: u32 = 1 << 16;

const KEY_LEN: usize = 16;
const KEY_LABEL: &[u8] = b"SFrame 1.0 Secret key ";
const SALT_LABEL: &[u8] = b"SFrame 1.0 Secret salt ";

/// The codec an encoded frame carries. Its wire value is the metadata byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    Opus = 1,
    Vp8 = 2,
}

/// What the negotiated transform says a frame is: its codec and how many
/// leading bytes stay in the clear. Never read from the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    pub codec: Codec,
    pub prefix: usize,
}

impl Shape {
    /// One Opus TOC byte.
    pub const OPUS: Shape = Shape {
        codec: Codec::Opus,
        prefix: 1,
    };
    /// A VP8 key frame's ten-byte header.
    pub const VP8_KEY: Shape = Shape {
        codec: Codec::Vp8,
        prefix: 10,
    };
    /// A VP8 delta frame's three-byte header.
    pub const VP8_DELTA: Shape = Shape {
        codec: Codec::Vp8,
        prefix: 3,
    };

    fn metadata(&self, clear: &[u8]) -> Vec<u8> {
        let mut m = Vec::with_capacity(2 + clear.len());
        m.push(self.codec as u8);
        m.push(self.prefix as u8);
        m.extend_from_slice(clear);
        m
    }
}

/// `(serial << 24) | (leaf << 8) | (epoch mod 256)`, or `None` for a leaf at
/// or above 2^16 (mls-wasm `compose_sframe_kid`).
pub fn compose_kid(serial: u32, leaf: u32, epoch: u64) -> Option<u64> {
    if leaf >= LEAF_LIMIT {
        return None;
    }
    let kid = (u64::from(serial) << 24) | (u64::from(leaf) << 8) | (epoch & 0xff);
    (kid < MAX_KID).then_some(kid)
}

/// A KID split back into what it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KidParts {
    pub serial: u32,
    pub leaf: u32,
    /// The low eight bits of the epoch.
    pub epoch_selector: u8,
}

pub fn kid_parts(kid: u64) -> KidParts {
    KidParts {
        serial: (kid >> 24) as u32,
        leaf: ((kid >> 8) & 0xffff) as u32,
        epoch_selector: (kid & 0xff) as u8,
    }
}

/// One sender's key and salt for one KID (RFC 9605 section 4.4.2).
pub struct KeySalt {
    key: Zeroizing<[u8; KEY_LEN]>,
    salt: Zeroizing<[u8; GCM_NONCE_LEN]>,
}

impl fmt::Debug for KeySalt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("KeySalt(..)")
    }
}

impl KeySalt {
    /// Derives the material for `kid` from the epoch's 16-byte `base_key`.
    pub fn derive(p: &dyn Primitives, base_key: &[u8], kid: u64) -> Result<Self> {
        if base_key.len() != KEY_LEN {
            return Err(Error::InvalidInput);
        }
        let mut key = Zeroizing::new([0u8; KEY_LEN]);
        let mut salt = Zeroizing::new([0u8; GCM_NONCE_LEN]);
        p.hkdf_sha256(&[], base_key, &info(KEY_LABEL, kid), key.as_mut())?;
        p.hkdf_sha256(&[], base_key, &info(SALT_LABEL, kid), salt.as_mut())?;
        Ok(Self { key, salt })
    }

    /// `salt XOR u96(ctr)`.
    fn nonce(&self, ctr: u64) -> [u8; GCM_NONCE_LEN] {
        let mut n = *self.salt;
        for (b, c) in n[GCM_NONCE_LEN - 8..].iter_mut().zip(ctr.to_be_bytes()) {
            *b ^= c;
        }
        n
    }

    #[cfg(test)]
    fn parts(&self) -> (&[u8], &[u8]) {
        (self.key.as_slice(), self.salt.as_slice())
    }
}

/// The derivation label: `label || u64(kid) || u16(suite)`, the KID always eight bytes.
fn info(label: &[u8], kid: u64) -> Vec<u8> {
    let mut i = Vec::with_capacity(label.len() + 10);
    i.extend_from_slice(label);
    i.extend_from_slice(&kid.to_be_bytes());
    i.extend_from_slice(&SUITE.to_be_bytes());
    i
}

/// RFC 9605 section 4.3 compact header for any u64 KID and CTR (Appendix C.1).
pub fn encode_header(kid: u64, ctr: u64) -> Vec<u8> {
    let (kc, kid_be, kn) = compact(kid);
    let (cc, ctr_be, cn) = compact(ctr);
    let mut h = Vec::with_capacity(1 + kn + cn);
    h.push((kc << 4) | cc);
    h.extend_from_slice(&kid_be[8 - kn..]);
    h.extend_from_slice(&ctr_be[8 - cn..]);
    h
}

/// Values below 8 sit in the config nibble with no bytes; others take code
/// `7 + n` and their `n` minimal big-endian bytes (the tail of the array).
fn compact(v: u64) -> (u8, [u8; 8], usize) {
    let be = v.to_be_bytes();
    if v < 8 {
        return (v as u8, be, 0);
    }
    let n = 8 - (v.leading_zeros() / 8) as usize;
    (7 + n as u8, be, n)
}

/// A parsed header: its KID, its CTR and how many bytes it took.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub kid: u64,
    pub ctr: u64,
    pub len: usize,
}

/// Parses an RFC 9605 header at the start of `bytes`, refusing truncated or
/// non-minimal integers.
pub fn decode_header(bytes: &[u8]) -> Option<Header> {
    let config = *bytes.first()?;
    let (kid, at) = decode_compact(config >> 4, bytes, 1)?;
    let (ctr, end) = decode_compact(config & 0x0f, bytes, at)?;
    Some(Header { kid, ctr, len: end })
}

fn decode_compact(code: u8, bytes: &[u8], at: usize) -> Option<(u64, usize)> {
    if code < 8 {
        return Some((u64::from(code), at));
    }
    let len = usize::from(code - 7);
    let field = bytes.get(at..at + len)?;
    if field[0] == 0 {
        return None;
    }
    let v = field.iter().fold(0u64, |v, b| (v << 8) | u64::from(*b));
    (v >= 8).then_some((v, at + len))
}

/// Why a received frame was dropped (the worker's `dropStats`). Counted,
/// never thrown; no other format, epoch or plaintext is tried.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Drop {
    /// No committed epoch is installed, or the authority is dead.
    NotEnabled,
    TooShort,
    TooLong,
    BadHeader,
    /// The KID's epoch is not one of the retained epochs.
    UnknownEpoch,
    /// The KID names this client or a leaf outside that epoch's roster.
    UnknownLeaf,
    AuthFailed,
    Replayed,
    /// Older than the replay window.
    TooOld,
    ReplayTableFull,
}

/// A received frame whose size and header passed, not yet authenticated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parsed {
    pub header: Header,
    pub shape: Shape,
}

/// Checks a wire frame's size and header for `shape` (the worker's decode
/// bounds), before any key is looked up.
pub fn parse(wire: &[u8], shape: Shape) -> std::result::Result<Parsed, Drop> {
    if wire.len() < shape.prefix + 1 + GCM_TAG_LEN {
        return Err(Drop::TooShort);
    }
    if wire.len() > MAX_WIRE {
        return Err(Drop::TooLong);
    }
    let header = decode_header(&wire[shape.prefix..]).ok_or(Drop::BadHeader)?;
    // Cloche bounds; with minimal encoding they also cap the header at 12 bytes.
    if header.kid >= MAX_KID || header.ctr >= COUNTER_LIMIT {
        return Err(Drop::BadHeader);
    }
    let plaintext = wire.len() - header.len - GCM_TAG_LEN;
    if plaintext < shape.prefix || plaintext > MAX_FRAME {
        return Err(Drop::BadHeader);
    }
    Ok(Parsed { header, shape })
}

/// Authenticates and decrypts a frame `parse` accepted, with the material for
/// its KID. Returns the encoded frame, clear prefix included.
pub fn open(
    p: &dyn Primitives,
    material: &KeySalt,
    wire: &[u8],
    parsed: Parsed,
) -> std::result::Result<Zeroizing<Vec<u8>>, Drop> {
    let prefix = parsed.shape.prefix;
    let (clear, rest) = wire.split_at(prefix);
    let (header, sealed) = rest.split_at(parsed.header.len);
    let mut aad = header.to_vec();
    aad.extend_from_slice(&parsed.shape.metadata(clear));
    let body = p
        .aes_gcm_open(
            material.key.as_slice(),
            &material.nonce(parsed.header.ctr),
            &aad,
            sealed,
        )
        .map_err(|_| Drop::AuthFailed)?;
    let mut frame = Zeroizing::new(Vec::with_capacity(prefix + body.len()));
    frame.extend_from_slice(clear);
    frame.extend_from_slice(&body);
    Ok(frame)
}

/// Seals one encoded frame as `kid` at counter `ctr`. The caller owns the
/// counter and the key's budget and has already reserved both.
pub fn seal(
    p: &dyn Primitives,
    material: &KeySalt,
    kid: u64,
    ctr: u64,
    shape: Shape,
    frame: &[u8],
) -> Result<Vec<u8>> {
    if kid >= MAX_KID
        || ctr >= COUNTER_LIMIT
        || frame.len() < shape.prefix
        || frame.len() > MAX_FRAME
    {
        return Err(Error::InvalidInput);
    }
    let (clear, payload) = frame.split_at(shape.prefix);
    let header = encode_header(kid, ctr);
    let mut aad = header.clone();
    aad.extend_from_slice(&shape.metadata(clear));
    let sealed = p.aes_gcm_seal(material.key.as_slice(), &material.nonce(ctr), &aad, payload)?;
    let mut wire = Vec::with_capacity(clear.len() + header.len() + sealed.len());
    wire.extend_from_slice(clear);
    wire.extend_from_slice(&header);
    wire.extend_from_slice(&sealed);
    Ok(wire)
}

/// The AES-GCM blocks one frame charges against its key's budget, the length
/// block included: `ceil(aad/16) + ceil(payload/16) + 1`.
pub fn blocks_for(payload_len: usize, aad_len: usize) -> u64 {
    (aad_len.div_ceil(16) + payload_len.div_ceil(16) + 1) as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    // Copied from the Cloche repo's docs/evidence/sframe (bf2d39c5): RFC 9605 Appendix C
    // values, and frames recorded from a real OpenMLS group through the web's own code.
    const RFC: &str = include_str!("../tests/vectors/sframe/rfc9605-vectors.json");
    const REAL: &str = include_str!("../tests/vectors/sframe/sframe-real-group.json");

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    fn s<'a>(v: &'a Value, k: &str) -> &'a str {
        v[k].as_str().unwrap()
    }

    fn u(v: &Value, k: &str) -> u64 {
        match &v[k] {
            Value::Number(n) => n.as_u64().unwrap(),
            Value::String(t) => match t.strip_prefix("0x") {
                Some(h) => u64::from_str_radix(h, 16).unwrap(),
                None => t.parse().unwrap(),
            },
            other => panic!("not an integer: {other}"),
        }
    }

    fn shape(codec: u64, prefix: u64) -> Shape {
        match (codec, prefix) {
            (1, 1) => Shape::OPUS,
            (2, 3) => Shape::VP8_DELTA,
            (2, 10) => Shape::VP8_KEY,
            _ => panic!("unknown shape"),
        }
    }

    #[test]
    fn appendix_c1_headers_round_trip() {
        let rfc: Value = serde_json::from_str(RFC).unwrap();
        let rows = rfc["appendix_c_1"].as_array().unwrap();
        assert_eq!(rows.len(), 289);
        for row in rows {
            let (kid, ctr, want) = (u(row, "kid"), u(row, "ctr"), hex(s(row, "header")));
            assert_eq!(encode_header(kid, ctr), want, "kid {kid:#x} ctr {ctr:#x}");
            let h = decode_header(&want).unwrap();
            assert_eq!((h.kid, h.ctr, h.len), (kid, ctr, want.len()));
        }
    }

    #[test]
    fn appendix_c3_suite_0x0004() {
        let rfc: Value = serde_json::from_str(RFC).unwrap();
        let v = &rfc["appendix_c_3_suite_0x0004"];
        let (kid, ctr) = (u(v, "kid"), u(v, "ctr"));
        assert_eq!(info(KEY_LABEL, kid), hex(s(v, "sframe_key_label")));
        assert_eq!(info(SALT_LABEL, kid), hex(s(v, "sframe_salt_label")));
        let header = encode_header(kid, ctr);
        let mut aad = header.clone();
        aad.extend_from_slice(&hex(s(v, "metadata")));
        assert_eq!(aad, hex(s(v, "aad")));
        for p in cloche_primitives::all_backends() {
            let m = KeySalt::derive(p, &hex(s(v, "base_key")), kid).unwrap();
            assert_eq!(m.parts().0, hex(s(v, "sframe_key")), "{}", p.name());
            assert_eq!(m.parts().1, hex(s(v, "sframe_salt")), "{}", p.name());
            assert_eq!(m.nonce(ctr).to_vec(), hex(s(v, "nonce")), "{}", p.name());
            let sealed = p
                .aes_gcm_seal(m.parts().0, &m.nonce(ctr), &aad, &hex(s(v, "pt")))
                .unwrap();
            let mut ct = header.clone();
            ct.extend_from_slice(&sealed);
            assert_eq!(ct, hex(s(v, "ct")), "{}", p.name());
        }
    }

    #[test]
    fn cloche_kids_are_s16_e8() {
        let rfc: Value = serde_json::from_str(RFC).unwrap();
        let v = &rfc["cloche_kid_s16_e8"];
        let kid = compose_kid(u(v, "serial") as u32, u(v, "leaf") as u32, u(v, "epoch")).unwrap();
        assert_eq!(kid, u(v, "expected_kid_decimal"));
        assert_eq!(
            kid_parts(kid),
            KidParts {
                serial: 1,
                leaf: 3,
                epoch_selector: 4
            }
        );
        assert_eq!(compose_kid(0, u(v, "first_refused_leaf") as u32, 0), None);
        assert_eq!(
            compose_kid(u32::MAX, LEAF_LIMIT - 1, u64::MAX),
            Some(MAX_KID - 1)
        );
    }

    #[test]
    fn real_group_keys_and_frames_match_the_web() {
        let real: Value = serde_json::from_str(REAL).unwrap();
        let base_key = hex(s(&real, "base_key_hex"));
        let epoch = u(&real, "epoch_decimal");
        for p in cloche_primitives::all_backends() {
            for k in real["kid_vectors"].as_array().unwrap() {
                let kid =
                    compose_kid(u(k, "worker_serial") as u32, u(k, "leaf") as u32, epoch).unwrap();
                assert_eq!(kid, u(k, "kid_decimal"), "{}", s(k, "name"));
                let m = KeySalt::derive(p, &base_key, kid).unwrap();
                assert_eq!(m.parts().0, hex(s(k, "sframe_key_hex")), "{}", s(k, "name"));
                assert_eq!(
                    m.parts().1,
                    hex(s(k, "sframe_salt_hex")),
                    "{}",
                    s(k, "name")
                );
            }
            for f in real["frames"].as_array().unwrap() {
                let name = s(f, "name");
                let sh = shape(u(f, "codec"), u(f, "prefix_length"));
                let (kid, ctr) = (u(f, "kid_decimal"), u(f, "ctr_decimal"));
                let m = KeySalt::derive(p, &base_key, kid).unwrap();
                let frame = hex(s(f, "plaintext_hex"));
                let wire = hex(s(f, "wire_hex"));
                assert_eq!(encode_header(kid, ctr), hex(s(f, "header_hex")), "{name}");
                assert_eq!(
                    sh.metadata(&frame[..sh.prefix]),
                    hex(s(f, "metadata_hex")),
                    "{name}"
                );
                assert_eq!(m.nonce(ctr).to_vec(), hex(s(f, "nonce_hex")), "{name}");
                assert_eq!(seal(p, &m, kid, ctr, sh, &frame).unwrap(), wire, "{name}");

                let parsed = parse(&wire, sh).unwrap();
                assert_eq!((parsed.header.kid, parsed.header.ctr), (kid, ctr), "{name}");
                assert_eq!(*open(p, &m, &wire, parsed).unwrap(), frame, "{name}");

                // Any flipped bit, in the clear prefix, header or body, fails to open.
                for i in [0, sh.prefix, wire.len() - 1] {
                    let mut bad = wire.clone();
                    bad[i] ^= 1;
                    let opened = parse(&bad, sh).and_then(|q| open(p, &m, &bad, q));
                    assert!(opened.is_err(), "{name} byte {i}");
                }
                // The same bytes under the other codec's metadata do not open.
                if sh == Shape::VP8_DELTA {
                    let other = Shape {
                        codec: Codec::Opus,
                        prefix: 3,
                    };
                    let q = parse(&wire, other).unwrap();
                    assert_eq!(open(p, &m, &wire, q), Err(Drop::AuthFailed));
                }
            }
        }
    }

    #[test]
    fn headers_must_be_minimal_and_within_cloche_bounds() {
        // KID 5 as one explicit byte, and a leading zero: both non-minimal.
        assert_eq!(decode_header(&[0x80, 0x05]), None);
        assert_eq!(decode_header(&[0x90, 0x00, 0x10]), None);
        assert_eq!(decode_header(&[0x08]), None, "truncated CTR");
        assert_eq!(decode_header(&[]), None);

        let tail = [0u8; 16];
        let wire = |header: &[u8]| [&[0u8][..], header, &tail].concat();
        // KID 2^56 and CTR 2^32 are valid RFC headers but outside Cloche's.
        let big_kid = encode_header(MAX_KID, 0);
        let big_ctr = encode_header(0, COUNTER_LIMIT);
        assert_eq!(parse(&wire(&big_kid), Shape::OPUS), Err(Drop::BadHeader));
        assert_eq!(parse(&wire(&big_ctr), Shape::OPUS), Err(Drop::BadHeader));
        assert!(parse(
            &wire(&encode_header(MAX_KID - 1, COUNTER_LIMIT - 1)),
            Shape::OPUS
        )
        .is_ok());
    }

    #[test]
    fn sizes_are_bounded_on_both_sides() {
        let p = cloche_primitives::all_backends()[0];
        let m = KeySalt::derive(p, &[7u8; 16], 1).unwrap();
        assert_eq!(parse(&[0u8; 17], Shape::OPUS), Err(Drop::TooShort));
        assert_eq!(
            parse(&vec![0u8; MAX_WIRE + 1], Shape::OPUS),
            Err(Drop::TooLong)
        );
        // The shortest accepted wire: the prefix, a one-byte header, an empty payload and the tag.
        assert_eq!(
            parse(&[0u8; 3 + 1 + 16], Shape::VP8_DELTA).map(|_| ()),
            Ok(())
        );
        assert!(
            seal(p, &m, 1, 0, Shape::VP8_KEY, &[0u8; 9]).is_err(),
            "shorter than its prefix"
        );
        assert!(seal(p, &m, 1, 0, Shape::OPUS, &vec![0u8; MAX_FRAME + 1]).is_err());
        assert!(seal(p, &m, MAX_KID, 0, Shape::OPUS, &[0u8; 2]).is_err());
        assert!(seal(p, &m, 1, COUNTER_LIMIT, Shape::OPUS, &[0u8; 2]).is_err());
        assert!(KeySalt::derive(p, &[0u8; 15], 1).is_err());
        // A prefix-only frame seals and opens.
        let w = seal(p, &m, 1, 9, Shape::OPUS, &[0xfc]).unwrap();
        assert_eq!(
            *open(p, &m, &w, parse(&w, Shape::OPUS).unwrap()).unwrap(),
            vec![0xfc]
        );
    }

    #[test]
    fn blocks_charge_the_length_block() {
        assert_eq!(blocks_for(0, 0), 1);
        assert_eq!(blocks_for(1, 3), 3);
        assert_eq!(blocks_for(32, 16), 4);
    }

    #[test]
    fn material_never_prints() {
        let p = cloche_primitives::all_backends()[0];
        let m = KeySalt::derive(p, &[7u8; 16], 1).unwrap();
        assert_eq!(format!("{m:?}"), "KeySalt(..)");
    }
}
