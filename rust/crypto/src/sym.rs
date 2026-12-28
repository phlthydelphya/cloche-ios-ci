//! Hash, HMAC, HKDF, AES-GCM.

use std::ffi::c_void;
use std::ptr::null_mut;

use windows_sys::Win32::Security::Cryptography::*;
use zeroize::Zeroizing;

use crate::cng::{self, check, len32, Key, STATUS_AUTH_TAG_MISMATCH};
use crate::error::{Error, Result};

pub const SHA256_LEN: usize = 32;
pub const AES_GCM_NONCE_LEN: usize = 12;
pub const AES_GCM_TAG_LEN: usize = 16;

/// `KDF_HKDF_INFO` buffer type (bcrypt.h).
const KDF_HKDF_INFO_TYPE: u32 = 20;

pub fn sha256(data: &[u8]) -> Result<[u8; SHA256_LEN]> {
    let mut out = [0u8; SHA256_LEN];
    cng::hash(BCRYPT_SHA256_ALG_HANDLE, &[], data, &mut out)?;
    Ok(out)
}

/// HMAC-SHA256. An empty key is the same as 32 zero bytes (HMAC pads keys
/// with zeros), and CNG wants a non-empty key, so we pass that.
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> Result<Zeroizing<[u8; SHA256_LEN]>> {
    let zero = [0u8; SHA256_LEN];
    let key = if key.is_empty() { &zero[..] } else { key };
    let mut out = Zeroizing::new([0u8; SHA256_LEN]);
    cng::hash(BCRYPT_HMAC_SHA256_ALG_HANDLE, key, data, &mut out[..])?;
    Ok(out)
}

/// HKDF-Extract (RFC 5869) = HMAC-SHA256(salt, ikm). CNG's HKDF object does
/// not hand back the PRK, and MLS needs it, so extract uses CNG's HMAC.
/// VERIFY with the lab: HKDF split across CNG's HMAC and HKDF services.
pub fn hkdf_extract(salt: &[u8], ikm: &[u8]) -> Result<Zeroizing<[u8; SHA256_LEN]>> {
    hmac_sha256(salt, ikm)
}

/// HKDF-Expand (RFC 5869) with SHA-256, run by CNG's HKDF service.
pub fn hkdf_expand(prk: &[u8], info: &[u8], len: usize) -> Result<Zeroizing<Vec<u8>>> {
    if len == 0 || len > 255 * SHA256_LEN {
        return Err(Error::InvalidInput("HKDF output length"));
    }
    if prk.len() < SHA256_LEN {
        return Err(Error::InvalidInput("PRK shorter than hash length"));
    }

    let key = cng::symmetric_key(BCRYPT_HKDF_ALG_HANDLE, prk)?;
    cng::set_property(&key, "HkdfHashAlgorithm", &cng::wide_bytes("SHA256"))?;
    cng::set_property(&key, "HkdfPrkAndFinalize", &[])?;

    let mut buf = BCryptBuffer {
        cbBuffer: len32(info)?,
        BufferType: KDF_HKDF_INFO_TYPE,
        pvBuffer: info.as_ptr() as *mut c_void,
    };
    let desc = BCryptBufferDesc {
        ulVersion: BCRYPTBUFFER_VERSION,
        cBuffers: u32::from(!info.is_empty()),
        pBuffers: &mut buf,
    };

    let mut out = Zeroizing::new(vec![0u8; len]);
    let mut got = 0u32;
    check("BCryptKeyDerivation", unsafe {
        BCryptKeyDerivation(key.0, &desc, out.as_mut_ptr(), len as u32, &mut got, 0)
    })?;
    if got as usize != len {
        return Err(Error::Cng {
            op: "BCryptKeyDerivation length",
            status: -1,
        });
    }
    Ok(out)
}

pub(crate) fn gcm_key(key: &[u8]) -> Result<Key> {
    if !matches!(key.len(), 16 | 32) {
        return Err(Error::InvalidInput("AES key must be 16 or 32 bytes"));
    }
    cng::symmetric_key(BCRYPT_AES_GCM_ALG_HANDLE, key)
}

fn mode_info(
    nonce: &[u8; AES_GCM_NONCE_LEN],
    aad: &[u8],
    tag: *mut u8,
) -> Result<BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO> {
    // SAFETY: plain C struct; all-zero is its documented initial state.
    let mut info: BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO>() as u32;
    info.dwInfoVersion = BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION;
    info.pbNonce = nonce.as_ptr() as *mut u8;
    info.cbNonce = AES_GCM_NONCE_LEN as u32;
    info.pbAuthData = cng::opt_ptr(aad) as *mut u8;
    info.cbAuthData = len32(aad)?;
    info.pbTag = tag;
    info.cbTag = AES_GCM_TAG_LEN as u32;
    Ok(info)
}

/// AES-GCM encrypt. Returns `ciphertext || tag`.
///
/// The nonce comes from the caller. See ROADMAP D3: FIPS 140-3 IG C.H limits
/// where a GCM IV may be built.
pub fn aes_gcm_seal(
    key: &[u8],
    nonce: &[u8; AES_GCM_NONCE_LEN],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>> {
    gcm_seal_with(&gcm_key(key)?, nonce, aad, plaintext)
}

/// Seal with a key handle the caller keeps (hot path: media frames).
pub(crate) fn gcm_seal_with(
    key: &Key,
    nonce: &[u8; AES_GCM_NONCE_LEN],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>> {
    let mut out = vec![0u8; plaintext.len() + AES_GCM_TAG_LEN];
    let (ct, tag) = out.split_at_mut(plaintext.len());
    let info = mode_info(nonce, aad, tag.as_mut_ptr())?;
    let mut got = 0u32;
    check("BCryptEncrypt", unsafe {
        BCryptEncrypt(
            key.0,
            cng::opt_ptr(plaintext),
            len32(plaintext)?,
            &info as *const _ as *const c_void,
            null_mut(),
            0,
            if ct.is_empty() {
                null_mut()
            } else {
                ct.as_mut_ptr()
            },
            len32(ct)?,
            &mut got,
            0,
        )
    })?;
    Ok(out)
}

/// AES-GCM decrypt of `ciphertext || tag`. `Error::AuthFailed` on a bad tag.
pub fn aes_gcm_open(
    key: &[u8],
    nonce: &[u8; AES_GCM_NONCE_LEN],
    aad: &[u8],
    sealed: &[u8],
) -> Result<Zeroizing<Vec<u8>>> {
    gcm_open_with(&gcm_key(key)?, nonce, aad, sealed)
}

pub(crate) fn gcm_open_with(
    key: &Key,
    nonce: &[u8; AES_GCM_NONCE_LEN],
    aad: &[u8],
    sealed: &[u8],
) -> Result<Zeroizing<Vec<u8>>> {
    let ct_len = sealed
        .len()
        .checked_sub(AES_GCM_TAG_LEN)
        .ok_or(Error::InvalidInput("ciphertext shorter than tag"))?;
    let (ct, tag) = sealed.split_at(ct_len);
    let info = mode_info(nonce, aad, tag.as_ptr() as *mut u8)?;
    let mut out = Zeroizing::new(vec![0u8; ct_len]);
    let mut got = 0u32;
    let status = unsafe {
        BCryptDecrypt(
            key.0,
            cng::opt_ptr(ct),
            len32(ct)?,
            &info as *const _ as *const c_void,
            null_mut(),
            0,
            if out.is_empty() {
                null_mut()
            } else {
                out.as_mut_ptr()
            },
            len32(&out)?,
            &mut got,
            0,
        )
    };
    if status == STATUS_AUTH_TAG_MISMATCH {
        return Err(Error::AuthFailed);
    }
    check("BCryptDecrypt", status)?;
    Ok(out)
}
