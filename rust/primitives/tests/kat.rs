//! Published known answers, run against every backend this build carries.

use cloche_primitives::{all_backends, constant_time_eq, Error};

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn has_a_backend() {
    assert!(!all_backends().is_empty());
}

#[test]
fn sha256_fips180_abc() {
    for p in all_backends() {
        assert_eq!(
            p.sha256(b"abc").unwrap().to_vec(),
            hex("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"),
            "{}",
            p.name()
        );
    }
}

#[test]
fn hmac_rfc4231_case1() {
    for p in all_backends() {
        let tag = p.hmac_sha256(&[0x0b; 20], b"Hi There").unwrap();
        assert_eq!(
            tag.to_vec(),
            hex("b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"),
            "{}",
            p.name()
        );
    }
}

#[test]
fn hkdf_rfc5869_case1() {
    for p in all_backends() {
        let mut okm = [0u8; 42];
        p.hkdf_sha256(
            &hex("000102030405060708090a0b0c"),
            &[0x0b; 22],
            &hex("f0f1f2f3f4f5f6f7f8f9"),
            &mut okm,
        )
        .unwrap();
        assert_eq!(
            okm.to_vec(),
            hex("3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865"),
            "{}",
            p.name()
        );
    }
}

#[test]
fn aes_gcm_spec_cases() {
    for p in all_backends() {
        // GCM spec test case 2 (AES-128) and test case 14 (AES-256).
        let c2 = p.aes_gcm_seal(&[0; 16], &[0; 12], &[], &[0; 16]).unwrap();
        assert_eq!(
            c2,
            hex("0388dace60b6a392f328c2b971b2fe78ab6e47d42cec13bdf53a67b21257bddf"),
            "{}",
            p.name()
        );
        let c14 = p.aes_gcm_seal(&[0; 32], &[0; 12], &[], &[0; 16]).unwrap();
        assert_eq!(
            c14,
            hex("cea7403d4d606b6e074ec5d3baf39d18d0d1c8a799996bf0265b98b5d48ab919"),
            "{}",
            p.name()
        );
        assert_eq!(
            &*p.aes_gcm_open(&[0; 32], &[0; 12], &[], &c14).unwrap(),
            &[0u8; 16]
        );

        let mut bad = c14.clone();
        bad[0] ^= 1;
        assert_eq!(
            p.aes_gcm_open(&[0; 32], &[0; 12], &[], &bad).unwrap_err(),
            Error::AuthFailed
        );
        assert_eq!(
            p.aes_gcm_open(&[0; 32], &[0; 12], b"other aad", &c14)
                .unwrap_err(),
            Error::AuthFailed
        );
        assert_eq!(
            p.aes_gcm_seal(&[0; 24], &[0; 12], &[], b"x").unwrap_err(),
            Error::InvalidInput
        );
    }
}

#[test]
fn random_fills_and_differs() {
    for p in all_backends() {
        let (mut a, mut b) = ([0u8; 32], [0u8; 32]);
        p.random(&mut a).unwrap();
        p.random(&mut b).unwrap();
        assert_ne!(a, b, "{}", p.name());
    }
}

#[test]
fn constant_time_eq_basics() {
    assert!(constant_time_eq(b"abc", b"abc"));
    assert!(!constant_time_eq(b"abc", b"abd"));
    assert!(!constant_time_eq(b"abc", b"ab"));
}

#[test]
fn every_backend_passes_the_start_up_self_check() {
    for p in cloche_primitives::all_backends() {
        assert_eq!(cloche_primitives::self_check(p), Ok(()));
    }
}
