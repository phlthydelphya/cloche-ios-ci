//! NIST P-256 ECDH and ECDSA (SHA-256) through CNG.
//!
//! Keys cross this API as bytes: private = 32-byte big-endian scalar,
//! public = 65-byte uncompressed SEC1 point (0x04 || X || Y).

use std::ptr::null_mut;

use windows_sys::Win32::Security::Cryptography::*;
use zeroize::Zeroizing;

use crate::cng::{self, check, len32, Key, Secret, STATUS_INVALID_SIGNATURE};
use crate::der;
use crate::error::{Error, Result};
use crate::sym::sha256;

pub const P256_SCALAR_LEN: usize = 32;
pub const P256_PUBLIC_LEN: usize = 65;

const BLOB_HEADER: usize = 8; // BCRYPT_ECCKEY_BLOB { dwMagic, cbKey }
const ECDH_PUBLIC_MAGIC: u32 = 0x314B_4345; // "ECK1"
const ECDH_PRIVATE_MAGIC: u32 = 0x324B_4345; // "ECK2"
const ECDSA_PUBLIC_MAGIC: u32 = 0x3153_4345; // "ECS1"
const ECDSA_PRIVATE_MAGIC: u32 = 0x3253_4345; // "ECS2"

/// CNG binds a key to one algorithm, so callers say what the key is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EcUsage {
    Ecdh,
    Ecdsa,
}

impl EcUsage {
    fn alg(self) -> BCRYPT_ALG_HANDLE {
        match self {
            EcUsage::Ecdh => BCRYPT_ECDH_P256_ALG_HANDLE,
            EcUsage::Ecdsa => BCRYPT_ECDSA_P256_ALG_HANDLE,
        }
    }

    fn magic(self, private: bool) -> u32 {
        match (self, private) {
            (EcUsage::Ecdh, false) => ECDH_PUBLIC_MAGIC,
            (EcUsage::Ecdh, true) => ECDH_PRIVATE_MAGIC,
            (EcUsage::Ecdsa, false) => ECDSA_PUBLIC_MAGIC,
            (EcUsage::Ecdsa, true) => ECDSA_PRIVATE_MAGIC,
        }
    }
}

pub struct P256KeyPair {
    pub private: Zeroizing<[u8; P256_SCALAR_LEN]>,
    pub public: [u8; P256_PUBLIC_LEN],
}

fn header(magic: u32) -> Vec<u8> {
    let mut b = Vec::with_capacity(BLOB_HEADER + 3 * P256_SCALAR_LEN);
    b.extend_from_slice(&magic.to_le_bytes());
    b.extend_from_slice(&(P256_SCALAR_LEN as u32).to_le_bytes());
    b
}

fn import(usage: EcUsage, blob_type: &str, blob: &[u8]) -> Result<Key> {
    let ty = cng::wide(blob_type);
    let mut h: BCRYPT_KEY_HANDLE = null_mut();
    check("BCryptImportKeyPair", unsafe {
        BCryptImportKeyPair(
            usage.alg(),
            null_mut(),
            ty.as_ptr(),
            &mut h,
            blob.as_ptr(),
            len32(blob)?,
            0,
        )
    })?;
    Ok(Key(h))
}

fn import_public(usage: EcUsage, sec1: &[u8]) -> Result<Key> {
    if sec1.len() != P256_PUBLIC_LEN || sec1[0] != 0x04 {
        return Err(Error::InvalidInput(
            "P-256 public key must be 65-byte uncompressed SEC1",
        ));
    }
    let mut blob = header(usage.magic(false));
    blob.extend_from_slice(&sec1[1..]);
    // CNG checks the point is on the curve during import.
    import(usage, "ECCPUBLICBLOB", &blob)
}

/// Imports a bare scalar. X and Y are left zero; CNG computes them.
fn import_private(usage: EcUsage, d: &[u8]) -> Result<Key> {
    if d.len() != P256_SCALAR_LEN {
        return Err(Error::InvalidInput("P-256 private key must be 32 bytes"));
    }
    let mut blob = Zeroizing::new(header(usage.magic(true)));
    blob.extend_from_slice(&[0u8; 2 * P256_SCALAR_LEN]);
    blob.extend_from_slice(d);
    import(usage, "ECCPRIVATEBLOB", &blob)
}

fn export(key: &Key, blob_type: &str, len: usize) -> Result<Zeroizing<Vec<u8>>> {
    let ty = cng::wide(blob_type);
    let mut out = Zeroizing::new(vec![0u8; len]);
    let mut got = 0u32;
    check("BCryptExportKey", unsafe {
        BCryptExportKey(
            key.0,
            null_mut(),
            ty.as_ptr(),
            out.as_mut_ptr(),
            len as u32,
            &mut got,
            0,
        )
    })?;
    if got as usize != len {
        return Err(Error::Cng {
            op: "BCryptExportKey length",
            status: -1,
        });
    }
    Ok(out)
}

fn export_public(key: &Key) -> Result<[u8; P256_PUBLIC_LEN]> {
    let blob = export(key, "ECCPUBLICBLOB", BLOB_HEADER + 2 * P256_SCALAR_LEN)?;
    let mut sec1 = [0u8; P256_PUBLIC_LEN];
    sec1[0] = 0x04;
    sec1[1..].copy_from_slice(&blob[BLOB_HEADER..]);
    Ok(sec1)
}

pub fn p256_generate(usage: EcUsage) -> Result<P256KeyPair> {
    let mut h: BCRYPT_KEY_HANDLE = null_mut();
    check("BCryptGenerateKeyPair", unsafe {
        BCryptGenerateKeyPair(usage.alg(), &mut h, 256, 0)
    })?;
    let key = Key(h);
    check("BCryptFinalizeKeyPair", unsafe {
        BCryptFinalizeKeyPair(key.0, 0)
    })?;

    let blob = export(&key, "ECCPRIVATEBLOB", BLOB_HEADER + 3 * P256_SCALAR_LEN)?;
    let mut private = Zeroizing::new([0u8; P256_SCALAR_LEN]);
    private.copy_from_slice(&blob[BLOB_HEADER + 2 * P256_SCALAR_LEN..]);
    let mut public = [0u8; P256_PUBLIC_LEN];
    public[0] = 0x04;
    public[1..].copy_from_slice(&blob[BLOB_HEADER..BLOB_HEADER + 2 * P256_SCALAR_LEN]);
    Ok(P256KeyPair { private, public })
}

pub fn p256_public_from_private(usage: EcUsage, d: &[u8]) -> Result<[u8; P256_PUBLIC_LEN]> {
    export_public(&import_private(usage, d)?)
}

/// ECDH (SP 800-56A, cofactor 1): returns the shared X coordinate, big-endian.
pub fn p256_ecdh(d: &[u8], peer_public: &[u8]) -> Result<Zeroizing<[u8; P256_SCALAR_LEN]>> {
    let ours = import_private(EcUsage::Ecdh, d)?;
    let theirs = import_public(EcUsage::Ecdh, peer_public)?;

    let mut s: BCRYPT_SECRET_HANDLE = null_mut();
    check("BCryptSecretAgreement", unsafe {
        BCryptSecretAgreement(ours.0, theirs.0, &mut s, 0)
    })?;
    let secret = Secret(s);

    let kdf = cng::wide("TRUNCATE"); // BCRYPT_KDF_RAW_SECRET
    let mut out = Zeroizing::new([0u8; P256_SCALAR_LEN]);
    let mut got = 0u32;
    check("BCryptDeriveKey(RAW_SECRET)", unsafe {
        BCryptDeriveKey(
            secret.0,
            kdf.as_ptr(),
            std::ptr::null(),
            out.as_mut_ptr(),
            P256_SCALAR_LEN as u32,
            &mut got,
            0,
        )
    })?;
    if got as usize != P256_SCALAR_LEN {
        return Err(Error::Cng {
            op: "BCryptDeriveKey length",
            status: -1,
        });
    }
    out.reverse(); // RAW_SECRET comes back little-endian
    Ok(out)
}

/// ECDSA P-256 over SHA-256(msg). Returns a DER signature.
pub fn p256_sign(d: &[u8], msg: &[u8]) -> Result<Vec<u8>> {
    let key = import_private(EcUsage::Ecdsa, d)?;
    let digest = sha256(msg)?;
    let mut raw = [0u8; 2 * P256_SCALAR_LEN];
    let mut got = 0u32;
    check("BCryptSignHash", unsafe {
        BCryptSignHash(
            key.0,
            std::ptr::null(),
            digest.as_ptr(),
            digest.len() as u32,
            raw.as_mut_ptr(),
            raw.len() as u32,
            &mut got,
            0,
        )
    })?;
    if got as usize != raw.len() {
        return Err(Error::Cng {
            op: "BCryptSignHash length",
            status: -1,
        });
    }
    Ok(der::encode(&raw))
}

/// Verifies a DER ECDSA P-256/SHA-256 signature. `Ok(false)` on a bad signature.
pub fn p256_verify(public: &[u8], msg: &[u8], signature_der: &[u8]) -> Result<bool> {
    let key = import_public(EcUsage::Ecdsa, public)?;
    let Ok(raw) = der::decode(signature_der) else {
        return Ok(false);
    };
    let digest = sha256(msg)?;
    let status = unsafe {
        BCryptVerifySignature(
            key.0,
            std::ptr::null(),
            digest.as_ptr(),
            digest.len() as u32,
            raw.as_ptr(),
            raw.len() as u32,
            0,
        )
    };
    if status == STATUS_INVALID_SIGNATURE {
        return Ok(false);
    }
    check("BCryptVerifySignature", status)?;
    Ok(true)
}
