//! HPKE (RFC 9180), base mode, built only from cloche-crypto (CNG) primitives.
//!
//! Supported: KEM DHKEM(P-256, HKDF-SHA256) 0x0010, KDF HKDF-SHA256 0x0001,
//! AEAD AES-128-GCM 0x0001, AES-256-GCM 0x0002, and export-only 0xFFFF.
//! Single-shot only (sequence number 0), which is all MLS uses.

use cloche_crypto as cng;
use zeroize::Zeroizing;

const KEM_P256: u16 = 0x0010;
const KDF_SHA256: u16 = 0x0001;
const NH: usize = 32; // HKDF-SHA256 output
const NSECRET: usize = 32; // DHKEM(P-256) shared secret
const NN: usize = 12; // AES-GCM nonce
const MODE_BASE: u8 = 0x00;

/// P-256 group order n, big-endian.
const P256_ORDER: [u8; 32] = [
    0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
    0xBC, 0xE6, 0xFA, 0xAD, 0xA7, 0x17, 0x9E, 0x84, 0xF3, 0xB9, 0xCA, 0xC2, 0xFC, 0x63, 0x25, 0x51,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Aead {
    Aes128Gcm,
    Aes256Gcm,
    ExportOnly,
}

impl Aead {
    fn id(self) -> u16 {
        match self {
            Aead::Aes128Gcm => 0x0001,
            Aead::Aes256Gcm => 0x0002,
            Aead::ExportOnly => 0xFFFF,
        }
    }

    fn nk(self) -> usize {
        match self {
            Aead::Aes128Gcm => 16,
            Aead::Aes256Gcm => 32,
            Aead::ExportOnly => 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HpkeError {
    Crypto,
    Open,
    InvalidKey,
    ExportOnlyAead,
}

impl From<cng::Error> for HpkeError {
    fn from(e: cng::Error) -> Self {
        match e {
            cng::Error::AuthFailed => HpkeError::Open,
            cng::Error::InvalidInput(_) => HpkeError::InvalidKey,
            cng::Error::Cng { .. } | cng::Error::KeyExhausted => HpkeError::Crypto,
        }
    }
}

type Result<T> = std::result::Result<T, HpkeError>;
type Secret = Zeroizing<Vec<u8>>;

fn kem_suite_id() -> Vec<u8> {
    let mut s = b"KEM".to_vec();
    s.extend_from_slice(&KEM_P256.to_be_bytes());
    s
}

fn hpke_suite_id(aead: Aead) -> Vec<u8> {
    let mut s = b"HPKE".to_vec();
    s.extend_from_slice(&KEM_P256.to_be_bytes());
    s.extend_from_slice(&KDF_SHA256.to_be_bytes());
    s.extend_from_slice(&aead.id().to_be_bytes());
    s
}

fn labeled_extract(suite_id: &[u8], salt: &[u8], label: &[u8], ikm: &[u8]) -> Result<Secret> {
    let mut labeled = Zeroizing::new(b"HPKE-v1".to_vec());
    labeled.extend_from_slice(suite_id);
    labeled.extend_from_slice(label);
    labeled.extend_from_slice(ikm);
    Ok(Zeroizing::new(cng::hkdf_extract(salt, &labeled)?.to_vec()))
}

fn labeled_expand(
    suite_id: &[u8],
    prk: &[u8],
    label: &[u8],
    info: &[u8],
    len: usize,
) -> Result<Secret> {
    let len16 = u16::try_from(len).map_err(|_| HpkeError::Crypto)?;
    let mut labeled = len16.to_be_bytes().to_vec();
    labeled.extend_from_slice(b"HPKE-v1");
    labeled.extend_from_slice(suite_id);
    labeled.extend_from_slice(label);
    labeled.extend_from_slice(info);
    Ok(cng::hkdf_expand(prk, &labeled, len)?)
}

fn extract_and_expand(dh: &[u8], kem_context: &[u8]) -> Result<Secret> {
    let sid = kem_suite_id();
    let eae_prk = labeled_extract(&sid, &[], b"eae_prk", dh)?;
    labeled_expand(&sid, &eae_prk, b"shared_secret", kem_context, NSECRET)
}

/// DeriveKeyPair (RFC 9180 §7.1.3) for P-256: rejection sampling.
pub fn derive_key_pair(ikm: &[u8]) -> Result<(Secret, Vec<u8>)> {
    let sid = kem_suite_id();
    let dkp_prk = labeled_extract(&sid, &[], b"dkp_prk", ikm)?;
    for counter in 0u8..=255 {
        let sk = labeled_expand(&sid, &dkp_prk, b"candidate", &[counter], 32)?;
        // bitmask for P-256 is 0xFF: no change to sk[0]
        if sk.iter().any(|&b| b != 0) && sk[..] < P256_ORDER[..] {
            let pk = cng::p256_public_from_private(cng::EcUsage::Ecdh, &sk)?;
            return Ok((sk, pk.to_vec()));
        }
    }
    Err(HpkeError::Crypto)
}

fn encap(pk_r: &[u8]) -> Result<(Secret, Vec<u8>)> {
    let eph = cng::p256_generate(cng::EcUsage::Ecdh)?;
    encap_with(pk_r, &eph.private[..])
}

/// Encap with a given ephemeral private key. Production always passes a
/// fresh CNG-generated key; tests pass the RFC 9180 vector's `skEm`.
fn encap_with(pk_r: &[u8], sk_e: &[u8]) -> Result<(Secret, Vec<u8>)> {
    let dh = cng::p256_ecdh(sk_e, pk_r)?;
    let enc = cng::p256_public_from_private(cng::EcUsage::Ecdh, sk_e)?.to_vec();
    let mut kem_context = enc.clone();
    kem_context.extend_from_slice(pk_r);
    Ok((extract_and_expand(&dh[..], &kem_context)?, enc))
}

fn decap(enc: &[u8], sk_r: &[u8]) -> Result<Secret> {
    let dh = cng::p256_ecdh(sk_r, enc)?;
    let pk_r = cng::p256_public_from_private(cng::EcUsage::Ecdh, sk_r)?;
    let mut kem_context = enc.to_vec();
    kem_context.extend_from_slice(&pk_r);
    extract_and_expand(&dh[..], &kem_context)
}

struct Context {
    aead: Aead,
    key: Secret,
    base_nonce: Secret,
    exporter_secret: Secret,
}

fn key_schedule(aead: Aead, shared_secret: &[u8], info: &[u8]) -> Result<Context> {
    let sid = hpke_suite_id(aead);
    let psk_id_hash = labeled_extract(&sid, &[], b"psk_id_hash", &[])?;
    let info_hash = labeled_extract(&sid, &[], b"info_hash", info)?;
    let mut ksc = vec![MODE_BASE];
    ksc.extend_from_slice(&psk_id_hash);
    ksc.extend_from_slice(&info_hash);

    let secret = labeled_extract(&sid, shared_secret, b"secret", &[])?;
    let (key, base_nonce) = if aead == Aead::ExportOnly {
        (Zeroizing::new(Vec::new()), Zeroizing::new(Vec::new()))
    } else {
        (
            labeled_expand(&sid, &secret, b"key", &ksc, aead.nk())?,
            labeled_expand(&sid, &secret, b"base_nonce", &ksc, NN)?,
        )
    };
    let exporter_secret = labeled_expand(&sid, &secret, b"exp", &ksc, NH)?;
    Ok(Context {
        aead,
        key,
        base_nonce,
        exporter_secret,
    })
}

impl Context {
    /// RFC 9180 §5.2: nonce = base_nonce XOR I2OSP(seq, Nn).
    /// Production uses only seq 0 (single-shot); vectors test the rest.
    fn nonce(&self, seq: u64) -> [u8; NN] {
        let mut n = [0u8; NN];
        n.copy_from_slice(&self.base_nonce);
        for (b, s) in n[NN - 8..].iter_mut().zip(seq.to_be_bytes()) {
            *b ^= s;
        }
        n
    }

    fn seal(&self, aad: &[u8], pt: &[u8]) -> Result<Vec<u8>> {
        self.seal_seq(aad, pt, 0)
    }

    fn open(&self, aad: &[u8], ct: &[u8]) -> Result<Vec<u8>> {
        self.open_seq(aad, ct, 0)
    }

    fn seal_seq(&self, aad: &[u8], pt: &[u8], seq: u64) -> Result<Vec<u8>> {
        if self.aead == Aead::ExportOnly {
            return Err(HpkeError::ExportOnlyAead);
        }
        Ok(cng::aes_gcm_seal(&self.key, &self.nonce(seq), aad, pt)?)
    }

    fn open_seq(&self, aad: &[u8], ct: &[u8], seq: u64) -> Result<Vec<u8>> {
        if self.aead == Aead::ExportOnly {
            return Err(HpkeError::ExportOnlyAead);
        }
        Ok(cng::aes_gcm_open(&self.key, &self.nonce(seq), aad, ct)?.to_vec())
    }

    fn export(&self, exporter_context: &[u8], len: usize) -> Result<Secret> {
        let sid = hpke_suite_id(self.aead);
        labeled_expand(&sid, &self.exporter_secret, b"sec", exporter_context, len)
    }
}

/// Single-shot seal. Returns (enc, ciphertext).
pub fn seal(
    aead: Aead,
    pk_r: &[u8],
    info: &[u8],
    aad: &[u8],
    pt: &[u8],
) -> Result<(Vec<u8>, Vec<u8>)> {
    let (ss, enc) = encap(pk_r)?;
    let ct = key_schedule(aead, &ss, info)?.seal(aad, pt)?;
    Ok((enc, ct))
}

pub fn open(
    aead: Aead,
    enc: &[u8],
    sk_r: &[u8],
    info: &[u8],
    aad: &[u8],
    ct: &[u8],
) -> Result<Vec<u8>> {
    let ss = decap(enc, sk_r)?;
    key_schedule(aead, &ss, info)?.open(aad, ct)
}

pub fn send_export(
    aead: Aead,
    pk_r: &[u8],
    info: &[u8],
    ctx: &[u8],
    len: usize,
) -> Result<(Vec<u8>, Secret)> {
    let (ss, enc) = encap(pk_r)?;
    let secret = key_schedule(aead, &ss, info)?.export(ctx, len)?;
    Ok((enc, secret))
}

pub fn receive_export(
    aead: Aead,
    enc: &[u8],
    sk_r: &[u8],
    info: &[u8],
    ctx: &[u8],
    len: usize,
) -> Result<Secret> {
    let ss = decap(enc, sk_r)?;
    key_schedule(aead, &ss, info)?.export(ctx, len)
}

/// RFC 9180 published test vectors (CFRG), base mode, DHKEM(P-256).
#[cfg(test)]
mod rfc9180_vectors {
    use super::*;
    use serde_json::Value;

    const VECTORS: &str = include_str!("../tests/data/hpke-p256.json");

    fn hx(v: &Value, k: &str) -> Vec<u8> {
        let s = v[k].as_str().unwrap_or_else(|| panic!("missing {k}"));
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    fn aead_of(id: u64) -> Aead {
        match id {
            1 => Aead::Aes128Gcm,
            2 => Aead::Aes256Gcm,
            0xFFFF => Aead::ExportOnly,
            _ => panic!("unexpected aead {id}"),
        }
    }

    #[test]
    fn all_p256_base_mode_vectors() {
        let doc: Value = serde_json::from_str(VECTORS).unwrap();
        let vectors = doc["vectors"].as_array().unwrap();
        assert_eq!(vectors.len(), 3, "AES-128-GCM, AES-256-GCM, export-only");

        let mut checked_encryptions = 0;
        for v in vectors {
            let aead = aead_of(v["aead_id"].as_u64().unwrap());

            // DeriveKeyPair for both sides.
            let (sk_e, pk_e) = derive_key_pair(&hx(v, "ikmE")).unwrap();
            assert_eq!(&sk_e[..], &hx(v, "skEm")[..], "{aead:?} skEm");
            assert_eq!(pk_e, hx(v, "pkEm"), "{aead:?} pkEm");
            let (sk_r, pk_r) = derive_key_pair(&hx(v, "ikmR")).unwrap();
            assert_eq!(&sk_r[..], &hx(v, "skRm")[..], "{aead:?} skRm");
            assert_eq!(pk_r, hx(v, "pkRm"), "{aead:?} pkRm");

            // Encap with the vector's ephemeral key; Decap on the other side.
            let (ss, enc) = encap_with(&pk_r, &sk_e).unwrap();
            assert_eq!(enc, hx(v, "enc"), "{aead:?} enc");
            assert_eq!(
                &ss[..],
                &hx(v, "shared_secret")[..],
                "{aead:?} shared_secret"
            );
            assert_eq!(&decap(&enc, &sk_r).unwrap()[..], &ss[..], "{aead:?} decap");

            // Key schedule.
            let ctx = key_schedule(aead, &ss, &hx(v, "info")).unwrap();
            assert_eq!(&ctx.exporter_secret[..], &hx(v, "exporter_secret")[..]);
            if aead != Aead::ExportOnly {
                assert_eq!(&ctx.key[..], &hx(v, "key")[..], "{aead:?} key");
                assert_eq!(
                    &ctx.base_nonce[..],
                    &hx(v, "base_nonce")[..],
                    "{aead:?} base_nonce"
                );
            }

            // Every encryption, in sequence order.
            for (seq, e) in v["encryptions"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                let seq = seq as u64;
                assert_eq!(
                    ctx.nonce(seq).to_vec(),
                    hx(e, "nonce"),
                    "{aead:?} nonce {seq}"
                );
                let ct = ctx.seal_seq(&hx(e, "aad"), &hx(e, "pt"), seq).unwrap();
                assert_eq!(ct, hx(e, "ct"), "{aead:?} ct {seq}");
                assert_eq!(ctx.open_seq(&hx(e, "aad"), &ct, seq).unwrap(), hx(e, "pt"));
                checked_encryptions += 1;
            }

            // Exports.
            for x in v["exports"].as_array().unwrap() {
                let len = x["L"].as_u64().unwrap() as usize;
                let got = ctx.export(&hx(x, "exporter_context"), len).unwrap();
                assert_eq!(&got[..], &hx(x, "exported_value")[..], "{aead:?} export");
            }
        }
        assert_eq!(checked_encryptions, 2 * 257);
    }
}
