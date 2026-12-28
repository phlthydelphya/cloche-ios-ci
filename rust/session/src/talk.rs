//! What members say to each other inside the room's MLS group, byte for byte
//! as the web client says it: `client/src/meeting/chat/chatEnvelope.ts` (group
//! messages, hands, reactions) and app.js `peerEnvelope` (each member's camera
//! and mic, the host's names and its [`Switches`]) and `VERIFY_ASK`. Every kind is the same
//! `v: 2` JSON padded with spaces to a multiple of 256 bytes, so the relay
//! cannot tell a message from a hand. Pure functions: no MLS, no network.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::{json, Value};

pub use rustwinui_engine::text::neutralise_name;

/// chatEnvelope.ts MAX_BODY_BYTES.
pub const MAX_BODY_BYTES: usize = 4096;
/// chatEnvelope.ts MAX_NAME_BYTES.
pub const MAX_NAME_BYTES: usize = 64;
/// chatEnvelope.ts MAX_PLAINTEXT: the largest padded envelope a client seals.
pub const MAX_PLAINTEXT: usize = 4608;
const PAD_TO: usize = 256;
/// chatEnvelope.ts REACTIONS: the only reactions a client sends or shows.
pub const REACTIONS: [&str; 4] = ["👍", "👏", "❤️", "😂"];
/// The seat tones a member may say for itself (the pantry's seat swatches):
/// the circle others see in its seat while its camera rests. Anything else a
/// member says is ignored, so a newer client's tone reads as none.
pub const TONES: [&str; 7] = [
    "saffron",
    "terracotta",
    "fig",
    "blueberry",
    "mint-tea",
    "pistachio",
    "oat",
];
/// app.js VERIFY_ASK: the host asks everyone to compare the room code. Sent unpadded.
pub(crate) const VERIFY_ASK: &str = r#"{"v":2,"kind":"verify"}"#;
/// app.js VERIFY_BYTES: the room code reads this much of the epoch authenticator.
const VERIFY_BYTES: usize = 20;

/// One thing a member said, as a receiver reads it.
#[derive(Debug, Clone, PartialEq)]
pub enum Said {
    /// A group message. `ts` is the sender's clock (NaN when it sent none);
    /// `name` is the name it claims, never the one the host vouches for.
    Message {
        id: String,
        ts: f64,
        body: String,
        name: Option<String>,
    },
    Hand(bool),
    /// One of [`REACTIONS`].
    Reaction(&'static str),
    /// The sender's camera and mic (`None`: a client from before the mic was
    /// said), and the names the host let people in with, already cleaned.
    State {
        camera: bool,
        mic: Option<bool>,
        /// One of [`TONES`]; None when the sender said none, or one this
        /// client does not know.
        tone: Option<&'static str>,
        names: Option<BTreeMap<String, String>>,
        /// The sender stepped out of the call's sound (`audio: false`).
        away: bool,
        /// The host's meeting notes switch. Read only from the host MLS
        /// proves ([`parse`]'s `from_host`); None from anyone else, and from a
        /// host that said nothing or something other than true or false.
        notes: Option<bool>,
        /// The host asks every device to keep the room off captures. Read as
        /// `notes` is, only from the host MLS proves.
        capture: Option<bool>,
        /// The host's file sharing switch, the same way.
        files: Option<bool>,
    },
    VerifyAsk,
}

/// What only the host says in its state, on or off each time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Switches {
    /// Meeting notes.
    pub notes: bool,
    /// Screen capture deterrence (`captureDeterrence`).
    pub capture: bool,
    /// File sharing (`fileShare`), said in free rooms too; None when the
    /// server has none.
    pub files: Option<bool>,
}

fn utf8_len(s: &str) -> usize {
    s.len()
}

/// JavaScript's `String.prototype.trim` set: White_Space plus U+FEFF.
fn is_blank(s: &str) -> bool {
    s.chars().all(|c| c.is_whitespace() || c == '\u{FEFF}')
}

fn body_bad(c: char) -> bool {
    matches!(c,
        '\u{0000}'..='\u{0009}' | '\u{000B}'..='\u{001F}' | '\u{007F}'..='\u{009F}'
        | '\u{061C}' | '\u{200B}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}'
        | '\u{2060}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
}

/// Controls, bidi overrides and invisible characters become U+FFFD; line
/// breaks stay (chatEnvelope.ts `neutraliseBody`).
pub fn neutralise_body(s: &str) -> String {
    s.chars()
        .map(|c| if body_bad(c) { '\u{FFFD}' } else { c })
        .collect()
}

/// The longest prefix of a name, by whole code points, that fits MAX_NAME_BYTES.
fn fit_name(name: &str) -> &str {
    let mut end = 0;
    for (i, c) in name.char_indices() {
        if i + c.len_utf8() > MAX_NAME_BYTES {
            break;
        }
        end = i + c.len_utf8();
    }
    &name[..end]
}

/// Pads with JSON whitespace to a multiple of 256; None past MAX_PLAINTEXT.
fn pad(raw: Vec<u8>) -> Option<Vec<u8>> {
    let size = raw.len().div_ceil(PAD_TO) * PAD_TO;
    if size > MAX_PLAINTEXT {
        return None;
    }
    let mut out = raw;
    out.resize(size, b' ');
    Some(out)
}

/// The JSON text of one envelope. Fields go out in declaration order, as
/// `JSON.stringify` writes the web's object literals.
fn text(value: &impl Serialize) -> Vec<u8> {
    serde_json::to_vec(value).unwrap_or_default()
}

#[derive(Serialize)]
struct MessageOut<'a> {
    v: u8,
    id: &'a str,
    ts: u64,
    kind: &'static str,
    body: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<&'a str>,
}

#[derive(Serialize)]
struct HandOut {
    v: u8,
    kind: &'static str,
    raised: bool,
}

#[derive(Serialize)]
struct ReactOut {
    v: u8,
    kind: &'static str,
    emoji: &'static str,
}

#[derive(Serialize)]
struct StateOut<'a> {
    v: u8,
    kind: &'static str,
    camera: bool,
    mic: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    tone: Option<&'static str>,
    /// `false` while away from the sound, else left out (app.js `announceSelf`).
    #[serde(skip_serializing_if = "Option::is_none")]
    audio: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    names: Option<&'a BTreeMap<String, String>>,
    /// The host's meeting notes switch, on or off; a non-host leaves it out.
    #[serde(skip_serializing_if = "Option::is_none")]
    notes: Option<bool>,
    /// Its capture deterrence switch, the same way.
    #[serde(rename = "captureDeterrence", skip_serializing_if = "Option::is_none")]
    capture: Option<bool>,
    /// Its file sharing switch, when its server has file sharing.
    #[serde(rename = "fileShare", skip_serializing_if = "Option::is_none")]
    files: Option<bool>,
}

/// A group message (`buildGroupEnvelope`); None when it can't go out at this
/// size. `body` and `name` should already be neutralised.
pub fn message(id: &str, ts: u64, body: &str, name: Option<&str>) -> Option<Vec<u8>> {
    if is_blank(body) || utf8_len(body) > MAX_BODY_BYTES {
        return None;
    }
    let name = name.map(fit_name).filter(|n| !n.is_empty());
    pad(text(&MessageOut {
        v: 2,
        id,
        ts,
        kind: "msg",
        body,
        name,
    }))
}

/// A raised or lowered hand (`buildSignalEnvelope`).
pub fn hand(raised: bool) -> Vec<u8> {
    pad(text(&HandOut {
        v: 2,
        kind: "hand",
        raised,
    }))
    .unwrap_or_default()
}

/// One reaction; None for anything not in [`REACTIONS`].
pub fn reaction(emoji: &str) -> Option<Vec<u8>> {
    let emoji = *REACTIONS.iter().find(|r| **r == emoji)?;
    pad(text(&ReactOut {
        v: 2,
        kind: "react",
        emoji,
    }))
}

/// The sender's camera and mic (app.js `peerEnvelope`), its seat tone (one of
/// [`TONES`], else left out), `audio: false` while `away` from the sound,
/// the host's names when given, and the host's [`Switches`] (`Some`
/// from the host, always; `None` from anyone else); None when too big, so the
/// caller can try without names. The names' order is the map's; receivers
/// read them as a set.
pub fn state(
    camera: bool,
    mic: bool,
    tone: Option<&str>,
    away: bool,
    names: Option<&BTreeMap<String, String>>,
    switches: Option<Switches>,
) -> Option<Vec<u8>> {
    pad(text(&StateOut {
        v: 2,
        kind: "state",
        camera,
        mic,
        tone: tone.and_then(known_tone),
        audio: away.then_some(false),
        names,
        notes: switches.map(|s| s.notes),
        capture: switches.map(|s| s.capture),
        files: switches.and_then(|s| s.files),
    }))
}

/// [`TONES`]' own copy of `tone`, if it is one.
pub fn known_tone(tone: &str) -> Option<&'static str> {
    TONES.iter().copied().find(|t| *t == tone)
}

fn member_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Reads one opened application message. Anything malformed, oversize, of
/// an unknown kind, or carrying `to` is None and is dropped. `from_host`:
/// MLS proves the sender is the member the group's `latch_host` names, the
/// only one whose [`Switches`] are read.
pub fn parse(data: &[u8], from_host: bool) -> Option<Said> {
    if data == VERIFY_ASK.as_bytes() {
        return Some(Said::VerifyAsk);
    }
    if data.len() > MAX_PLAINTEXT {
        return None;
    }
    let text = std::str::from_utf8(data).ok()?;
    let Value::Object(e) = serde_json::from_str::<Value>(text).ok()? else {
        return None;
    };
    if e.get("v") != Some(&json!(2)) || e.contains_key("to") {
        return None;
    }
    match e.get("kind").and_then(Value::as_str)? {
        "msg" => {
            let id = e.get("id")?.as_str()?;
            // JavaScript's length counts UTF-16 units.
            if id.is_empty() || id.encode_utf16().count() > 64 {
                return None;
            }
            let body = e.get("body")?.as_str()?;
            if is_blank(body) || utf8_len(body) > MAX_BODY_BYTES {
                return None;
            }
            let name = match e.get("name") {
                None => None,
                Some(Value::String(n)) if utf8_len(n) <= MAX_NAME_BYTES => Some(n.clone()),
                Some(_) => return None,
            };
            let ts = e.get("ts").and_then(Value::as_f64).unwrap_or(f64::NAN);
            Some(Said::Message {
                id: id.to_owned(),
                ts,
                body: body.to_owned(),
                name,
            })
        }
        "hand" => Some(Said::Hand(e.get("raised")?.as_bool()?)),
        "react" => {
            let emoji = e.get("emoji")?.as_str()?;
            REACTIONS
                .iter()
                .find(|r| **r == emoji)
                .map(|r| Said::Reaction(r))
        }
        "state" => {
            let camera = e.get("camera")?.as_bool()?;
            let mic = e.get("mic").and_then(Value::as_bool);
            let names = match e.get("names") {
                None => None,
                Some(Value::Object(m)) => Some(
                    m.iter()
                        .filter_map(|(id, name)| {
                            let name = name.as_str()?;
                            (member_id(id) && !name.is_empty() && utf8_len(name) <= MAX_NAME_BYTES)
                                .then(|| (id.clone(), neutralise_name(name)))
                        })
                        .collect(),
                ),
                Some(_) => return None,
            };
            // A tone is extra: an unknown or malformed one is dropped, never the state.
            let tone = e.get("tone").and_then(Value::as_str).and_then(known_tone);
            // Only `audio: false` says the member left the sound; anything else says nothing.
            let away = e.get("audio").and_then(Value::as_bool) == Some(false);
            let switch = |name| e.get(name).and_then(Value::as_bool).filter(|_| from_host);
            Some(Said::State {
                camera,
                mic,
                tone,
                names,
                away,
                notes: switch("notes"),
                capture: switch("captureDeterrence"),
                files: switch("fileShare"),
            })
        }
        _ => None,
    }
}

/// The room code (app.js `verifyCode`): four groups of five digits from the
/// epoch authenticator, compared aloud. None for a short authenticator.
pub fn room_code(authenticator: &[u8]) -> Option<String> {
    if authenticator.len() < VERIFY_BYTES {
        return None;
    }
    let groups: Vec<String> = authenticator[..VERIFY_BYTES]
        .chunks(5)
        .map(|c| {
            let n = c.iter().fold(0u64, |n, b| n * 256 + u64::from(*b));
            format!("{:05}", n % 100_000)
        })
        .collect();
    Some(groups.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A message from anyone but the host.
    fn parse(data: &[u8]) -> Option<Said> {
        super::parse(data, false)
    }

    fn s(bytes: &[u8]) -> &str {
        std::str::from_utf8(bytes).unwrap().trim_end()
    }

    #[test]
    fn envelopes_are_written_as_the_web_writes_them() {
        let m = message("abc", 1_700_000_000_000, "hi\nthere", Some("Ama")).unwrap();
        assert_eq!(m.len(), 256);
        assert_eq!(
            s(&m),
            r#"{"v":2,"id":"abc","ts":1700000000000,"kind":"msg","body":"hi\nthere","name":"Ama"}"#
        );
        assert_eq!(
            s(&message("abc", 1, "hi", None).unwrap()),
            r#"{"v":2,"id":"abc","ts":1,"kind":"msg","body":"hi"}"#
        );
        assert_eq!(s(&hand(true)), r#"{"v":2,"kind":"hand","raised":true}"#);
        assert_eq!(hand(false).len(), 256);
        assert_eq!(
            s(&reaction("❤️").unwrap()),
            r#"{"v":2,"kind":"react","emoji":"❤️"}"#
        );
        assert_eq!(
            s(&state(true, false, None, false, None, None).unwrap()),
            r#"{"v":2,"kind":"state","camera":true,"mic":false}"#
        );
        let names = BTreeMap::from([("a1".to_owned(), "Ama".to_owned())]);
        assert_eq!(
            s(&state(false, true, None, false, Some(&names), None).unwrap()),
            r#"{"v":2,"kind":"state","camera":false,"mic":true,"names":{"a1":"Ama"}}"#
        );
        assert_eq!(
            s(&state(true, true, Some("mint-tea"), false, None, None).unwrap()),
            r#"{"v":2,"kind":"state","camera":true,"mic":true,"tone":"mint-tea"}"#
        );
        assert_eq!(
            s(&state(true, true, Some("chartreuse"), false, None, None).unwrap()),
            r#"{"v":2,"kind":"state","camera":true,"mic":true}"#,
            "a tone not in TONES is left out"
        );
        // app.js peerEnvelope: `audio: false` after the mic, before the names.
        assert_eq!(
            s(&state(false, false, None, true, Some(&names), None).unwrap()),
            r#"{"v":2,"kind":"state","camera":false,"mic":false,"audio":false,"names":{"a1":"Ama"}}"#
        );
    }

    #[test]
    fn only_the_host_says_meeting_notes_and_only_true_or_false() {
        let notes = |raw: &str, from_host| match super::parse(raw.as_bytes(), from_host) {
            Some(Said::State { notes, camera, .. }) => {
                assert!(camera, "the switch never drops the state");
                notes
            }
            other => panic!("{raw}: {other:?}"),
        };
        let on = r#"{"v":2,"kind":"state","camera":true,"notes":true}"#;
        assert_eq!(notes(on, true), Some(true));
        assert_eq!(notes(on, false), None, "anyone else's is dropped");
        assert_eq!(
            notes(
                r#"{"v":2,"kind":"state","camera":true,"notes":false}"#,
                true
            ),
            Some(false)
        );
        assert_eq!(
            notes(r#"{"v":2,"kind":"state","camera":true,"notes":1}"#, true),
            None
        );
        assert_eq!(notes(r#"{"v":2,"kind":"state","camera":true}"#, true), None);
        // app.js peerEnvelope: the switch goes last, after the names.
        let names = BTreeMap::from([("a1".to_owned(), "Ama".to_owned())]);
        assert_eq!(
            s(&state(
                true,
                false,
                None,
                false,
                Some(&names),
                Some(switches(true, false))
            )
            .unwrap()),
            r#"{"v":2,"kind":"state","camera":true,"mic":false,"names":{"a1":"Ama"},"notes":true,"captureDeterrence":false}"#
        );
        assert_eq!(
            s(&state(true, false, None, false, None, Some(switches(false, true))).unwrap()),
            r#"{"v":2,"kind":"state","camera":true,"mic":false,"notes":false,"captureDeterrence":true}"#
        );
    }

    fn switches(notes: bool, capture: bool) -> Switches {
        Switches {
            notes,
            capture,
            files: None,
        }
    }

    #[test]
    fn only_the_host_says_capture_deterrence_and_only_true_or_false() {
        let capture = |raw: &str, from_host| match super::parse(raw.as_bytes(), from_host) {
            Some(Said::State {
                capture, camera, ..
            }) => {
                assert!(camera, "the switch never drops the state");
                capture
            }
            other => panic!("{raw}: {other:?}"),
        };
        let on = r#"{"v":2,"kind":"state","camera":true,"captureDeterrence":true}"#;
        assert_eq!(capture(on, true), Some(true));
        assert_eq!(capture(on, false), None, "anyone else's is dropped");
        let off = r#"{"v":2,"kind":"state","camera":true,"captureDeterrence":false}"#;
        assert_eq!(capture(off, true), Some(false));
        for odd in ["1", "\"true\"", "null", "{}"] {
            let raw =
                format!(r#"{{"v":2,"kind":"state","camera":true,"captureDeterrence":{odd}}}"#);
            assert_eq!(capture(&raw, true), None, "{odd}");
        }
        let without = r#"{"v":2,"kind":"state","camera":true,"notes":true}"#;
        assert_eq!(capture(without, true), None, "an older host says nothing");
    }

    #[test]
    fn only_audio_false_says_away() {
        let away = |raw: &str| match parse(raw.as_bytes()) {
            Some(Said::State { away, .. }) => away,
            other => panic!("{raw}: {other:?}"),
        };
        assert!(away(
            r#"{"v":2,"kind":"state","camera":true,"mic":false,"audio":false}"#
        ));
        assert!(!away(
            r#"{"v":2,"kind":"state","camera":true,"audio":true}"#
        ));
        assert!(!away(r#"{"v":2,"kind":"state","camera":true,"audio":0}"#));
        assert!(!away(r#"{"v":2,"kind":"state","camera":true}"#));
    }

    #[test]
    fn a_seat_tone_is_read_when_known_and_never_drops_the_state() {
        let tone = |raw: &str| match parse(raw.as_bytes()) {
            Some(Said::State { tone, camera, .. }) => {
                assert!(camera);
                tone
            }
            other => panic!("{raw}: {other:?}"),
        };
        assert_eq!(
            tone(r#"{"v":2,"kind":"state","camera":true,"tone":"fig"}"#),
            Some("fig")
        );
        assert_eq!(
            tone(r#"{"v":2,"kind":"state","camera":true,"tone":"chartreuse"}"#),
            None
        );
        assert_eq!(
            tone(r#"{"v":2,"kind":"state","camera":true,"tone":7}"#),
            None
        );
        assert_eq!(tone(r#"{"v":2,"kind":"state","camera":true}"#), None);
    }

    #[test]
    fn sizes_are_bounded() {
        assert!(message("x", 1, "   ", None).is_none(), "blank");
        assert!(
            message("x", 1, "\u{FEFF}", None).is_none(),
            "JS trim drops U+FEFF"
        );
        assert!(message("x", 1, &"a".repeat(MAX_BODY_BYTES + 1), None).is_none());
        let big = message("x", 1, &"a".repeat(MAX_BODY_BYTES), None).unwrap();
        assert!(big.len() <= MAX_PLAINTEXT && big.len().is_multiple_of(256));
        let long_name = "é".repeat(40); // 80 bytes: cut to 32 code points
        let m = message("x", 1, "hi", Some(&long_name)).unwrap();
        assert!(s(&m).contains(&format!(r#""name":"{}""#, "é".repeat(32))));
        assert!(reaction("🔥").is_none());
    }

    #[test]
    fn receivers_read_only_what_they_understand() {
        for kind in [
            message("i1", 5, "hey", Some("Bo")).unwrap(),
            hand(true),
            reaction("👏").unwrap(),
        ] {
            assert!(parse(&kind).is_some());
        }
        assert_eq!(
            parse(&message("i1", 5, "hey", Some("Bo")).unwrap()),
            Some(Said::Message {
                id: "i1".into(),
                ts: 5.0,
                body: "hey".into(),
                name: Some("Bo".into())
            })
        );
        assert_eq!(parse(&hand(false)), Some(Said::Hand(false)));
        assert_eq!(parse(&reaction("😂").unwrap()), Some(Said::Reaction("😂")));
        assert_eq!(parse(VERIFY_ASK.as_bytes()), Some(Said::VerifyAsk));
        let dropped: [&str; 11] = [
            r#"{"v":1,"kind":"hand","raised":true}"#,
            r#"{"v":2,"kind":"hand","raised":"yes"}"#,
            r#"{"v":2,"kind":"react","emoji":"🔥"}"#,
            r#"{"v":2,"kind":"msg","id":"","body":"x"}"#,
            r#"{"v":2,"kind":"msg","id":"a","body":"  "}"#,
            r#"{"v":2,"kind":"msg","id":"a","body":"x","name":7}"#,
            r#"{"v":2,"kind":"msg","id":"a","body":"x","to":"b"}"#,
            r#"{"v":2,"kind":"state","camera":"on"}"#,
            r#"{"v":2,"kind":"state","camera":true,"names":[]}"#,
            r#"{"v":2,"kind":"poll"}"#,
            "[1,2]",
        ];
        for d in dropped {
            assert_eq!(parse(d.as_bytes()), None, "{d}");
        }
        assert_eq!(parse(&[0xff, 0xfe]), None, "not UTF-8");
        assert_eq!(parse(&vec![b' '; MAX_PLAINTEXT + 1]), None);
        let id65 = "a".repeat(65);
        assert_eq!(
            parse(format!(r#"{{"v":2,"kind":"msg","id":"{id65}","body":"x"}}"#).as_bytes()),
            None
        );
        // No ts reads as NaN, as `typeof e.ts === 'number' ? e.ts : NaN`.
        match parse(br#"{"v":2,"kind":"msg","id":"a","body":"x"}"#) {
            Some(Said::Message { ts, .. }) => assert!(ts.is_nan()),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn state_keeps_good_names_and_cleans_them() {
        let raw = concat!(
            r#"{"v":2,"kind":"state","camera":true,"names":{"a1":"Ama"#,
            "\\u202e",
            r#"","bad id":"X","b2":"","c3":"Cy"}}"#
        )
        .as_bytes();
        let Some(Said::State {
            camera, mic, names, ..
        }) = parse(raw)
        else {
            panic!()
        };
        assert!(camera);
        assert_eq!(mic, None, "an older client says no mic");
        let names = names.unwrap();
        assert_eq!(names.get("a1").map(String::as_str), Some("Ama\u{FFFD}"));
        assert_eq!(names.get("c3").map(String::as_str), Some("Cy"));
        assert_eq!(names.len(), 2);
    }

    #[test]
    fn text_is_neutralised_as_the_web_does() {
        assert_eq!(
            neutralise_body("a\u{202E}b\nc\u{0007}"),
            "a\u{FFFD}b\nc\u{FFFD}"
        );
        assert_eq!(neutralise_name("a\nb\u{200D}c"), "a\u{FFFD}b\u{FFFD}c");
        assert_eq!(
            neutralise_body("a\u{200D}b"),
            "a\u{200D}b",
            "joiners stay in a body (emoji)"
        );
    }

    #[test]
    fn room_code_is_four_groups_of_five_digits() {
        assert_eq!(
            room_code(&[0u8; 20]).as_deref(),
            Some("00000 00000 00000 00000")
        );
        // 5 bytes of 0xff = 2^40 - 1 = 1099511627775; mod 100000 = 27775.
        let code = room_code(&[0xffu8; 32]).unwrap();
        assert_eq!(code, "27775 27775 27775 27775");
        assert_eq!(room_code(&[1u8; 19]), None);
    }
}
