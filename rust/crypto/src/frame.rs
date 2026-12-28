//! Media-frame AEAD with a random per-frame nonce (ROADMAP D3).
//!
//! FROZEN: do not wire this into any media path until lab question Q2 is
//! answered (docs/FIPS-DECISION-PACKAGE.md, section 4).
//!
//! Each frame gets a fresh 96-bit nonce from CNG's approved DRBG, the
//! "IV generated entirely at random" case in FIPS 140-3 IG C.H. The nonce
//! travels with the frame, so no counter or salt is built outside the module.
//!
//! Sealed layout: `ciphertext || tag (16) || nonce (12)`.
//! The caller puts any clear header (codec prefix, key id, epoch) in `aad`.
//!
//! SP 800-38D §8.3 caps random-IV use at 2^32 encryptions per key; the
//! sealer refuses past that and the caller must rekey. (Cloche rekeys on every
//! epoch, far below this.)

use zeroize::Zeroizing;

use crate::cng::{self, Key};
use crate::error::{Error, Result};
use crate::sym::{gcm_key, gcm_open_with, gcm_seal_with, AES_GCM_NONCE_LEN, AES_GCM_TAG_LEN};

pub const FRAME_NONCE_LEN: usize = AES_GCM_NONCE_LEN;
pub const FRAME_OVERHEAD: usize = AES_GCM_TAG_LEN + FRAME_NONCE_LEN;
pub const MAX_FRAMES_PER_KEY: u64 = 1 << 32;

/// Encrypts frames under one key. One sealer per sending key; not shared
/// across threads (the counter is the FIPS usage limit, not the nonce).
pub struct FrameSealer {
    key: Key,
    used: u64,
}

impl FrameSealer {
    /// `key` is 16 (AES-128) or 32 (AES-256) bytes.
    pub fn new(key: &[u8]) -> Result<Self> {
        Ok(Self {
            key: gcm_key(key)?,
            used: 0,
        })
    }

    /// Frames this key may still seal.
    pub fn remaining(&self) -> u64 {
        MAX_FRAMES_PER_KEY - self.used
    }

    pub fn seal(&mut self, aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>> {
        if self.used >= MAX_FRAMES_PER_KEY {
            return Err(Error::KeyExhausted);
        }
        let mut nonce = [0u8; FRAME_NONCE_LEN];
        cng::random(&mut nonce)?;
        let mut out = gcm_seal_with(&self.key, &nonce, aad, plaintext)?;
        out.extend_from_slice(&nonce);
        self.used += 1;
        Ok(out)
    }

    #[cfg(test)]
    fn set_used(&mut self, used: u64) {
        self.used = used;
    }
}

/// Opens a frame from [`FrameSealer::seal`]. `Error::AuthFailed` on any
/// tampering, wrong key, or wrong `aad`; callers must drop the frame.
pub fn frame_open(key: &[u8], aad: &[u8], frame: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    let split = frame
        .len()
        .checked_sub(FRAME_NONCE_LEN)
        .filter(|&n| n >= AES_GCM_TAG_LEN)
        .ok_or(Error::InvalidInput("frame shorter than tag and nonce"))?;
    let (sealed, nonce) = frame.split_at(split);
    let nonce: &[u8; FRAME_NONCE_LEN] = nonce.try_into().expect("split at nonce length");
    gcm_open_with(&gcm_key(key)?, nonce, aad, sealed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; 16] = [0x42; 16];

    #[test]
    fn round_trip_and_layout() {
        let mut s = FrameSealer::new(&KEY).unwrap();
        let f = s.seal(b"hdr", b"video frame").unwrap();
        assert_eq!(f.len(), b"video frame".len() + FRAME_OVERHEAD);
        assert_eq!(
            frame_open(&KEY, b"hdr", &f).unwrap().to_vec(),
            b"video frame"
        );
        assert_eq!(s.remaining(), MAX_FRAMES_PER_KEY - 1);
    }

    #[test]
    fn same_plaintext_gives_new_nonce_each_time() {
        let mut s = FrameSealer::new(&KEY).unwrap();
        let a = s.seal(b"", b"same").unwrap();
        let b = s.seal(b"", b"same").unwrap();
        assert_ne!(
            a[a.len() - FRAME_NONCE_LEN..],
            b[b.len() - FRAME_NONCE_LEN..]
        );
        assert_ne!(a, b);
    }

    #[test]
    fn empty_payload_works() {
        let mut s = FrameSealer::new(&KEY).unwrap();
        let f = s.seal(b"hdr", b"").unwrap();
        assert_eq!(f.len(), FRAME_OVERHEAD);
        assert!(frame_open(&KEY, b"hdr", &f).unwrap().is_empty());
    }

    #[test]
    fn any_change_fails_closed() {
        let mut s = FrameSealer::new(&KEY).unwrap();
        let f = s.seal(b"hdr", b"payload").unwrap();
        for i in 0..f.len() {
            let mut bad = f.clone();
            bad[i] ^= 0x01;
            assert_eq!(
                frame_open(&KEY, b"hdr", &bad).unwrap_err(),
                Error::AuthFailed,
                "byte {i}"
            );
        }
        assert_eq!(frame_open(&KEY, b"HDR", &f).unwrap_err(), Error::AuthFailed);
        assert_eq!(
            frame_open(&[0x43; 16], b"hdr", &f).unwrap_err(),
            Error::AuthFailed
        );
        assert!(matches!(
            frame_open(&KEY, b"hdr", &f[..FRAME_OVERHEAD - 1]),
            Err(Error::InvalidInput(_))
        ));
    }

    #[test]
    fn refuses_after_limit() {
        let mut s = FrameSealer::new(&KEY).unwrap();
        s.set_used(MAX_FRAMES_PER_KEY - 1);
        assert!(s.seal(b"", b"last").is_ok());
        assert_eq!(s.remaining(), 0);
        assert_eq!(
            s.seal(b"", b"one too many").unwrap_err(),
            Error::KeyExhausted
        );
    }

    #[test]
    fn aes256_key_works() {
        let k = [7u8; 32];
        let mut s = FrameSealer::new(&k).unwrap();
        let f = s.seal(b"a", b"b").unwrap();
        assert_eq!(frame_open(&k, b"a", &f).unwrap().to_vec(), b"b");
        assert!(FrameSealer::new(&[0u8; 24]).is_err());
    }
}
