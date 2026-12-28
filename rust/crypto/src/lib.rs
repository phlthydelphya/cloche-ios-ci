//! Cloche's crypto boundary.
//!
//! Every primitive runs inside Windows CNG (`bcrypt.dll`), Microsoft's
//! FIPS 140-3 validated module. This crate only marshals bytes and handles;
//! it never computes crypto itself. The one exception is ASN.1 DER framing of
//! ECDSA signatures, which is encoding, not crypto.
//!
//! Spike scope (Phase 0): SHA-256, HMAC-SHA256, HKDF-SHA256, AES-GCM,
//! P-256 ECDH and ECDSA, DRBG, and a FIPS-mode probe.
#![cfg(windows)]

mod cng;
mod der;
mod ec;
mod error;
mod frame;
mod sym;

pub use ec::{
    p256_ecdh, p256_generate, p256_public_from_private, p256_sign, p256_verify, EcUsage,
    P256KeyPair, P256_PUBLIC_LEN, P256_SCALAR_LEN,
};
pub use error::{Error, Result};
pub use frame::{frame_open, FrameSealer, FRAME_NONCE_LEN, FRAME_OVERHEAD, MAX_FRAMES_PER_KEY};
pub use sym::{
    aes_gcm_open, aes_gcm_seal, hkdf_expand, hkdf_extract, hmac_sha256, sha256, AES_GCM_NONCE_LEN,
    AES_GCM_TAG_LEN, SHA256_LEN,
};

/// True when Windows runs CNG in FIPS-approved mode
/// (policy `System cryptography: Use FIPS compliant algorithms`).
pub fn fips_mode_enabled() -> Result<bool> {
    cng::fips_mode_enabled()
}

/// Fills `buf` from the system-preferred DRBG (CTR_DRBG inside CNG).
pub fn random(buf: &mut [u8]) -> Result<()> {
    cng::random(buf)
}
