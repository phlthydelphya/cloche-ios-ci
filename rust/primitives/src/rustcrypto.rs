//! Standard backend: RustCrypto, matching the web client's WebCrypto algorithms.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes128Gcm, Aes256Gcm, Nonce};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::{Error, Primitives, Result, GCM_NONCE_LEN, SHA256_LEN};

pub(crate) struct RustCrypto;

impl Primitives for RustCrypto {
    fn name(&self) -> &'static str {
        "rustcrypto"
    }

    fn validated(&self) -> bool {
        false
    }

    fn sha256(&self, data: &[u8]) -> Result<[u8; SHA256_LEN]> {
        Ok(Sha256::digest(data).into())
    }

    fn hmac_sha256(&self, key: &[u8], data: &[u8]) -> Result<[u8; SHA256_LEN]> {
        let mut mac =
            <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::InvalidInput)?;
        mac.update(data);
        Ok(mac.finalize().into_bytes().into())
    }

    fn hkdf_sha256(&self, salt: &[u8], ikm: &[u8], info: &[u8], out: &mut [u8]) -> Result<()> {
        hkdf::Hkdf::<Sha256>::new(Some(salt), ikm)
            .expand(info, out)
            .map_err(|_| Error::InvalidInput)
    }

    fn aes_gcm_seal(
        &self,
        key: &[u8],
        nonce: &[u8; GCM_NONCE_LEN],
        aad: &[u8],
        plaintext: &[u8],
    ) -> Result<Vec<u8>> {
        let payload = Payload {
            msg: plaintext,
            aad,
        };
        let nonce = &Nonce::from(*nonce);
        match key.len() {
            16 => Aes128Gcm::new_from_slice(key)
                .map_err(|_| Error::InvalidInput)?
                .encrypt(nonce, payload),
            32 => Aes256Gcm::new_from_slice(key)
                .map_err(|_| Error::InvalidInput)?
                .encrypt(nonce, payload),
            _ => return Err(Error::InvalidInput),
        }
        .map_err(|_| Error::Backend)
    }

    fn aes_gcm_open(
        &self,
        key: &[u8],
        nonce: &[u8; GCM_NONCE_LEN],
        aad: &[u8],
        sealed: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>> {
        let payload = Payload { msg: sealed, aad };
        let nonce = &Nonce::from(*nonce);
        match key.len() {
            16 => Aes128Gcm::new_from_slice(key)
                .map_err(|_| Error::InvalidInput)?
                .decrypt(nonce, payload),
            32 => Aes256Gcm::new_from_slice(key)
                .map_err(|_| Error::InvalidInput)?
                .decrypt(nonce, payload),
            _ => return Err(Error::InvalidInput),
        }
        .map(Zeroizing::new)
        .map_err(|_| Error::AuthFailed)
    }

    fn random(&self, buf: &mut [u8]) -> Result<()> {
        getrandom::fill(buf).map_err(|_| Error::Backend)
    }
}
