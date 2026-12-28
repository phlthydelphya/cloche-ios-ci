//! DER framing for ECDSA signatures: SEQUENCE { INTEGER r, INTEGER s }.
//! MLS (RFC 9420 §5.1.2) carries ECDSA signatures as DER; CNG uses raw r||s.

use crate::error::{Error, Result};

const SCALAR: usize = 32;

/// raw r||s (64 bytes) to DER.
pub(crate) fn encode(raw: &[u8; 2 * SCALAR]) -> Vec<u8> {
    let r = int(&raw[..SCALAR]);
    let s = int(&raw[SCALAR..]);
    let body = r.len() + s.len();
    let mut out = Vec::with_capacity(2 + body);
    out.push(0x30);
    out.push(body as u8); // at most 2 * (2 + 33) = 70: short form
    out.extend_from_slice(&r);
    out.extend_from_slice(&s);
    out
}

fn int(mut v: &[u8]) -> Vec<u8> {
    while v.len() > 1 && v[0] == 0 {
        v = &v[1..];
    }
    let pad = v[0] & 0x80 != 0;
    let mut out = Vec::with_capacity(3 + v.len());
    out.push(0x02);
    out.push((v.len() + usize::from(pad)) as u8);
    if pad {
        out.push(0);
    }
    out.extend_from_slice(v);
    out
}

/// Strict DER to raw r||s. Rejects non-minimal or trailing bytes.
pub(crate) fn decode(der: &[u8]) -> Result<[u8; 2 * SCALAR]> {
    let bad = Error::InvalidInput("ECDSA signature is not strict DER");
    let [0x30, len, rest @ ..] = der else {
        return Err(bad);
    };
    if *len as usize != rest.len() || *len >= 0x80 {
        return Err(bad);
    }
    let (r, rest) = read_int(rest)?;
    let (s, rest) = read_int(rest)?;
    if !rest.is_empty() {
        return Err(bad);
    }
    let mut raw = [0u8; 2 * SCALAR];
    raw[SCALAR - r.len()..SCALAR].copy_from_slice(r);
    raw[2 * SCALAR - s.len()..].copy_from_slice(s);
    Ok(raw)
}

fn read_int(b: &[u8]) -> Result<(&[u8], &[u8])> {
    let bad = Error::InvalidInput("ECDSA signature is not strict DER");
    let [0x02, len, rest @ ..] = b else {
        return Err(bad);
    };
    let len = *len as usize;
    if len == 0 || len > SCALAR + 1 || rest.len() < len {
        return Err(bad);
    }
    let (v, rest) = rest.split_at(len);
    if v[0] & 0x80 != 0 {
        return Err(bad); // negative
    }
    if v.len() > 1 && v[0] == 0 && v[1] & 0x80 == 0 {
        return Err(bad); // non-minimal
    }
    let v = if v[0] == 0 && v.len() > 1 { &v[1..] } else { v };
    if v.len() > SCALAR {
        return Err(bad);
    }
    Ok((v, rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_with_high_bits_and_leading_zeros() {
        let mut raw = [0u8; 64];
        raw[0] = 0x80; // r needs a pad byte
        raw[63] = 0x01; // s is tiny
        let der = encode(&raw);
        assert_eq!(decode(&der).unwrap(), raw);
    }

    #[test]
    fn rejects_trailing_and_non_minimal() {
        let raw = [0x11u8; 64];
        let mut der = encode(&raw);
        der.push(0);
        assert!(decode(&der).is_err());
        assert!(decode(&[0x30, 0x06, 0x02, 0x01, 0x00, 0x02, 0x02, 0x00, 0x01]).is_err());
    }
}
