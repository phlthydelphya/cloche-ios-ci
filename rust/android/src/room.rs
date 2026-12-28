//! Room events as one string each, for `Listener.onRoom` (`RoomEvent.kt`
//! reads them; change both together). Fields are split by U+001F, and a
//! person's fields by U+001E. Neither can occur inside a field: the engine
//! turns every C0 control in a name or a message into U+FFFD, keeping only a
//! body's line feeds. An absent name or state is an empty field.

use cloche_session::files::{fid_text, FileBlock, FileEvent, FileProblem};
use cloche_session::{
    DoorCount, InviteLink, MyShare, OffBy, Peephole, Person, Refusal, RoomEvent, Waiting,
};
use rustwinui_engine::protocol::b64;

use crate::rule;

pub const FIELD: char = '\u{1F}';
pub const PERSON: char = '\u{1E}';

fn flag(b: bool) -> &'static str {
    if b {
        "1"
    } else {
        "0"
    }
}

fn maybe(b: Option<bool>) -> &'static str {
    b.map_or("", flag)
}

fn person(p: &Person) -> String {
    [
        p.id.as_str(),
        p.name.as_deref().unwrap_or(""),
        flag(p.you),
        flag(p.host),
        flag(p.hand),
        maybe(p.camera),
        maybe(p.mic),
        p.tone.unwrap_or(""),
        flag(p.away),
    ]
    .join(&PERSON.to_string())
}

/// A knock's row: id, name, returning, busy, then the peephole: `""` none
/// yet, `0` did not open, `1` seen with camera, mic, rules met, preview off
/// and the JPEG in base64 (empty for none).
fn waiting(w: &Waiting) -> String {
    let mut f = vec![
        w.id.clone(),
        w.name.clone().unwrap_or_default(),
        flag(w.returning).into(),
        flag(w.busy).into(),
    ];
    match &w.peek {
        None => f.push(String::new()),
        Some(Peephole::Unreadable) => f.push("0".into()),
        Some(Peephole::Seen(s)) => f.extend([
            "1".into(),
            flag(s.camera).into(),
            flag(s.mic).into(),
            flag(s.rules_met).into(),
            flag(s.preview_off).into(),
            s.image.as_deref().map(b64).unwrap_or_default(),
        ]),
    }
    f.join(&PERSON.to_string())
}

/// A file event's fields after `file`. None for a chunk, whose bytes go to
/// `Listener.onFileChunk` as they are, and for `Offered`, which changes
/// nothing on screen.
fn file(e: &FileEvent) -> Option<Vec<String>> {
    let mut f: Vec<String> = vec!["file".into()];
    let mut put = |parts: &[&str]| f.extend(parts.iter().map(|&p| p.to_owned()));
    match e {
        FileEvent::Room { block, on, can_set } => put(&[
            "room",
            match block {
                None => "",
                Some(FileBlock::Fips) => "fips",
                Some(FileBlock::OldServer) => "old-server",
                Some(FileBlock::NotHeard) => "not-heard",
                Some(FileBlock::Off) => "off",
                Some(FileBlock::GuestChat) => "guest-chat",
            },
            flag(*on),
            flag(*can_set),
        ]),
        FileEvent::NotOffered { fids, why } => {
            let (why, max) = match why {
                FileProblem::Blocked => ("blocked", 0),
                FileProblem::NoOne => ("no-one", 0),
                FileProblem::OneAtATime => ("one-at-a-time", 0),
                FileProblem::TooMany => ("too-many", 0),
                FileProblem::TooBig(max) => ("too-big", *max),
                FileProblem::DropTooBig => ("drop-too-big", 0),
                FileProblem::Waiting => ("waiting", 0),
                FileProblem::Failed => ("failed", 0),
            };
            let ids: Vec<String> = fids.iter().map(fid_text).collect();
            put(&["not-offered", why, &max.to_string(), &ids.join(",")]);
        }
        FileEvent::Offer {
            fid,
            from,
            from_name,
            direct,
            name,
            size,
            drop,
            ..
        } => {
            let (drop_id, index, count) = drop
                .map_or((String::new(), 0, 1), |(id, index, count)| {
                    (fid_text(&id), index, count)
                });
            put(&[
                "offer",
                &fid_text(fid),
                from,
                from_name.as_deref().unwrap_or(""),
                flag(*direct),
                name,
                &size.to_string(),
                &drop_id,
                &index.to_string(),
                &count.to_string(),
            ]);
        }
        FileEvent::Need { fid, at, len } => {
            put(&["need", &fid_text(fid), &at.to_string(), &len.to_string()]);
        }
        FileEvent::Progress {
            fid,
            done,
            accepted,
            arrived,
            paused,
        } => put(&[
            "progress",
            &fid_text(fid),
            &done.to_string(),
            &accepted.to_string(),
            &arrived.to_string(),
            flag(*paused),
        ]),
        FileEvent::Received { fid } => put(&["received", &fid_text(fid)]),
        FileEvent::Sent { fid, arrived } => put(&["sent", &fid_text(fid), &arrived.to_string()]),
        FileEvent::Dropped { fid, by } => put(&["dropped", &fid_text(fid), by]),
        FileEvent::Failed { fid, why } => put(&["failed", &fid_text(fid), why.as_str()]),
        FileEvent::Cancelled { fid, by_sender } => {
            put(&["cancelled", &fid_text(fid), flag(*by_sender)]);
        }
        FileEvent::Expired { fid } => put(&["expired", &fid_text(fid)]),
        FileEvent::Withdrawn { fid } => put(&["withdrawn", &fid_text(fid)]),
        FileEvent::Closed { fid } => put(&["closed", &fid_text(fid)]),
        FileEvent::Chunk { .. } | FileEvent::Offered { .. } => return None,
    }
    Some(f)
}

/// One event's line, or `None` for an event the app isn't told.
pub fn line(e: &RoomEvent) -> Option<String> {
    let fields: Vec<String> = match e {
        RoomEvent::People(people) => std::iter::once("people".to_owned())
            .chain(people.iter().map(person))
            .collect(),
        RoomEvent::Message {
            key,
            from,
            from_name,
            claimed_name,
            from_host,
            body,
            ts,
            direct,
        } => vec![
            "message".into(),
            key.clone(),
            from.clone(),
            from_name.clone().unwrap_or_default(),
            claimed_name.clone().unwrap_or_default(),
            flag(*from_host).into(),
            flag(*direct).into(),
            if ts.is_finite() {
                format!("{ts}")
            } else {
                String::new()
            },
            body.clone(),
        ],
        RoomEvent::Reaction { from, emoji } => {
            vec!["reaction".into(), from.clone(), (*emoji).into()]
        }
        RoomEvent::Delivered { id, crossed } => {
            vec!["delivered".into(), id.to_string(), flag(*crossed).into()]
        }
        RoomEvent::Refused {
            id,
            reason,
            retry_after_ms,
        } => vec![
            "refused".into(),
            id.to_string(),
            match reason {
                Refusal::Size => "size",
                Refusal::Rate => "rate",
                Refusal::Gone => "gone",
                Refusal::Off => "off",
                Refusal::Offline => "offline",
            }
            .into(),
            retry_after_ms.to_string(),
        ],
        RoomEvent::VerifyAsk => vec!["verify".into()],
        RoomEvent::RoomCode { epoch, code } => {
            vec!["code".into(), epoch.to_string(), code.clone()]
        }
        // Member ids are [A-Za-z0-9_-]: no separator can be in one.
        RoomEvent::Speakers { active, recent } => {
            let mut f = vec!["speakers".into(), active.clone().unwrap_or_default()];
            f.extend(recent.iter().cloned());
            f
        }
        RoomEvent::MyShare(state) => vec![
            "myshare".into(),
            match state {
                MyShare::On => "on",
                MyShare::Off => "off",
                MyShare::Full => "full",
                MyShare::Rate => "rate",
                MyShare::GuestOff => "guest-off",
                MyShare::NoMedia => "no-media",
            }
            .into(),
        ],
        RoomEvent::Sharing(ids) => {
            let mut f = vec!["sharing".to_string()];
            f.extend(ids.iter().cloned());
            f
        }
        // Member ids have no comma either: each list is one field.
        RoomEvent::Room(s) => vec![
            "room".into(),
            s.host.clone().unwrap_or_default(),
            flag(s.locked).into(),
            flag(s.guest_share_off).into(),
            flag(s.guest_chat_off).into(),
            flag(s.covered).into(),
            rule(s.rules.camera).into(),
            rule(s.rules.mic).into(),
            s.spotlight.join(","),
            s.cohosts.join(","),
            s.speakers.join(","),
            flag(s.paid).into(),
        ],
        RoomEvent::Invite(link) => match link {
            InviteLink::Making => vec!["invite".into(), "making".into()],
            InviteLink::Live(link) => vec!["invite".into(), "live".into(), link.clone()],
            InviteLink::Revoked => vec!["invite".into(), "revoked".into()],
        },
        // Asked for only by the Windows shell; one row each, as `knocks` has.
        RoomEvent::Invites(rows) => std::iter::once("invites".to_owned())
            .chain(rows.iter().map(|r| {
                [
                    r.id.clone(),
                    r.status.clone(),
                    r.created_at.to_string(),
                    r.expires_at.to_string(),
                    flag(r.current).into(),
                ]
                .join(&PERSON.to_string())
            }))
            .collect(),
        RoomEvent::Knocks(waiting) => std::iter::once("knocks".to_owned())
            .chain(waiting.iter().map(self::waiting))
            .collect(),
        RoomEvent::DoorNote(text) => vec!["doornote".into(), text.clone().unwrap_or_default()],
        RoomEvent::DoorCount(count) => vec![
            "doorcount".into(),
            match count {
                DoorCount::JustYou => "just-you",
                DoorCount::Few => "few",
                DoorCount::Several => "several",
                DoorCount::Many => "many",
            }
            .into(),
        ],
        RoomEvent::Line(up) => vec!["line".into(), flag(*up).into()],
        RoomEvent::DoorNoteRefused => vec!["doornote-refused".into()],
        RoomEvent::NeedsPaidRoom => vec!["needs-paid-room".into()],
        RoomEvent::NoSound => vec!["no-sound".into()],
        // The picture as sent, in base64; none: they took theirs away.
        RoomEvent::SeatImage { from, image } => match image {
            Some(i) => vec![
                "seat-image".into(),
                from.clone(),
                i.kind.mime().into(),
                b64(&i.bytes),
            ],
            None => vec!["seat-image".into(), from.clone()],
        },
        RoomEvent::TurnedOff { camera, mic, by } => vec![
            "off".into(),
            flag(*camera).into(),
            flag(*mic).into(),
            match by {
                OffBy::Host => "host",
                OffBy::Rules => "rules",
                OffBy::Cover => "cover",
            }
            .into(),
        ],
        // TODO: forward these once the app has a place for them. Its parser drops tags it
        // doesn't know without logging, but the host link would still cross into a Java
        // String that can't be wiped, for nothing to read.
        RoomEvent::HostLink(_) | RoomEvent::BackAsHost => return None,
        // Meeting notes: this shell makes none.
        RoomEvent::Notes { .. } => return None,
        RoomEvent::CaptureDeterrence(on) => vec!["capture".into(), flag(*on).into()],
        RoomEvent::File(f) => file(f)?,
    };
    Some(fields.join(&FIELD.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(e: &RoomEvent) -> String {
        line(e).expect("a line")
    }

    #[test]
    fn the_host_link_and_the_pass_door_are_not_told_yet() {
        let link = rustwinui_engine::invite::host_link_for(
            "https://getcloche.app",
            "room",
            &[7; 16],
            "AAAAAAAAAAAAAAAAAAAAAA",
        );
        assert_eq!(line(&RoomEvent::HostLink(link)), None);
        assert_eq!(line(&RoomEvent::BackAsHost), None);
    }

    /// The lines `FileEventTest.kt` reads.
    #[test]
    fn file_events_are_lines() {
        use cloche_session::files::{CancelReason, FileBytes};
        let fid = [7u8; 16];
        let id = "BwcHBwcHBwcHBwcHBwcHBw";
        let file = |e| shown(&RoomEvent::File(e));
        assert_eq!(
            file(FileEvent::Room {
                block: Some(FileBlock::Off),
                on: false,
                can_set: true
            }),
            "file\u{1F}room\u{1F}off\u{1F}0\u{1F}1"
        );
        assert_eq!(
            file(FileEvent::NotOffered {
                fids: vec![fid, fid],
                why: FileProblem::TooBig(26_214_400)
            }),
            format!("file\u{1F}not-offered\u{1F}too-big\u{1F}26214400\u{1F}{id},{id}")
        );
        assert_eq!(
            file(FileEvent::Offer {
                fid,
                from: "a1".into(),
                from_name: None,
                direct: true,
                name: "notes.txt".into(),
                size: 12,
                mime: "text/plain".into(),
                expires_ms: 1,
                drop: Some((fid, 1, 3)),
            }),
            format!("file\u{1F}offer\u{1F}{id}\u{1F}a1\u{1F}\u{1F}1\u{1F}notes.txt\u{1F}12\u{1F}{id}\u{1F}1\u{1F}3")
        );
        assert_eq!(
            file(FileEvent::Failed {
                fid,
                why: CancelReason::Off
            }),
            format!("file\u{1F}failed\u{1F}{id}\u{1F}off")
        );
        let chunk = FileEvent::Chunk {
            fid,
            at: 0,
            bytes: FileBytes::new(vec![1]),
        };
        assert_eq!(line(&RoomEvent::File(chunk)), None);
    }

    #[test]
    fn the_capture_rule_is_one_line() {
        assert_eq!(shown(&RoomEvent::CaptureDeterrence(true)), "capture\u{1F}1");
        assert_eq!(
            shown(&RoomEvent::CaptureDeterrence(false)),
            "capture\u{1F}0"
        );
    }

    #[test]
    fn the_room_state_is_one_line() {
        use cloche_session::{RoomRules, RoomState, Rule};
        let state = RoomState {
            host: Some("h".into()),
            spotlight: vec!["a".into(), "b".into()],
            cohosts: vec!["c".into()],
            locked: true,
            guest_share_off: false,
            guest_chat_off: true,
            covered: false,
            rules: RoomRules {
                camera: Rule::On,
                mic: Rule::Any,
            },
            speakers: vec![],
            paid: true,
        };
        assert_eq!(
            shown(&RoomEvent::Room(state)),
            "room\u{1F}h\u{1F}1\u{1F}0\u{1F}1\u{1F}0\u{1F}on\u{1F}any\u{1F}a,b\u{1F}c\u{1F}\u{1F}1"
        );
        let off = RoomEvent::TurnedOff {
            camera: false,
            mic: true,
            by: OffBy::Host,
        };
        assert_eq!(shown(&off), "off\u{1F}0\u{1F}1\u{1F}host");
    }

    #[test]
    fn events_are_written_as_room_event_kt_reads_them() {
        let people = RoomEvent::People(vec![
            Person {
                id: "me".into(),
                name: Some("Ada".into()),
                you: true,
                host: false,
                camera: Some(true),
                mic: Some(false),
                hand: true,
                tone: Some("mint-tea"),
                away: true,
            },
            Person {
                id: "h".into(),
                name: None,
                you: false,
                host: true,
                camera: None,
                mic: None,
                hand: false,
                tone: None,
                away: false,
            },
        ]);
        assert_eq!(
            shown(&people),
            "people\u{1F}me\u{1E}Ada\u{1E}1\u{1E}0\u{1E}1\u{1E}1\u{1E}0\u{1E}mint-tea\u{1E}1\u{1F}h\u{1E}\u{1E}0\u{1E}1\u{1E}0\u{1E}\u{1E}\u{1E}\u{1E}0"
        );
        let msg = RoomEvent::Message {
            key: "k".into(),
            from: "h".into(),
            from_name: Some("Hal".into()),
            claimed_name: None,
            from_host: true,
            body: "two\nlines".into(),
            ts: 1700000000000.0,
            direct: false,
        };
        assert_eq!(
            shown(&msg),
            "message\u{1F}k\u{1F}h\u{1F}Hal\u{1F}\u{1F}1\u{1F}0\u{1F}1700000000000\u{1F}two\nlines"
        );
        let nan = RoomEvent::Message {
            key: "k".into(),
            from: "h".into(),
            from_name: None,
            claimed_name: None,
            from_host: false,
            body: "x".into(),
            ts: f64::NAN,
            direct: true,
        };
        assert!(shown(&nan).ends_with("\u{1F}0\u{1F}1\u{1F}\u{1F}x"));
        assert_eq!(
            shown(&RoomEvent::Refused {
                id: 5,
                reason: Refusal::Offline,
                retry_after_ms: 0
            }),
            "refused\u{1F}5\u{1F}offline\u{1F}0"
        );
        assert_eq!(
            shown(&RoomEvent::Reaction {
                from: "h".into(),
                emoji: "👏"
            }),
            "reaction\u{1F}h\u{1F}👏"
        );
        assert_eq!(
            shown(&RoomEvent::Delivered {
                id: 3,
                crossed: true
            }),
            "delivered\u{1F}3\u{1F}1"
        );
        assert_eq!(
            shown(&RoomEvent::Refused {
                id: 4,
                reason: Refusal::Rate,
                retry_after_ms: 1500
            }),
            "refused\u{1F}4\u{1F}rate\u{1F}1500"
        );
        assert_eq!(shown(&RoomEvent::VerifyAsk), "verify");
        assert_eq!(shown(&RoomEvent::Line(false)), "line\u{1F}0");
        assert_eq!(
            shown(&RoomEvent::Invite(InviteLink::Live(
                "https://x/r#v1.a.b.c".into()
            ))),
            "invite\u{1F}live\u{1F}https://x/r#v1.a.b.c"
        );
        assert_eq!(
            shown(&RoomEvent::Invite(InviteLink::Revoked)),
            "invite\u{1F}revoked"
        );
        assert_eq!(
            shown(&RoomEvent::Knocks(vec![
                Waiting {
                    id: "g1".into(),
                    name: Some("Ada".into()),
                    returning: false,
                    busy: true,
                    peek: None,
                },
                Waiting {
                    id: "g2".into(),
                    name: None,
                    returning: true,
                    busy: false,
                    peek: Some(Peephole::Unreadable),
                },
                Waiting {
                    id: "g3".into(),
                    name: Some("Bo".into()),
                    returning: false,
                    busy: false,
                    peek: Some(Peephole::Seen(cloche_session::PeekSnapshot {
                        camera: true,
                        mic: false,
                        rules_met: true,
                        preview_off: false,
                        image: Some(vec![0xff, 0xd8]),
                    })),
                },
            ])),
            "knocks\u{1F}g1\u{1E}Ada\u{1E}0\u{1E}1\u{1E}\u{1F}g2\u{1E}\u{1E}1\u{1E}0\u{1E}0\
             \u{1F}g3\u{1E}Bo\u{1E}0\u{1E}0\u{1E}1\u{1E}1\u{1E}0\u{1E}1\u{1E}0\u{1E}/9g="
        );
        assert_eq!(
            shown(&RoomEvent::DoorNote(Some("Back soon".into()))),
            "doornote\u{1F}Back soon"
        );
        assert_eq!(shown(&RoomEvent::DoorNote(None)), "doornote\u{1F}");
        assert_eq!(
            shown(&RoomEvent::DoorCount(DoorCount::JustYou)),
            "doorcount\u{1F}just-you"
        );
        assert_eq!(shown(&RoomEvent::DoorNoteRefused), "doornote-refused");
        assert_eq!(shown(&RoomEvent::Knocks(vec![])), "knocks");
        assert_eq!(
            shown(&RoomEvent::RoomCode {
                epoch: 2,
                code: "1 2".into()
            }),
            "code\u{1F}2\u{1F}1 2"
        );
        assert_eq!(
            shown(&RoomEvent::Speakers {
                active: Some("ada".into()),
                recent: vec!["ada".into(), "bo".into()]
            }),
            "speakers\u{1F}ada\u{1F}ada\u{1F}bo"
        );
        assert_eq!(
            shown(&RoomEvent::Speakers {
                active: None,
                recent: vec![]
            }),
            "speakers\u{1F}"
        );
        assert_eq!(
            shown(&RoomEvent::Sharing(vec!["ada".into(), "bo".into()])),
            "sharing\u{1F}ada\u{1F}bo"
        );
        assert_eq!(shown(&RoomEvent::Sharing(vec![])), "sharing");
        assert_eq!(
            shown(&RoomEvent::MyShare(MyShare::GuestOff)),
            "myshare\u{1F}guest-off"
        );
    }
}
