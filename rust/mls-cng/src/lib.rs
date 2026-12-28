//! OpenMLS provider whose every crypto call runs in Windows CNG.
//!
//! Supports one ciphersuite, the fully FIPS-approved
//! `MLS_128_DHKEMP256_AES128GCM_SHA256_P256` (0x0002). Anything else is refused.
//!
//! Signing uses [`CngSigner`], not `openmls_basic_credential`, which signs
//! with RustCrypto and would leave the CNG boundary.
#![cfg(windows)]

pub mod hpke;

use cloche_crypto as cng;
use openmls_memory_storage::MemoryStorage;
use openmls_traits::crypto::OpenMlsCrypto;
use openmls_traits::random::OpenMlsRand;
use openmls_traits::signatures::{Signer, SignerError};
use openmls_traits::types::{
    AeadType, Ciphersuite, CryptoError, ExporterSecret, HashType, HpkeAeadType, HpkeCiphertext,
    HpkeConfig, HpkeKdfType, HpkeKemType, HpkeKeyPair, KemOutput, SignatureScheme,
};
use openmls_traits::OpenMlsProvider;
use tls_codec::SecretVLBytes;
use zeroize::Zeroizing;

pub const SUPPORTED: Ciphersuite = Ciphersuite::MLS_128_DHKEMP256_AES128GCM_SHA256_P256;

/// The crypto and randomness half of the provider.
#[derive(Debug, Default, Clone, Copy)]
pub struct CngCrypto;

fn sha256_only(h: HashType) -> Result<(), CryptoError> {
    match h {
        HashType::Sha2_256 => Ok(()),
        _ => Err(CryptoError::UnsupportedHashAlgorithm),
    }
}

fn hpke_aead(config: &HpkeConfig) -> Result<hpke::Aead, CryptoError> {
    if config.0 != HpkeKemType::DhKemP256 || config.1 != HpkeKdfType::HkdfSha256 {
        return Err(CryptoError::UnsupportedCiphersuite);
    }
    match config.2 {
        HpkeAeadType::AesGcm128 => Ok(hpke::Aead::Aes128Gcm),
        HpkeAeadType::AesGcm256 => Ok(hpke::Aead::Aes256Gcm),
        HpkeAeadType::Export => Ok(hpke::Aead::ExportOnly),
        HpkeAeadType::ChaCha20Poly1305 => Err(CryptoError::UnsupportedAeadAlgorithm),
    }
}

fn gcm_nonce(nonce: &[u8]) -> Result<[u8; cng::AES_GCM_NONCE_LEN], CryptoError> {
    nonce.try_into().map_err(|_| CryptoError::InvalidLength)
}

fn gcm_alg(alg: AeadType, key: &[u8]) -> Result<(), CryptoError> {
    match (alg, key.len()) {
        (AeadType::Aes128Gcm, 16) | (AeadType::Aes256Gcm, 32) => Ok(()),
        (AeadType::ChaCha20Poly1305, _) => Err(CryptoError::UnsupportedAeadAlgorithm),
        _ => Err(CryptoError::InvalidLength),
    }
}

fn p256_only(alg: SignatureScheme) -> Result<(), CryptoError> {
    match alg {
        SignatureScheme::ECDSA_SECP256R1_SHA256 => Ok(()),
        _ => Err(CryptoError::UnsupportedSignatureScheme),
    }
}

fn lib_err(_: cng::Error) -> CryptoError {
    CryptoError::CryptoLibraryError
}

fn secret(bytes: &[u8]) -> SecretVLBytes {
    SecretVLBytes::from(bytes.to_vec())
}

impl OpenMlsCrypto for CngCrypto {
    fn supports(&self, ciphersuite: Ciphersuite) -> Result<(), CryptoError> {
        if ciphersuite == SUPPORTED {
            Ok(())
        } else {
            Err(CryptoError::UnsupportedCiphersuite)
        }
    }

    fn supported_ciphersuites(&self) -> Vec<Ciphersuite> {
        vec![SUPPORTED]
    }

    fn hkdf_extract(
        &self,
        hash_type: HashType,
        salt: &[u8],
        ikm: &[u8],
    ) -> Result<SecretVLBytes, CryptoError> {
        sha256_only(hash_type)?;
        Ok(secret(&cng::hkdf_extract(salt, ikm).map_err(lib_err)?[..]))
    }

    fn hmac(
        &self,
        hash_type: HashType,
        key: &[u8],
        message: &[u8],
    ) -> Result<SecretVLBytes, CryptoError> {
        sha256_only(hash_type)?;
        Ok(secret(
            &cng::hmac_sha256(key, message).map_err(lib_err)?[..],
        ))
    }

    fn hkdf_expand(
        &self,
        hash_type: HashType,
        prk: &[u8],
        info: &[u8],
        okm_len: usize,
    ) -> Result<SecretVLBytes, CryptoError> {
        sha256_only(hash_type)?;
        if okm_len == 0 || okm_len > 255 * cng::SHA256_LEN {
            return Err(CryptoError::HkdfOutputLengthInvalid);
        }
        Ok(secret(
            &cng::hkdf_expand(prk, info, okm_len).map_err(lib_err)?,
        ))
    }

    fn hash(&self, hash_type: HashType, data: &[u8]) -> Result<Vec<u8>, CryptoError> {
        sha256_only(hash_type)?;
        Ok(cng::sha256(data).map_err(lib_err)?.to_vec())
    }

    fn aead_encrypt(
        &self,
        alg: AeadType,
        key: &[u8],
        data: &[u8],
        nonce: &[u8],
        aad: &[u8],
    ) -> Result<Vec<u8>, CryptoError> {
        gcm_alg(alg, key)?;
        cng::aes_gcm_seal(key, &gcm_nonce(nonce)?, aad, data).map_err(lib_err)
    }

    fn aead_decrypt(
        &self,
        alg: AeadType,
        key: &[u8],
        ct_tag: &[u8],
        nonce: &[u8],
        aad: &[u8],
    ) -> Result<Vec<u8>, CryptoError> {
        gcm_alg(alg, key)?;
        cng::aes_gcm_open(key, &gcm_nonce(nonce)?, aad, ct_tag)
            .map(|pt| pt.to_vec())
            .map_err(|_| CryptoError::AeadDecryptionError)
    }

    /// Returns (private scalar, uncompressed public point).
    fn signature_key_gen(&self, alg: SignatureScheme) -> Result<(Vec<u8>, Vec<u8>), CryptoError> {
        p256_only(alg)?;
        let kp = cng::p256_generate(cng::EcUsage::Ecdsa).map_err(lib_err)?;
        Ok((kp.private.to_vec(), kp.public.to_vec()))
    }

    fn verify_signature(
        &self,
        alg: SignatureScheme,
        data: &[u8],
        pk: &[u8],
        signature: &[u8],
    ) -> Result<(), CryptoError> {
        p256_only(alg)?;
        match cng::p256_verify(pk, data, signature) {
            Ok(true) => Ok(()),
            Ok(false) => Err(CryptoError::InvalidSignature),
            Err(_) => Err(CryptoError::InvalidPublicKey),
        }
    }

    fn sign(&self, alg: SignatureScheme, data: &[u8], key: &[u8]) -> Result<Vec<u8>, CryptoError> {
        p256_only(alg)?;
        cng::p256_sign(key, data).map_err(|_| CryptoError::SigningError)
    }

    fn hpke_seal(
        &self,
        config: HpkeConfig,
        pk_r: &[u8],
        info: &[u8],
        aad: &[u8],
        ptxt: &[u8],
    ) -> Result<HpkeCiphertext, CryptoError> {
        let aead = hpke_aead(&config)?;
        let (enc, ct) = hpke::seal(aead, pk_r, info, aad, ptxt)
            .map_err(|_| CryptoError::HpkeEncryptionError)?;
        Ok(HpkeCiphertext {
            kem_output: enc.into(),
            ciphertext: ct.into(),
        })
    }

    fn hpke_open(
        &self,
        config: HpkeConfig,
        input: &HpkeCiphertext,
        sk_r: &[u8],
        info: &[u8],
        aad: &[u8],
    ) -> Result<Vec<u8>, CryptoError> {
        let aead = hpke_aead(&config)?;
        hpke::open(
            aead,
            input.kem_output.as_slice(),
            sk_r,
            info,
            aad,
            input.ciphertext.as_slice(),
        )
        .map_err(|_| CryptoError::HpkeDecryptionError)
    }

    fn hpke_setup_sender_and_export(
        &self,
        config: HpkeConfig,
        pk_r: &[u8],
        info: &[u8],
        exporter_context: &[u8],
        exporter_length: usize,
    ) -> Result<(KemOutput, ExporterSecret), CryptoError> {
        let aead = hpke_aead(&config)?;
        let (enc, s) = hpke::send_export(aead, pk_r, info, exporter_context, exporter_length)
            .map_err(|_| CryptoError::SenderSetupError)?;
        Ok((enc, ExporterSecret::from(s.to_vec())))
    }

    fn hpke_setup_receiver_and_export(
        &self,
        config: HpkeConfig,
        enc: &[u8],
        sk_r: &[u8],
        info: &[u8],
        exporter_context: &[u8],
        exporter_length: usize,
    ) -> Result<ExporterSecret, CryptoError> {
        let aead = hpke_aead(&config)?;
        let s = hpke::receive_export(aead, enc, sk_r, info, exporter_context, exporter_length)
            .map_err(|_| CryptoError::ReceiverSetupError)?;
        Ok(ExporterSecret::from(s.to_vec()))
    }

    fn derive_hpke_keypair(
        &self,
        config: HpkeConfig,
        ikm: &[u8],
    ) -> Result<HpkeKeyPair, CryptoError> {
        hpke_aead(&config)?;
        let (sk, pk) = hpke::derive_key_pair(ikm).map_err(|_| CryptoError::CryptoLibraryError)?;
        Ok(HpkeKeyPair {
            private: sk.to_vec().into(),
            public: pk,
        })
    }
}

impl OpenMlsRand for CngCrypto {
    type Error = cng::Error;

    fn random_array<const N: usize>(&self) -> Result<[u8; N], Self::Error> {
        let mut out = [0u8; N];
        cng::random(&mut out)?;
        Ok(out)
    }

    fn random_vec(&self, len: usize) -> Result<Vec<u8>, Self::Error> {
        let mut out = vec![0u8; len];
        cng::random(&mut out)?;
        Ok(out)
    }
}

/// Full provider: CNG crypto + in-memory storage (nothing touches disk).
#[derive(Default)]
pub struct CngProvider {
    crypto: CngCrypto,
    storage: MemoryStorage,
}

impl OpenMlsProvider for CngProvider {
    type CryptoProvider = CngCrypto;
    type RandProvider = CngCrypto;
    type StorageProvider = MemoryStorage;

    fn storage(&self) -> &Self::StorageProvider {
        &self.storage
    }

    fn crypto(&self) -> &Self::CryptoProvider {
        &self.crypto
    }

    fn rand(&self) -> &Self::RandProvider {
        &self.crypto
    }
}

/// ECDSA P-256 signing key held in memory and used through CNG.
pub struct CngSigner {
    private: Zeroizing<Vec<u8>>,
    public: Vec<u8>,
}

impl CngSigner {
    pub fn generate() -> Result<Self, CryptoError> {
        let (private, public) =
            CngCrypto.signature_key_gen(SignatureScheme::ECDSA_SECP256R1_SHA256)?;
        Ok(Self {
            private: Zeroizing::new(private),
            public,
        })
    }

    /// Uncompressed SEC1 public key, for the MLS credential.
    pub fn public(&self) -> &[u8] {
        &self.public
    }
}

impl Signer for CngSigner {
    fn sign(&self, payload: &[u8]) -> Result<Vec<u8>, SignerError> {
        CngCrypto
            .sign(
                SignatureScheme::ECDSA_SECP256R1_SHA256,
                payload,
                &self.private,
            )
            .map_err(SignerError::CryptoError)
    }

    fn signature_scheme(&self) -> SignatureScheme {
        SignatureScheme::ECDSA_SECP256R1_SHA256
    }
}
