//! The engine's crypto port.
//!
//! The engine never names a crypto library. It asks [`Primitives`] for SHA-256,
//! HMAC-SHA256, HKDF-SHA256, AES-GCM and randomness, and the build decides who
//! answers:
//!
//! | feature      | backend                         | builds                          |
//! |--------------|---------------------------------|---------------------------------|
//! | `rustcrypto` | RustCrypto (as the web client)  | standard: Windows, Ubuntu, macOS |
//! | `cng`        | Windows CNG (CMVP #5410 family) | FIPS: Windows                   |
//!
//! Rules every backend keeps: secrets it returns are zeroized on drop, errors
//! carry no secret or input bytes, and authentication failures are one variant
//! that says nothing about why.
#![forbid(unsafe_code)]

use std::fmt;

use zeroize::Zeroizing;

#[cfg(feature = "rustcrypto")]
mod rustcrypto;

#[cfg(all(feature = "cng", windows))]
mod cng;

pub const SHA256_LEN: usize = 32;
pub const GCM_NONCE_LEN: usize = 12;
pub const GCM_TAG_LEN: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The backend failed. Nothing about the inputs is reported.
    Backend,
    /// A key or length outside what the operation accepts.
    InvalidInput,
    /// AEAD tag mismatch, or a MAC that does not verify.
    AuthFailed,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Error::Backend => "the crypto backend failed",
            Error::InvalidInput => "invalid crypto input",
            Error::AuthFailed => "authentication failed",
        })
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// What the engine needs from a crypto library. Object safe: the engine holds `&dyn Primitives`.
pub trait Primitives: Send + Sync {
    /// Short name for diagnostics, e.g. "rustcrypto" or "cng".
    fn name(&self) -> &'static str;

    /// True when operations run inside a validated module in its approved mode.
    fn validated(&self) -> bool;

    fn sha256(&self, data: &[u8]) -> Result<[u8; SHA256_LEN]>;

    fn hmac_sha256(&self, key: &[u8], data: &[u8]) -> Result<[u8; SHA256_LEN]>;

    /// RFC 5869 HKDF-SHA256 (extract then expand) into `out`.
    fn hkdf_sha256(&self, salt: &[u8], ikm: &[u8], info: &[u8], out: &mut [u8]) -> Result<()>;

    /// AES-GCM (128 or 256-bit key) with a 96-bit nonce. Returns `ciphertext || tag`.
    fn aes_gcm_seal(
        &self,
        key: &[u8],
        nonce: &[u8; GCM_NONCE_LEN],
        aad: &[u8],
        plaintext: &[u8],
    ) -> Result<Vec<u8>>;

    /// Opens `ciphertext || tag`. Any failure is [`Error::AuthFailed`].
    fn aes_gcm_open(
        &self,
        key: &[u8],
        nonce: &[u8; GCM_NONCE_LEN],
        aad: &[u8],
        sealed: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>>;

    /// Fills `buf` from the operating system's CSPRNG (or the module's DRBG).
    fn random(&self, buf: &mut [u8]) -> Result<()>;
}

/// Compares two byte strings in time that depends only on their lengths
/// (lengths here are public: digests and tags of fixed width).
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    use subtle::ConstantTimeEq;
    a.len() == b.len() && bool::from(a.ct_eq(b))
}

/// Start-up self-check of a backend: known answers for SHA-256 (FIPS 180-2 "abc")
/// and AES-128-GCM (GCM spec test case 2). On `Err`, which names the failed
/// answer, the app must not start.
pub fn self_check(p: &dyn Primitives) -> core::result::Result<(), &'static str> {
    const SHA_ABC: [u8; 32] = [
        0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae, 0x22,
        0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61, 0xf2, 0x00,
        0x15, 0xad,
    ];
    const GCM_CT_TAG: [u8; 32] = [
        0x03, 0x88, 0xda, 0xce, 0x60, 0xb6, 0xa3, 0x92, 0xf3, 0x28, 0xc2, 0xb9, 0x71, 0xb2, 0xfe,
        0x78, 0xab, 0x6e, 0x47, 0xd4, 0x2c, 0xec, 0x13, 0xbd, 0xf5, 0x3a, 0x67, 0xb2, 0x12, 0x57,
        0xbd, 0xdf,
    ];
    if p.sha256(b"abc").map_err(|_| "SHA-256 unavailable")? != SHA_ABC {
        return Err("SHA-256 answer");
    }
    let sealed = p
        .aes_gcm_seal(&[0u8; 16], &[0u8; 12], &[], &[0u8; 16])
        .map_err(|_| "AES-GCM unavailable")?;
    if sealed.as_slice() != GCM_CT_TAG {
        return Err("AES-GCM answer");
    }
    Ok(())
}

/// The backend this build ships with. The FIPS build (`cng`) wins when both are on.
pub fn backend() -> &'static dyn Primitives {
    #[cfg(all(feature = "cng", windows))]
    let chosen: &'static dyn Primitives = &cng::Cng;
    #[cfg(all(feature = "rustcrypto", not(all(feature = "cng", windows))))]
    let chosen: &'static dyn Primitives = &rustcrypto::RustCrypto;
    #[cfg(not(any(feature = "rustcrypto", all(feature = "cng", windows))))]
    compile_error!(
        "enable a crypto backend: feature `rustcrypto` (standard) or `cng` (FIPS, Windows)"
    );
    chosen
}

/// Every backend this build carries, for cross-checking in tests.
pub fn all_backends() -> Vec<&'static dyn Primitives> {
    [
        #[cfg(feature = "rustcrypto")]
        Some(&rustcrypto::RustCrypto as &'static dyn Primitives),
        #[cfg(all(feature = "cng", windows))]
        Some(&cng::Cng as &'static dyn Primitives),
        None,
    ]
    .into_iter()
    .flatten()
    .collect()
}
