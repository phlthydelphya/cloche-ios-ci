//! Known-answer tests from published vectors. Run with Windows FIPS policy
//! both off and on; results must match.
#![cfg(windows)]

use cloche_crypto::*;

fn h(s: &str) -> Vec<u8> {
    let s: String = s.split_whitespace().collect();
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn report_fips_mode() {
    // Not an assertion: the CI log records which mode the KATs ran in.
    println!("CNG FIPS mode: {}", fips_mode_enabled().unwrap());
}

#[test]
fn sha256_fips180_abc() {
    assert_eq!(
        sha256(b"abc").unwrap().to_vec(),
        h("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
    );
}

#[test]
fn hmac_rfc4231_case1() {
    let out = hmac_sha256(&[0x0b; 20], b"Hi There").unwrap();
    assert_eq!(
        out.to_vec(),
        h("b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7")
    );
}

#[test]
fn hkdf_rfc5869_case1() {
    let ikm = [0x0b; 22];
    let salt = h("000102030405060708090a0b0c");
    let info = h("f0f1f2f3f4f5f6f7f8f9");
    let prk = hkdf_extract(&salt, &ikm).unwrap();
    assert_eq!(
        prk.to_vec(),
        h("077709362c2e32df0ddc3f0dc47bba6390b6c73bb50f9c3122ec844ad7c2b3e5")
    );
    let okm = hkdf_expand(&prk[..], &info, 42).unwrap();
    assert_eq!(
        okm.to_vec(),
        h("3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865")
    );
}

#[test]
fn hkdf_rfc5869_case3_empty_salt_and_info() {
    let prk = hkdf_extract(&[], &[0x0b; 22]).unwrap();
    assert_eq!(
        prk.to_vec(),
        h("19ef24a32c717b167f33a91d6f648bdf96596776afdb6377ac434c1c293ccb04")
    );
    let okm = hkdf_expand(&prk[..], &[], 42).unwrap();
    assert_eq!(
        okm.to_vec(),
        h("8da4e775a563c18f715f802a063c5a31b8a11f5c5ee1879ec3454e5f3c738d2d9d201395faa4b61a96c8")
    );
}

#[test]
fn aes128_gcm_spec_cases_1_and_2() {
    let key = [0u8; 16];
    let nonce = [0u8; 12];

    let empty = aes_gcm_seal(&key, &nonce, &[], &[]).unwrap();
    assert_eq!(empty, h("58e2fccefa7e3061367f1d57a4e7455a"));

    let sealed = aes_gcm_seal(&key, &nonce, &[], &[0u8; 16]).unwrap();
    assert_eq!(
        sealed,
        h("0388dace60b6a392f328c2b971b2fe78 ab6e47d42cec13bdf53a67b21257bddf")
    );
    assert_eq!(
        aes_gcm_open(&key, &nonce, &[], &sealed).unwrap().to_vec(),
        vec![0u8; 16]
    );
}

#[test]
fn aes_gcm_rejects_tampering() {
    let key = [7u8; 16];
    let nonce = [9u8; 12];
    let mut sealed = aes_gcm_seal(&key, &nonce, b"aad", b"frame payload").unwrap();
    sealed[0] ^= 1;
    assert_eq!(
        aes_gcm_open(&key, &nonce, b"aad", &sealed).unwrap_err(),
        Error::AuthFailed
    );
    sealed[0] ^= 1;
    assert_eq!(
        aes_gcm_open(&key, &nonce, b"other", &sealed).unwrap_err(),
        Error::AuthFailed
    );
}

#[test]
fn ecdh_p256_rfc5903() {
    let i = h("C88F01F510D9AC3F70A292DAA2316DE544E9AAB8AFE84049C62A9C57862D1433");
    let gi = h(
        "04 DAD0B65394221CF9B051E1FECA5787D098DFE637FC90B9EF945D0C3772581180
                   5271A0461CDB8252D61F1C456FA3E59AB1F45B33ACCF5F58389E0577B8990BB3",
    );
    let r = h("C6EF9C5D78AE012A011164ACB397CE2088685D8F06BF9BE0B283AB46476BEE53");
    let gr = h(
        "04 D12DFB5289C8D4F81208B70270398C342296970A0BCCB74C736FC7554494BF63
                   56FBF3CA366CC23E8157854C13C58D6AAC23F046ADA30F8353E74F33039872AB",
    );
    let shared = h("D6840F6B42F6EDAFD13116E0E12565202FEF8E9ECE7DCE03812464D04B9442DE");

    // Public from a bare scalar (CNG fills in X and Y).
    assert_eq!(
        p256_public_from_private(EcUsage::Ecdh, &i)
            .unwrap()
            .to_vec(),
        gi
    );
    assert_eq!(
        p256_public_from_private(EcUsage::Ecdh, &r)
            .unwrap()
            .to_vec(),
        gr
    );

    assert_eq!(p256_ecdh(&i, &gr).unwrap().to_vec(), shared);
    assert_eq!(p256_ecdh(&r, &gi).unwrap().to_vec(), shared);
}

#[test]
fn ecdh_rejects_off_curve_point() {
    let mut bad = [0u8; 65];
    bad[0] = 4;
    bad[64] = 1;
    let d = [1u8; 32];
    assert!(p256_ecdh(&d, &bad).is_err());
}

#[test]
fn ecdsa_p256_rfc6979_a25_verify() {
    let public = h(
        "04 60FED4BA255A9D31C961EB74C6356D68C049B8923B61FA6CE669622E60F29FB6
                       7903FE1008B8BC99A41AE9E95628BC64F2F1B20C2D7E9F5177A3C294D4462299",
    );
    let d = h("C9AFA9D845BA75166B5C215767B1D6934E50C3DB36E89B127B8A622B120F6721");
    assert_eq!(
        p256_public_from_private(EcUsage::Ecdsa, &d)
            .unwrap()
            .to_vec(),
        public
    );

    // DER of (r, s) for SHA-256, message "sample".
    let r = h("EFD48B2AACB6A8FD1140DD9CD45E81D69D2C877B56AAF991C34D0EA84EAF3716");
    let s = h("F7CB1C942D657C41D436C7A1B6E29F65F3E900DBB9AFF4064DC4AB2F843ACDA8");
    let mut der = vec![0x30, 0x46, 0x02, 0x21, 0x00];
    der.extend_from_slice(&r);
    der.extend_from_slice(&[0x02, 0x21, 0x00]);
    der.extend_from_slice(&s);

    assert!(p256_verify(&public, b"sample", &der).unwrap());
    assert!(!p256_verify(&public, b"samplf", &der).unwrap());
}

#[test]
fn ecdsa_sign_verify_round_trip() {
    let kp = p256_generate(EcUsage::Ecdsa).unwrap();
    let sig = p256_sign(&kp.private[..], b"commit").unwrap();
    assert!(p256_verify(&kp.public, b"commit", &sig).unwrap());
    assert!(!p256_verify(&kp.public, b"commiT", &sig).unwrap());
}

#[test]
fn ecdh_generated_keys_agree() {
    let a = p256_generate(EcUsage::Ecdh).unwrap();
    let b = p256_generate(EcUsage::Ecdh).unwrap();
    assert_eq!(
        p256_ecdh(&a.private[..], &b.public).unwrap()[..],
        p256_ecdh(&b.private[..], &a.public).unwrap()[..]
    );
}

#[test]
fn random_is_not_constant() {
    let mut a = [0u8; 32];
    let mut b = [0u8; 32];
    random(&mut a).unwrap();
    random(&mut b).unwrap();
    assert_ne!(a, b);
}
