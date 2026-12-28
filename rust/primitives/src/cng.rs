//! FIPS backend on Windows: every operation inside CNG, through cloche-crypto.

use zeroize::Zeroizing;

use crate::{Error, Primitives, Result, GCM_NONCE_LEN, SHA256_LEN};

pub(crate) struct Cng;

fn map(e: cloche_crypto::Error) -> Error {
    match e {
        cloche_crypto::Error::AuthFailed => Error::AuthFailed,
        cloche_crypto::Error::InvalidInput(_) => Error::InvalidInput,
        _ => Error::Backend,
    }
}

impl Primitives for Cng {
    fn name(&self) -> &'static str {
        "cng"
    }

    fn validated(&self) -> bool {
        true
    }

    fn sha256(&self, data: &[u8]) -> Result<[u8; SHA256_LEN]> {
        cloche_crypto::sha256(data).map_err(map)
    }

    fn hmac_sha256(&self, key: &[u8], data: &[u8]) -> Result<[u8; SHA256_LEN]> {
        cloche_crypto::hmac_sha256(key, data)
            .map(|m| *m)
            .map_err(map)
    }

    fn hkdf_sha256(&self, salt: &[u8], ikm: &[u8], info: &[u8], out: &mut [u8]) -> Result<()> {
        let prk = cloche_crypto::hkdf_extract(salt, ikm).map_err(map)?;
        let okm = cloche_crypto::hkdf_expand(&*prk, info, out.len()).map_err(map)?;
        out.copy_from_slice(&okm);
        Ok(())
    }

    fn aes_gcm_seal(
        &self,
        key: &[u8],
        nonce: &[u8; GCM_NONCE_LEN],
        aad: &[u8],
        plaintext: &[u8],
    ) -> Result<Vec<u8>> {
        cloche_crypto::aes_gcm_seal(key, nonce, aad, plaintext).map_err(map)
    }

    fn aes_gcm_open(
        &self,
        key: &[u8],
        nonce: &[u8; GCM_NONCE_LEN],
        aad: &[u8],
        sealed: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>> {
        cloche_crypto::aes_gcm_open(key, nonce, aad, sealed).map_err(|_| Error::AuthFailed)
    }

    fn random(&self, buf: &mut [u8]) -> Result<()> {
        cloche_crypto::random(buf).map_err(map)
    }
}
