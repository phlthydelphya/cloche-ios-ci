//! Interop with the reference OpenMLS provider (RustCrypto), which is what
//! the Cloche web client runs. Passing means a CNG (FIPS) member and a
//! RustCrypto member can share one MLS group on suite 0x0002, bit for bit.
#![cfg(windows)]

use cloche_mls_cng::{CngCrypto, CngProvider, CngSigner, SUPPORTED};
use openmls::prelude::tls_codec::Serialize as TlsSerialize;
use openmls::prelude::{tls_codec::*, *};
use openmls_basic_credential::SignatureKeyPair;
use openmls_rust_crypto::OpenMlsRustCrypto;
use openmls_traits::crypto::OpenMlsCrypto;
use openmls_traits::signatures::Signer;
use openmls_traits::types::{HpkeAeadType, HpkeConfig, HpkeKdfType, HpkeKemType, SignatureScheme};

const HPKE: HpkeConfig = HpkeConfig(
    HpkeKemType::DhKemP256,
    HpkeKdfType::HkdfSha256,
    HpkeAeadType::AesGcm128,
);

fn reference() -> OpenMlsRustCrypto {
    OpenMlsRustCrypto::default()
}

// ---------------------------------------------------------------- primitives

#[test]
fn hpke_derive_keypair_matches_reference() {
    let rc = reference();
    for ikm in [&[0u8; 32][..], b"cloche derive test", &[0xAB; 64][..]] {
        let ours = CngCrypto.derive_hpke_keypair(HPKE, ikm).unwrap();
        let theirs = rc.crypto().derive_hpke_keypair(HPKE, ikm).unwrap();
        assert_eq!(ours.public, theirs.public, "public key");
        assert_eq!(&ours.private[..], &theirs.private[..], "private key");
    }
}

#[test]
fn hpke_seal_open_both_directions() {
    let rc = reference();
    let kp_cng = CngCrypto
        .derive_hpke_keypair(HPKE, b"cng receiver")
        .unwrap();
    let kp_rc = rc
        .crypto()
        .derive_hpke_keypair(HPKE, b"rc receiver")
        .unwrap();

    let ct = CngCrypto
        .hpke_seal(HPKE, &kp_rc.public, b"info", b"aad", b"to reference")
        .unwrap();
    assert_eq!(
        rc.crypto()
            .hpke_open(HPKE, &ct, &kp_rc.private, b"info", b"aad")
            .unwrap(),
        b"to reference"
    );

    let ct = rc
        .crypto()
        .hpke_seal(HPKE, &kp_cng.public, b"info", b"aad", b"to cng")
        .unwrap();
    assert_eq!(
        CngCrypto
            .hpke_open(HPKE, &ct, &kp_cng.private, b"info", b"aad")
            .unwrap(),
        b"to cng"
    );

    // Wrong AAD must fail.
    assert!(CngCrypto
        .hpke_open(HPKE, &ct, &kp_cng.private, b"info", b"AAD")
        .is_err());
}

#[test]
fn hpke_export_both_directions() {
    let rc = reference();
    let kp_rc = rc.crypto().derive_hpke_keypair(HPKE, b"rc").unwrap();
    let (enc, ours) = CngCrypto
        .hpke_setup_sender_and_export(HPKE, &kp_rc.public, b"i", b"ctx", 32)
        .unwrap();
    let theirs = rc
        .crypto()
        .hpke_setup_receiver_and_export(HPKE, &enc, &kp_rc.private, b"i", b"ctx", 32)
        .unwrap();
    assert_eq!(&ours[..], &theirs[..]);

    let kp_cng = CngCrypto.derive_hpke_keypair(HPKE, b"cng").unwrap();
    let (enc, theirs) = rc
        .crypto()
        .hpke_setup_sender_and_export(HPKE, &kp_cng.public, b"i", b"ctx", 48)
        .unwrap();
    let ours = CngCrypto
        .hpke_setup_receiver_and_export(HPKE, &enc, &kp_cng.private, b"i", b"ctx", 48)
        .unwrap();
    assert_eq!(&ours[..], &theirs[..]);
}

#[test]
fn signatures_cross_verify() {
    let rc = reference();
    let alg = SignatureScheme::ECDSA_SECP256R1_SHA256;

    let (sk, pk) = CngCrypto.signature_key_gen(alg).unwrap();
    let sig = CngCrypto.sign(alg, b"msg", &sk).unwrap();
    rc.crypto()
        .verify_signature(alg, b"msg", &pk, &sig)
        .unwrap();

    let (sk, pk) = rc.crypto().signature_key_gen(alg).unwrap();
    let sig = rc.crypto().sign(alg, b"msg", &sk).unwrap();
    CngCrypto.verify_signature(alg, b"msg", &pk, &sig).unwrap();
    // Reference private key works in CNG too (same key format).
    let sig = CngCrypto.sign(alg, b"msg", &sk).unwrap();
    rc.crypto()
        .verify_signature(alg, b"msg", &pk, &sig)
        .unwrap();
}

#[test]
fn kdf_and_aead_match_reference() {
    let rc = reference();
    let h = openmls_traits::types::HashType::Sha2_256;
    let prk_a = CngCrypto.hkdf_extract(h, b"salt", b"ikm").unwrap();
    let prk_b = rc.crypto().hkdf_extract(h, b"salt", b"ikm").unwrap();
    assert_eq!(prk_a.as_slice(), prk_b.as_slice());
    let okm_a = CngCrypto
        .hkdf_expand(h, prk_a.as_slice(), b"info", 77)
        .unwrap();
    let okm_b = rc
        .crypto()
        .hkdf_expand(h, prk_b.as_slice(), b"info", 77)
        .unwrap();
    assert_eq!(okm_a.as_slice(), okm_b.as_slice());

    let a = openmls_traits::types::AeadType::Aes128Gcm;
    let ct = CngCrypto
        .aead_encrypt(a, &[3; 16], b"data", &[4; 12], b"aad")
        .unwrap();
    assert_eq!(
        rc.crypto()
            .aead_decrypt(a, &[3; 16], &ct, &[4; 12], b"aad")
            .unwrap(),
        b"data"
    );
}

#[test]
fn refuses_other_ciphersuites() {
    assert!(CngCrypto.supports(SUPPORTED).is_ok());
    assert!(CngCrypto
        .supports(Ciphersuite::MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519)
        .is_err());
    assert_eq!(CngCrypto.supported_ciphersuites(), vec![SUPPORTED]);
}

// ---------------------------------------------------------------- full MLS

fn bytes(msg: &MlsMessageOut) -> Vec<u8> {
    msg.tls_serialize_detached().unwrap()
}

fn protocol(b: &[u8]) -> ProtocolMessage {
    MlsMessageIn::tls_deserialize_exact(b)
        .unwrap()
        .try_into_protocol_message()
        .unwrap()
}

fn welcome(b: &[u8]) -> Welcome {
    match MlsMessageIn::tls_deserialize_exact(b).unwrap().extract() {
        MlsMessageBodyIn::Welcome(w) => w,
        _ => panic!("not a welcome"),
    }
}

fn join_config() -> MlsGroupJoinConfig {
    MlsGroupJoinConfig::builder()
        .use_ratchet_tree_extension(true)
        .build()
}

fn cwk(name: &str, public: &[u8]) -> CredentialWithKey {
    CredentialWithKey {
        credential: BasicCredential::new(name.as_bytes().to_vec()).into(),
        signature_key: public.to_vec().into(),
    }
}

fn apply_commit(group: &mut MlsGroup, provider: &impl OpenMlsProvider, commit: &[u8]) {
    let processed = group.process_message(provider, protocol(commit)).unwrap();
    match processed.into_content() {
        ProcessedMessageContent::StagedCommitMessage(staged) => {
            group.merge_staged_commit(provider, *staged).unwrap()
        }
        _ => panic!("expected a commit"),
    }
}

fn read_app(group: &mut MlsGroup, provider: &impl OpenMlsProvider, msg: &[u8]) -> Vec<u8> {
    match group
        .process_message(provider, protocol(msg))
        .unwrap()
        .into_content()
    {
        ProcessedMessageContent::ApplicationMessage(app) => app.into_bytes(),
        _ => panic!("expected an application message"),
    }
}

fn media_key(group: &MlsGroup, crypto: &impl OpenMlsCrypto) -> Vec<u8> {
    group
        .export_secret(crypto, "SFrame 1.0 Base Key", b"", 16)
        .unwrap()
}

#[test]
fn mixed_group_cng_and_reference_members() {
    // Alice and Carol: CNG provider + CNG signer. Bob: reference provider + signer.
    let alice_p = CngProvider::default();
    let alice_s = CngSigner::generate().unwrap();
    let alice_c = cwk("alice", alice_s.public());

    let bob_p = reference();
    let bob_s = SignatureKeyPair::new(SignatureScheme::ECDSA_SECP256R1_SHA256).unwrap();
    let bob_c = cwk("bob", bob_s.public());

    let carol_p = CngProvider::default();
    let carol_s = CngSigner::generate().unwrap();
    let carol_c = cwk("carol", carol_s.public());

    let bob_kp = KeyPackage::builder()
        .build(SUPPORTED, &bob_p, &bob_s, bob_c)
        .unwrap();
    let carol_kp = KeyPackage::builder()
        .build(SUPPORTED, &carol_p, &carol_s, carol_c)
        .unwrap();

    // Alice (CNG) creates the group and adds Bob (reference).
    let config = MlsGroupCreateConfig::builder()
        .ciphersuite(SUPPORTED)
        .use_ratchet_tree_extension(true)
        .build();
    let mut alice = MlsGroup::new(&alice_p, &alice_s, &config, alice_c).unwrap();
    let (_, w, _) = alice
        .add_members(&alice_p, &alice_s, &[bob_kp.key_package().clone()])
        .unwrap();
    alice.merge_pending_commit(&alice_p).unwrap();
    let mut bob =
        StagedWelcome::new_from_welcome(&bob_p, &join_config(), welcome(&bytes(&w)), None)
            .unwrap()
            .into_group(&bob_p)
            .unwrap();
    assert_eq!(
        media_key(&alice, alice_p.crypto()),
        media_key(&bob, bob_p.crypto())
    );

    // Bob (reference) adds Carol (CNG); Alice processes Bob's commit.
    let (commit, w, _) = bob
        .add_members(&bob_p, &bob_s, &[carol_kp.key_package().clone()])
        .unwrap();
    bob.merge_pending_commit(&bob_p).unwrap();
    apply_commit(&mut alice, &alice_p, &bytes(&commit));
    let mut carol =
        StagedWelcome::new_from_welcome(&carol_p, &join_config(), welcome(&bytes(&w)), None)
            .unwrap()
            .into_group(&carol_p)
            .unwrap();

    let k = media_key(&alice, alice_p.crypto());
    assert_eq!(k, media_key(&bob, bob_p.crypto()));
    assert_eq!(k, media_key(&carol, carol_p.crypto()));

    // Application messages across providers.
    let m = carol
        .create_message(&carol_p, &carol_s, b"hi from cng")
        .unwrap();
    let m = bytes(&m);
    assert_eq!(read_app(&mut alice, &alice_p, &m), b"hi from cng");
    assert_eq!(read_app(&mut bob, &bob_p, &m), b"hi from cng");
    let m = bytes(
        &bob.create_message(&bob_p, &bob_s, b"hi from reference")
            .unwrap(),
    );
    assert_eq!(read_app(&mut carol, &carol_p, &m), b"hi from reference");

    // Alice removes Bob; Carol follows; the key moves on and still matches.
    let bob_leaf = bob.own_leaf_index();
    let (commit, _, _) = alice
        .remove_members(&alice_p, &alice_s, &[bob_leaf])
        .unwrap();
    alice.merge_pending_commit(&alice_p).unwrap();
    apply_commit(&mut carol, &carol_p, &bytes(&commit));
    let k2 = media_key(&alice, alice_p.crypto());
    assert_ne!(k, k2);
    assert_eq!(k2, media_key(&carol, carol_p.crypto()));
}

#[test]
fn cng_signer_reports_p256() {
    let s = CngSigner::generate().unwrap();
    assert_eq!(
        s.signature_scheme(),
        SignatureScheme::ECDSA_SECP256R1_SHA256
    );
    assert_eq!(s.public().len(), 65);
}
