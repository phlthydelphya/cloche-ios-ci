//! Probe: how CNG behaves with module-generated AES-GCM IVs (BCRYPT_GENERATE_IV,
//! Security Policy #5410 section 2.7.1, IG C.H Scenario 2). Evidence for lab
//! question Q2; nothing in the product uses this yet (frame work is frozen).
#![cfg(windows)]

use std::ffi::c_void;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Security::Cryptography::*;

const KEY: [u8; 16] = [7u8; 16];
const MSG: &[u8] = b"one frame of media";

fn key(flags: u32) -> (i32, BCRYPT_KEY_HANDLE) {
    let mut h: BCRYPT_KEY_HANDLE = null_mut();
    let st = unsafe {
        BCryptGenerateSymmetricKey(
            BCRYPT_AES_GCM_ALG_HANDLE,
            &mut h,
            null_mut(),
            0,
            KEY.as_ptr(),
            16,
            flags,
        )
    };
    (st, h)
}

fn info(nonce: &mut [u8; 12], tag: &mut [u8; 16]) -> BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
    let mut i: BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO = unsafe { std::mem::zeroed() };
    i.cbSize = std::mem::size_of::<BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO>() as u32;
    i.dwInfoVersion = BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION;
    i.pbNonce = nonce.as_mut_ptr();
    i.cbNonce = 12;
    i.pbTag = tag.as_mut_ptr();
    i.cbTag = 16;
    i
}

/// Encrypts MSG; returns (status, nonce buffer after the call, ciphertext, tag).
fn seal(
    k: BCRYPT_KEY_HANDLE,
    flags: u32,
    nonce_in: [u8; 12],
) -> (i32, [u8; 12], Vec<u8>, [u8; 16]) {
    let mut nonce = nonce_in;
    let mut tag = [0u8; 16];
    let i = info(&mut nonce, &mut tag);
    let mut ct = vec![0u8; MSG.len()];
    let mut got = 0u32;
    let st = unsafe {
        BCryptEncrypt(
            k,
            MSG.as_ptr(),
            MSG.len() as u32,
            &i as *const _ as *const c_void,
            null_mut(),
            0,
            ct.as_mut_ptr(),
            ct.len() as u32,
            &mut got,
            flags,
        )
    };
    (st, nonce, ct, tag)
}

fn open(nonce: [u8; 12], ct: &[u8], tag: [u8; 16]) -> (i32, Vec<u8>) {
    let (st, k) = key(0);
    assert_eq!(st, 0);
    let mut n = nonce;
    let mut t = tag;
    let i = info(&mut n, &mut t);
    let mut pt = vec![0u8; ct.len()];
    let mut got = 0u32;
    let st = unsafe {
        BCryptDecrypt(
            k,
            ct.as_ptr(),
            ct.len() as u32,
            &i as *const _ as *const c_void,
            null_mut(),
            0,
            pt.as_mut_ptr(),
            pt.len() as u32,
            &mut got,
            0,
        )
    };
    unsafe { BCryptDestroyKey(k) };
    (st, pt)
}

#[test]
fn module_generated_iv_probe() {
    let (st, k) = key(BCRYPT_GENERATE_IV);
    println!("GenerateSymmetricKey(GENERATE_IV) status = {st:#010x}");
    assert_eq!(st, 0, "key with BCRYPT_GENERATE_IV");

    // Ask the module for the IV: flag on the encrypt call, nonce buffer zeroed.
    let (st1, n1, ct1, tag1) = seal(k, BCRYPT_GENERATE_IV, [0; 12]);
    let (st2, n2, _, _) = seal(k, BCRYPT_GENERATE_IV, [0; 12]);
    println!("Encrypt(GENERATE_IV) #1 status = {st1:#010x}, nonce out = {n1:02x?}");
    println!("Encrypt(GENERATE_IV) #2 status = {st2:#010x}, nonce out = {n2:02x?}");

    // A caller-supplied IV on the same key, without the flag.
    let (st3, n3, _, _) = seal(k, 0, [1; 12]);
    println!(
        "Encrypt(no flag, caller IV) on GENERATE_IV key status = {st3:#010x}, nonce = {n3:02x?}"
    );

    if st1 == 0 {
        let (ost, pt) = open(n1, &ct1, tag1);
        println!(
            "Decrypt with returned nonce status = {ost:#010x}, round trip = {}",
            pt == MSG
        );
    }

    // A plain key (no flag) asked for a generated IV.
    let (st, k2) = key(0);
    assert_eq!(st, 0);
    let (st4, n4, _, _) = seal(k2, BCRYPT_GENERATE_IV, [0; 12]);
    println!("Encrypt(GENERATE_IV) on plain key status = {st4:#010x}, nonce = {n4:02x?}");
    unsafe {
        BCryptDestroyKey(k);
        BCryptDestroyKey(k2);
    }
    let _ = null::<u8>();
}

/// Records the pattern: one random 96-bit start per key, then +1 per encryption
/// (first byte least significant). Ten calls on each of two keys.
#[test]
fn module_generated_iv_pattern() {
    let mut starts = Vec::new();
    for _ in 0..2 {
        let (st, k) = key(BCRYPT_GENERATE_IV);
        assert_eq!(st, 0);
        let mut prev: Option<u128> = None;
        for call in 0..10 {
            let (st, n, ct, tag) = seal(k, BCRYPT_GENERATE_IV, [0; 12]);
            assert_eq!(st, 0);
            assert_eq!(open(n, &ct, tag).1, MSG, "round trip with the module's IV");
            let mut wide = [0u8; 16];
            wide[..12].copy_from_slice(&n);
            let v = u128::from_le_bytes(wide);
            if let Some(p) = prev {
                println!("call {call}: iv - previous = {}", v.wrapping_sub(p));
                assert_eq!(v.wrapping_sub(p), 1, "module IVs count up by one");
            } else {
                println!("first iv for this key = {n:02x?}");
                starts.push(v);
            }
            prev = Some(v);
        }
        unsafe { BCryptDestroyKey(k) };
    }
    assert_ne!(
        starts[0], starts[1],
        "each key starts from a fresh random IV"
    );
}
