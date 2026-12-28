//! Thin, safe wrappers over the bcrypt.dll calls we use.

use std::ptr::{null, null_mut};

use windows_sys::Win32::Security::Cryptography::*;

use crate::error::{Error, Result};

pub(crate) const STATUS_AUTH_TAG_MISMATCH: i32 = 0xC000_A002_u32 as i32;
pub(crate) const STATUS_INVALID_SIGNATURE: i32 = 0xC000_A000_u32 as i32;

pub(crate) fn check(op: &'static str, status: i32) -> Result<()> {
    if status >= 0 {
        Ok(())
    } else {
        Err(Error::Cng { op, status })
    }
}

pub(crate) fn len32(b: &[u8]) -> Result<u32> {
    u32::try_from(b.len()).map_err(|_| Error::InvalidInput("buffer over 4 GiB"))
}

/// NUL-terminated UTF-16 for CNG string parameters.
pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Pointer CNG accepts for an optional input: null when empty.
pub(crate) fn opt_ptr(b: &[u8]) -> *const u8 {
    if b.is_empty() {
        null()
    } else {
        b.as_ptr()
    }
}

pub(crate) fn fips_mode_enabled() -> Result<bool> {
    let mut on: u8 = 0;
    check("BCryptGetFipsAlgorithmMode", unsafe {
        BCryptGetFipsAlgorithmMode(&mut on)
    })?;
    Ok(on != 0)
}

pub(crate) fn random(buf: &mut [u8]) -> Result<()> {
    if buf.is_empty() {
        return Ok(());
    }
    check("BCryptGenRandom", unsafe {
        BCryptGenRandom(
            null_mut(),
            buf.as_mut_ptr(),
            len32(buf)?,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    })
}

/// One-shot hash or HMAC through a CNG pseudo-handle.
pub(crate) fn hash(
    alg: BCRYPT_ALG_HANDLE,
    secret: &[u8],
    data: &[u8],
    out: &mut [u8],
) -> Result<()> {
    check("BCryptHash", unsafe {
        BCryptHash(
            alg,
            opt_ptr(secret),
            len32(secret)?,
            opt_ptr(data),
            len32(data)?,
            out.as_mut_ptr(),
            len32(out)?,
        )
    })
}

/// Owned CNG key handle.
pub(crate) struct Key(pub(crate) BCRYPT_KEY_HANDLE);

impl Drop for Key {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { BCryptDestroyKey(self.0) };
        }
    }
}

/// Owned CNG secret-agreement handle.
pub(crate) struct Secret(pub(crate) BCRYPT_SECRET_HANDLE);

impl Drop for Secret {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { BCryptDestroySecret(self.0) };
        }
    }
}

pub(crate) fn symmetric_key(alg: BCRYPT_ALG_HANDLE, secret: &[u8]) -> Result<Key> {
    let mut h: BCRYPT_KEY_HANDLE = null_mut();
    check("BCryptGenerateSymmetricKey", unsafe {
        BCryptGenerateSymmetricKey(
            alg,
            &mut h,
            null_mut(),
            0,
            secret.as_ptr(),
            len32(secret)?,
            0,
        )
    })?;
    Ok(Key(h))
}

pub(crate) fn set_property(key: &Key, name: &str, value: &[u8]) -> Result<()> {
    let name = wide(name);
    check("BCryptSetProperty", unsafe {
        BCryptSetProperty(key.0, name.as_ptr(), opt_ptr(value), len32(value)?, 0)
    })
}

/// A CNG string property value: UTF-16 with NUL, as bytes.
pub(crate) fn wide_bytes(s: &str) -> Vec<u8> {
    wide(s).iter().flat_map(|c| c.to_le_bytes()).collect()
}
