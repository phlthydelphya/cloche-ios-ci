//! `tests/vectors/files/web.json` is written by the web client and
//! `engine.json` by this code; each side keeps a copy of both and must open
//! and rebuild both, byte for byte. To write engine.json again after a format
//! change: `FILE_VECTORS=write cargo test -p rustwinui-engine files::`, then
//! copy it to the Cloche repo's `client/src/meeting/files/vectors`.
//! `transfer.json` (web) and `transfer-engine.json` are the same for the file
//! hash.

use std::fmt::Write as _;

use base64::engine::general_purpose::STANDARD;
use cloche_primitives::{all_backends, backend};
use serde_json::json;

use super::*;

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors/files");

fn load(name: &str) -> Value {
    let text = std::fs::read_to_string(format!("{DIR}/{name}")).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn both() -> [(&'static str, Value); 2] {
    ["web.json", "engine.json"].map(|name| (name, load(name)))
}

fn hex(b: &[u8]) -> String {
    b.iter().fold(String::new(), |mut s, b| {
        write!(s, "{b:02x}").unwrap();
        s
    })
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap()
}

fn u(v: &Value, k: &str) -> u32 {
    v[k].as_u64().unwrap().try_into().unwrap()
}

fn list<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    let list = v[k].as_array().unwrap();
    assert!(!list.is_empty(), "{k}");
    list
}

fn padded(text: &str) -> Vec<u8> {
    let mut b = text.as_bytes().to_vec();
    b.resize(b.len().div_ceil(PAD_TO) * PAD_TO, b' ');
    b
}

fn test_id(from: u8) -> FileId {
    std::array::from_fn(|i| from + i as u8)
}

fn test_key(from: u8) -> FileKey {
    FileKey(Zeroizing::new(std::array::from_fn(|i| {
        from.wrapping_add(i as u8 * 5)
    })))
}

fn b64(b: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(b)
}

fn content(size: u32, seed: u32) -> Vec<u8> {
    (0..size)
        .map(|i| (i * 31 + (i >> 8) + seed) as u8)
        .collect()
}

/// The standard build's backend. A workspace-wide test run on Windows also carries the FIPS one,
/// which `backend()` then picks and which shares no files.
fn standard() -> &'static dyn Primitives {
    all_backends()
        .into_iter()
        .find(|p| allowed(*p))
        .expect("tests carry the standard backend")
}

/// A chunk's worth of `data`, empty past its end.
fn part(data: &[u8], idx: u32) -> &[u8] {
    let from = (idx as usize * CHUNK_BYTES).min(data.len());
    &data[from..(from + CHUNK_BYTES).min(data.len())]
}

fn seal_all(p: &dyn Primitives, fid: FileId, key: &FileKey, data: &[u8]) -> Vec<Vec<u8>> {
    let mut sealer = FileSealer::new(fid, data.len() as u32, key.clone()).unwrap();
    (0..sealer.count())
        .map(|i| sealer.seal(p, i, part(data, i)).unwrap())
        .collect()
}

/// An envelope as plain JSON, the same names in both languages.
fn fields(e: &FileEnvelope) -> Value {
    let fid = b64(e.fid());
    match e {
        FileEnvelope::Offer(o) => json!({
            "kind": "file-offer", "fid": fid, "name": o.name, "size": o.size, "mime": o.mime,
            "expiresMs": o.expires_ms,
            "drop": o.drop.map(|d| json!({ "id": b64(&d.id), "index": d.index, "count": d.count })),
        }),
        FileEnvelope::Accept { .. } => json!({ "kind": "file-accept", "fid": fid }),
        FileEnvelope::Decline { .. } => json!({ "kind": "file-decline", "fid": fid }),
        FileEnvelope::Key { key, .. } => {
            json!({ "kind": "file-key", "fid": fid, "key": hex(key.0.as_slice()) })
        }
        FileEnvelope::Cancel { why, .. } => {
            json!({ "kind": "file-cancel", "fid": fid, "why": why.as_str() })
        }
        FileEnvelope::Hash { hash, .. } => {
            json!({ "kind": "file-hash", "fid": fid, "hash": hex(&hash.0) })
        }
    }
}

fn offer() -> FileOffer {
    FileOffer {
        fid: test_id(10),
        name: "notes.txt".into(),
        size: 1234,
        mime: "text/plain".into(),
        expires_ms: OFFER_LIFETIME_MS,
        drop: None,
    }
}

fn make() -> Value {
    let p = standard();
    let place = |index, count| {
        Some(DropPlace {
            id: test_id(90),
            index,
            count,
        })
    };
    let mut envelopes: Vec<FileEnvelope> = [
        offer(),
        FileOffer {
            name: "a/b\\c\u{2067}d\t.md".into(),
            mime: "text/\u{0007}x".into(),
            ..offer()
        },
        FileOffer {
            name: format!("{}.{}", "é".repeat(140), "x".repeat(40)),
            size: MAX_FILE_TOGETHER,
            ..offer()
        },
        FileOffer {
            name: format!("a{}.html", "😀".repeat(90)),
            size: MAX_FILE_FREE + 1,
            mime: "\"".repeat(127),
            ..offer()
        },
        FileOffer {
            name: format!(".{}", "h".repeat(300)),
            size: 0,
            expires_ms: 1,
            drop: place(0, 2),
            ..offer()
        },
        FileOffer {
            drop: place(19, 20),
            ..offer()
        },
    ]
    .map(FileEnvelope::Offer)
    .into();
    envelopes.extend([
        FileEnvelope::Accept { fid: test_id(11) },
        FileEnvelope::Decline { fid: test_id(12) },
        FileEnvelope::Key {
            fid: test_id(13),
            key: test_key(201),
        },
    ]);
    envelopes.extend(CancelReason::ALL.map(|why| FileEnvelope::Cancel {
        fid: test_id(14),
        why,
    }));

    let good = json!({ "v": 2, "kind": "file-offer", "fid": b64(&test_id(10)), "name": "a", "size": 5,
        "mime": "", "n": 16, "cs": 65536, "exp": 1000 });
    let bad = |why: &str, field: &str, value: Value| {
        let mut e = good.clone();
        e[field] = value;
        json!({ "why": why, "text": e.to_string() })
    };
    let refused = vec![
        bad("a later version", "v", json!(3)),
        bad("addressed to nobody", "to", Value::Null),
        bad("no kind", "kind", Value::Null),
        bad("a fid of 17 bytes", "fid", json!(b64(&[1; 17]))),
        bad(
            "a fid with stray low bits",
            "fid",
            json!("AAAAAAAAAAAAAAAAAAAAAR"),
        ),
        bad("a name that is a number", "name", json!(5)),
        bad("this folder", "name", json!(".")),
        bad("a name over 255 bytes", "name", json!("é".repeat(128))),
        bad(
            "a size over every cap",
            "size",
            json!(MAX_FILE_TOGETHER + 1),
        ),
        bad("a size past any integer", "size", json!(1e300)),
        bad("a count for a larger file", "n", json!(32)),
        bad("a chunk size of zero", "cs", json!(0)),
        bad("a lifetime below zero", "exp", json!(-1)),
        bad("half a drop", "dn", json!(2)),
        json!({ "why": "a key in hex", "text": format!(
            r#"{{"v":2,"kind":"file-key","fid":"{}","key":"{}"}}"#, b64(&test_id(1)), hex(&[7; 32])) }),
        json!({ "why": "a reason in capitals", "text": format!(
            r#"{{"v":2,"kind":"file-cancel","fid":"{}","why":"OFF"}}"#, b64(&test_id(1))) }),
        json!({ "why": "something after the envelope", "text": format!("{good} x") }),
        json!({ "why": "nothing", "text": " " }),
    ];

    let files: Vec<Value> = [100_000, 65_536, 0, 1_900_000]
        .into_iter()
        .enumerate()
        .map(|(i, size)| {
            let (fid, key, seed) = (
                test_id(130 + i as u8),
                test_key(50 + i as u8),
                90 + i as u32,
            );
            let frames = seal_all(p, fid, &key, &content(size, seed));
            let mut file = json!({
                "fid": b64(&fid), "key": hex(key.0.as_slice()), "size": size, "seed": seed,
                "n": frames.len(),
                "chunks": frames.iter().map(|f| json!({
                    "header": hex(&f[..HEADER_BYTES]),
                    "tag": hex(&f[f.len() - GCM_TAG_LEN..]),
                    "sha256": hex(&p.sha256(f).unwrap()),
                })).collect::<Vec<_>>(),
            });
            if i == 0 {
                file["first"] = json!(STANDARD.encode(&frames[0]));
            }
            file
        })
        .collect();

    let names = [
        "\u{202E}gpj.exe",
        "a\nb",
        "C:\\x\\y",
        "/",
        "\u{FEFF}",
        "\u{3000}",
        ".. ",
        "né 名.txt",
        "\u{0085}",
    ]
    .map(|raw| json!({ "raw": raw, "clean": clean_file_name(raw) }));
    let counts = [
        1,
        65_537,
        1_048_575,
        2_097_152,
        MAX_FILE_FREE,
        MAX_FILE_FREE + 1,
        MAX_FILE_TOGETHER,
    ]
    .map(|size| json!({ "size": size, "n": chunk_count(size) }));

    json!({
        "notice": "Written by the engine. Test keys and made-up content only.",
        "names": names,
        "counts": counts,
        "envelopes": envelopes.iter().map(|e| {
            let bytes = e.build().unwrap();
            json!({
                "fields": fields(&FileEnvelope::parse(&bytes).unwrap()),
                "text": std::str::from_utf8(&bytes).unwrap().trim_end(),
                "length": bytes.len(),
            })
        }).collect::<Vec<_>>(),
        "refused": refused,
        "files": files,
    })
}

/// Plain ASCII, so no invisible character sits in the file.
fn written(v: &Value) -> String {
    let mut out = String::new();
    for c in serde_json::to_string_pretty(v).unwrap().chars() {
        if c < '\u{7F}' {
            out.push(c);
        } else {
            for unit in c.encode_utf16(&mut [0; 2]) {
                write!(out, "\\u{unit:04x}").unwrap();
            }
        }
    }
    out.push('\n');
    out
}

fn hash_of(p: &dyn Primitives, data: &[u8]) -> FileHash {
    let mut sealer = FileSealer::new(test_id(0), data.len() as u32, test_key(0)).unwrap();
    for i in 0..sealer.count() {
        assert_eq!(sealer.hash(p), None);
        sealer.seal(p, i, part(data, i)).unwrap();
    }
    sealer.hash(p).unwrap()
}

fn make_transfer() -> Value {
    let p = standard();
    let envelopes = [[0; 32], [0xFF; 32], std::array::from_fn(|i| i as u8 * 7)].map(|hash| {
        let e = FileEnvelope::Hash {
            fid: test_id(20),
            hash: FileHash(hash),
        };
        let bytes = e.build().unwrap();
        json!({
            "fields": fields(&e),
            "text": std::str::from_utf8(&bytes).unwrap().trim_end(),
            "length": bytes.len(),
        })
    });
    let good =
        json!({ "v": 2, "kind": "file-hash", "fid": b64(&test_id(20)), "hash": b64(&[5; 32]) });
    let bad = |why: &str, field: &str, value: Value| {
        let mut e = good.clone();
        e[field] = value;
        json!({ "why": why, "text": e.to_string() })
    };
    let refused = [
        bad("no hash", "hash", Value::Null),
        bad("a hash of 31 bytes", "hash", json!(b64(&[5; 31]))),
        bad("a hash of 33 bytes", "hash", json!(b64(&[5; 33]))),
        bad("a hash in hex", "hash", json!(hex(&[5; 32]))),
        bad(
            "a padded hash",
            "hash",
            json!(format!("{}=", b64(&[5; 32]))),
        ),
        bad(
            "a hash with stray low bits",
            "hash",
            json!(format!("{}B", "A".repeat(42))),
        ),
        bad("a short fid", "fid", json!(b64(&[1; 15]))),
        bad("addressed", "to", json!("x")),
        bad("an older version", "v", json!(1)),
    ];
    let hashes: Vec<Value> = [(0, 1), (1, 2), (65_536, 3), (100_000, 4), (1_048_577, 5)]
        .into_iter()
        .map(|(size, seed)| {
            let hash = hash_of(p, &content(size, seed));
            json!({ "size": size, "seed": seed, "n": chunk_count(size), "hash": hex(&hash.0) })
        })
        .collect();
    json!({
        "notice": "Written by the engine. Made-up content only.",
        "envelopes": envelopes,
        "refused": refused,
        "hashes": hashes,
    })
}

#[test]
fn engine_files_are_what_this_code_writes() {
    current("engine.json", &make());
    current("transfer-engine.json", &make_transfer());
}

fn current(name: &str, v: &Value) {
    let now = written(v);
    let path = format!("{DIR}/{name}");
    if std::env::var("FILE_VECTORS").as_deref() == Ok("write") {
        std::fs::write(&path, &now).unwrap();
    }
    // Git may hand Windows CRLF line ends.
    let kept = std::fs::read_to_string(&path).unwrap().replace('\r', "");
    assert!(kept == now, "{name} is out of date");
}

#[test]
fn vectors_names_and_chunk_counts() {
    for (source, v) in both() {
        for n in list(&v, "names") {
            assert_eq!(
                clean_file_name(s(n, "raw")).as_deref(),
                n["clean"].as_str(),
                "{source}"
            );
        }
        for c in list(&v, "counts") {
            assert_eq!(chunk_count(u(c, "size")), u(c, "n"), "{source}");
        }
    }
}

#[test]
fn vectors_envelopes_open_to_the_same_fields_and_build_to_the_same_bytes() {
    for (source, v) in both() {
        for e in list(&v, "envelopes") {
            let bytes = padded(s(e, "text"));
            assert_eq!(bytes.len(), u(e, "length") as usize, "{source}");
            let opened = FileEnvelope::parse(&bytes).unwrap();
            assert_eq!(fields(&opened), e["fields"], "{source}");
            assert_eq!(*opened.build().unwrap(), bytes, "{source}");
        }
    }
}

#[test]
fn vectors_refuses_what_a_receiver_must_drop() {
    for (source, v) in both() {
        for r in list(&v, "refused") {
            let got = FileEnvelope::parse(&padded(s(r, "text")));
            assert_eq!(got, None, "{source}: {}", s(r, "why"));
        }
    }
}

#[test]
fn vectors_chunks_seal_to_the_same_bytes_and_open_to_the_file() {
    for (source, v) in both() {
        assert!(list(&v, "files").iter().any(|f| f["first"].is_string()));
        for f in list(&v, "files") {
            let mut fid = [0; FID_BYTES];
            decode(s(f, "fid"), &mut fid).unwrap();
            let key = FileKey(Zeroizing::new(unhex(s(f, "key")).try_into().unwrap()));
            let data = content(u(f, "size"), u(f, "seed"));
            for p in all_backends().into_iter().filter(|p| allowed(*p)) {
                let mut frames = seal_all(p, fid, &key, &data);
                assert_eq!(frames.len(), u(f, "n") as usize);
                for (frame, c) in frames.iter().zip(list(f, "chunks")) {
                    assert_eq!(hex(&frame[..HEADER_BYTES]), s(c, "header"), "{source}");
                    assert_eq!(hex(&frame[FRAME_BYTES - GCM_TAG_LEN..]), s(c, "tag"));
                    assert_eq!(hex(&p.sha256(frame).unwrap()), s(c, "sha256"), "{source}");
                }
                if let Some(first) = f["first"].as_str() {
                    frames[0] = STANDARD.decode(first).unwrap(); // the other side's own bytes
                }
                let mut opener = FileOpener::new(fid, data.len() as u32, key.clone()).unwrap();
                let mut got = Vec::new();
                for frame in &frames {
                    got.extend_from_slice(&opener.open(p, frame).unwrap());
                }
                opener.check(p, &hash_of(p, &data)).unwrap();
                assert!(opener.done());
                assert!(got == data, "{source}");
            }
        }
    }
}

#[test]
fn vectors_acks() {
    for a in list(&load("transfer.json"), "acks") {
        let bytes = unhex(s(a, "hex"));
        let ack = FileAck::parse(&bytes).unwrap();
        let said = json!({
            "fid": b64(&ack.fid), "next": ack.next, "limit": ack.limit,
            "resend": ack.resend, "verified": ack.verified,
        });
        assert_eq!(said, a["fields"]);
        assert_eq!(ack.build().unwrap().as_slice(), bytes);
    }
}

#[test]
fn a_malformed_ack_is_dropped() {
    let ack = FileAck {
        fid: test_id(1),
        next: 5,
        limit: 5,
        resend: true,
        verified: true,
    };
    let good = ack.build().unwrap();
    assert_eq!(FileAck::parse(&good), Some(ack));
    assert_eq!(FileAck::parse(&good[..24]), None);
    assert_eq!(FileAck::parse(&[good.as_slice(), &[0]].concat()), None);
    let mut unknown_flag = good;
    unknown_flag[24] = 4;
    assert_eq!(FileAck::parse(&unknown_flag), None);
    let mut past_limit = good;
    past_limit[19] = 6;
    assert_eq!(FileAck::parse(&past_limit), None);
    assert_eq!(FileAck { next: 6, ..ack }.build(), None);
}

const SIZE: u32 = CHUNK_BYTES as u32 + 10;

fn pair() -> (FileSealer, FileOpener, Vec<u8>) {
    let (fid, key) = (
        random_id(standard()).unwrap(),
        FileKey::random(standard()).unwrap(),
    );
    (
        FileSealer::new(fid, SIZE, key.clone()).unwrap(),
        FileOpener::new(fid, SIZE, key).unwrap(),
        content(SIZE, 1),
    )
}

#[test]
fn a_chunk_goes_out_again_only_as_the_same_bytes() {
    let p = standard();
    let (mut sealer, _, data) = pair();
    let first = sealer.seal(p, 0, part(&data, 0)).unwrap();
    assert!(sealer.seal(p, 0, part(&data, 0)).unwrap() == first);
    let changed = vec![9; CHUNK_BYTES];
    assert_eq!(sealer.seal(p, 0, &changed), Err(Fault::Changed));
    assert_eq!(sealer.seal(p, 0, part(&data, 0)), Err(Fault::Closed));
}

#[test]
fn a_file_that_grew_or_shrank_closes_the_sealer() {
    let p = standard();
    let (mut sealer, _, data) = pair();
    assert_eq!(sealer.seal(p, 16, &[]), Err(Fault::Input));
    assert_eq!(sealer.seal(p, 1, &[1; 9]), Err(Fault::Changed));
    assert_eq!(sealer.seal(p, 0, part(&data, 0)), Err(Fault::Closed));
}

#[test]
fn a_wrong_chunk_closes_the_opener_for_good() {
    let p = standard();
    for spoil in ["repeat", "skip", "header", "body", "tag", "cut"] {
        let (mut sealer, mut opener, data) = pair();
        let sealed: Vec<_> = (0..3)
            .map(|i| sealer.seal(p, i, part(&data, i)).unwrap())
            .collect();
        assert!(*opener.open(p, &sealed[0]).unwrap() == part(&data, 0));
        let mut wrong = sealed[1].clone();
        match spoil {
            "repeat" => wrong.clone_from(&sealed[0]),
            "skip" => wrong.clone_from(&sealed[2]),
            "header" => wrong[HEADER_BYTES - 1] = 1, // says it is the last
            "body" => wrong[100] ^= 1,
            "tag" => wrong[FRAME_BYTES - 1] ^= 1,
            _ => wrong.truncate(FRAME_BYTES - 1),
        }
        assert_eq!(opener.open(p, &wrong), Err(Fault::Bad), "{spoil}");
        assert_eq!(opener.open(p, &sealed[1]), Err(Fault::Closed), "{spoil}");
        assert!(!opener.done());
    }
}

#[test]
fn another_key_file_or_length_opens_nothing() {
    let p = standard();
    let (fid, key) = (test_id(1), test_key(1));
    let data = content(SIZE, 1);
    let frame = &seal_all(p, fid, &key, &data)[0];
    let mut tries = [
        FileOpener::new(fid, SIZE, test_key(2)).unwrap(),
        FileOpener::new(test_id(2), SIZE, key.clone()).unwrap(),
        FileOpener::new(fid, 17 * CHUNK_BYTES as u32, key).unwrap(),
    ];
    for opener in &mut tries {
        assert_eq!(opener.open(p, frame), Err(Fault::Bad));
    }
    assert!(FileSealer::new(fid, MAX_FILE_TOGETHER + 1, test_key(1)).is_err());
}

#[test]
fn padding_that_is_not_zero_is_refused() {
    let p = standard();
    let (fid, key) = (test_id(1), test_key(1));
    let longer = seal_all(p, fid, &key, &vec![1; SIZE as usize + 1]); // same count, one byte more
    let mut opener = FileOpener::new(fid, SIZE, key).unwrap();
    opener.open(p, &longer[0]).unwrap();
    assert_eq!(opener.open(p, &longer[1]), Err(Fault::Bad));
}

#[test]
fn vectors_file_hashes() {
    for source in ["transfer.json", "transfer-engine.json"] {
        let v = load(source);
        for e in list(&v, "envelopes") {
            let bytes = padded(s(e, "text"));
            let opened = FileEnvelope::parse(&bytes).unwrap();
            assert_eq!(bytes.len(), u(e, "length") as usize);
            assert_eq!(fields(&opened), e["fields"], "{source}");
            assert_eq!(*opened.build().unwrap(), bytes);
        }
        for r in list(&v, "refused") {
            assert_eq!(
                FileEnvelope::parse(&padded(s(r, "text"))),
                None,
                "{}",
                s(r, "why")
            );
        }
        for h in list(&v, "hashes") {
            for p in all_backends().into_iter().filter(|p| allowed(*p)) {
                // Straight from the definition, not through the sealer.
                let mut data = content(u(h, "size"), u(h, "seed"));
                data.resize(u(h, "n") as usize * CHUNK_BYTES, 0);
                let leaves: Vec<u8> = data
                    .chunks(CHUNK_BYTES)
                    .flat_map(|c| p.sha256(c).unwrap())
                    .collect();
                assert_eq!(hex(&p.sha256(&leaves).unwrap()), s(h, "hash"));
                let ours = hash_of(p, &content(u(h, "size"), u(h, "seed")));
                assert_eq!(hex(&ours.0), s(h, "hash"), "{source}");
            }
        }
    }
}

#[test]
fn vectors_nonces() {
    for n in list(&load("transfer.json"), "nonces") {
        assert_eq!(hex(&nonce(u(n, "idx"))), s(n, "nonce"));
    }
}

#[test]
fn done_only_after_every_chunk_and_the_senders_hash() {
    let p = standard();
    let (mut sealer, mut opener, data) = pair();
    let hash = hash_of(p, &data);
    for i in 0..opener.count() {
        assert_eq!(opener.check(p, &hash), Err(Fault::Input)); // early: harmless
        opener
            .open(p, &sealer.seal(p, i, part(&data, i)).unwrap())
            .unwrap();
        assert!(!opener.done());
    }
    assert!(opener.all_here());
    opener.check(p, &sealer.hash(p).unwrap()).unwrap();
    assert!(opener.done());
    assert_eq!(opener.check(p, &hash), Err(Fault::Closed));
    // The relay's maxFileData, in base64.
    assert!(FRAME_BYTES.div_ceil(3) * 4 <= 96 * 1024);
}

#[test]
fn a_chunk_forged_by_another_accepter_fails_the_hash() {
    let p = standard();
    let (fid, key) = (test_id(1), test_key(1)); // every accepter holds this key
    let data = content(SIZE, 1);
    let mut forged = data.clone();
    forged[70] ^= 1;
    let mut frames = seal_all(p, fid, &key, &data);
    frames[0] = seal_all(p, fid, &key, &forged).swap_remove(0);
    let mut opener = FileOpener::new(fid, SIZE, key).unwrap();
    for frame in &frames {
        opener.open(p, frame).unwrap(); // the tags all pass
    }
    assert_eq!(opener.check(p, &hash_of(p, &data)), Err(Fault::Bad));
    assert!(!opener.done());
    assert_eq!(opener.check(p, &hash_of(p, &data)), Err(Fault::Closed));
}

#[test]
fn nothing_opens_after_the_last_chunk_and_a_changed_file_has_no_hash() {
    let p = standard();
    let (mut sealer, mut opener, data) = pair();
    let mut last = Vec::new();
    for i in 0..sealer.count() {
        last = sealer.seal(p, i, part(&data, i)).unwrap();
        opener.open(p, &last).unwrap();
    }
    assert_eq!(opener.open(p, &last), Err(Fault::Bad));
    assert_eq!(sealer.seal(p, 0, &[9; CHUNK_BYTES]), Err(Fault::Changed));
    assert_eq!(sealer.hash(p), None);
}

#[test]
fn offers_fit_the_room() {
    let sized = |size| FileOffer { size, ..offer() };
    assert!(sized(MAX_FILE_FREE).fits_room(false));
    assert!(!sized(MAX_FILE_FREE + 1).fits_room(false));
    assert!(sized(MAX_FILE_TOGETHER).fits_room(true));
    let dropped = FileOffer {
        drop: Some(DropPlace {
            id: test_id(3),
            index: 0,
            count: 2,
        }),
        ..offer()
    };
    assert!(!dropped.fits_room(false));
    assert!(dropped.fits_room(true));
    assert!(FileEnvelope::Offer(sized(MAX_FILE_TOGETHER + 1))
        .build()
        .is_none());
}

#[test]
fn a_key_is_never_printed() {
    let e = FileEnvelope::Key {
        fid: test_id(0),
        key: test_key(0),
    };
    assert!(format!("{e:?}").contains("FileKey(..)"));
}

/// The ordinary backend, saying it is a validated module as the FIPS build's does.
struct Validated;

impl Primitives for Validated {
    fn name(&self) -> &'static str {
        "validated"
    }
    fn validated(&self) -> bool {
        true
    }
    fn sha256(&self, data: &[u8]) -> cloche_primitives::Result<[u8; SHA256_LEN]> {
        standard().sha256(data)
    }
    fn hmac_sha256(&self, key: &[u8], data: &[u8]) -> cloche_primitives::Result<[u8; SHA256_LEN]> {
        standard().hmac_sha256(key, data)
    }
    fn hkdf_sha256(
        &self,
        salt: &[u8],
        ikm: &[u8],
        info: &[u8],
        out: &mut [u8],
    ) -> cloche_primitives::Result<()> {
        standard().hkdf_sha256(salt, ikm, info, out)
    }
    fn aes_gcm_seal(
        &self,
        key: &[u8],
        nonce: &[u8; GCM_NONCE_LEN],
        aad: &[u8],
        plaintext: &[u8],
    ) -> cloche_primitives::Result<Vec<u8>> {
        standard().aes_gcm_seal(key, nonce, aad, plaintext)
    }
    fn aes_gcm_open(
        &self,
        key: &[u8],
        nonce: &[u8; GCM_NONCE_LEN],
        aad: &[u8],
        sealed: &[u8],
    ) -> cloche_primitives::Result<Zeroizing<Vec<u8>>> {
        standard().aes_gcm_open(key, nonce, aad, sealed)
    }
    fn random(&self, buf: &mut [u8]) -> cloche_primitives::Result<()> {
        standard().random(buf)
    }
}

#[test]
fn a_fips_build_seals_and_opens_nothing() {
    assert!(allowed(backend()) != backend().validated());
    assert!(!allowed(&Validated));
    let (fid, key) = (test_id(1), test_key(2));
    let mut sealer = FileSealer::new(fid, 3, key.clone()).unwrap();
    assert_eq!(sealer.seal(&Validated, 0, b"abc"), Err(Fault::Fips));
    if allowed(backend()) {
        let frame = FileSealer::new(fid, 3, key.clone())
            .unwrap()
            .seal(backend(), 0, b"abc")
            .unwrap();
        let mut opener = FileOpener::new(fid, 3, key).unwrap();
        assert_eq!(opener.open(&Validated, &frame), Err(Fault::Fips));
        assert_eq!(opener.open(backend(), &frame), Err(Fault::Closed));
    }
}

#[test]
fn a_file_id_reads_back_from_its_text() {
    let fid = test_id(7);
    assert_eq!(fid_from_text(&fid_text(&fid)), Some(fid));
    assert_eq!(fid_from_text("short"), None);
}
