//! meet-signal's WebSocket messages (`meet-signal/internal/signal/protocol.go`),
//! field for field. Only the fields the native client reads or writes so far.
//!
//! Anything that can hold a secret (`token`, `inviteSecret`, `creatorToken`)
//! has a redacted `Debug`, so a log line or panic message can never carry it.

use std::fmt;

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use serde::{Deserialize, Serialize};

/// Standard base64 with padding, as the server's strict decoder expects.
pub fn b64(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

/// Strict standard base64 into exactly `N` bytes.
pub fn unb64<const N: usize>(s: &str) -> Option<[u8; N]> {
    STANDARD.decode(s).ok()?.try_into().ok()
}

/// Standard base64 of any length (bounded by the caller).
pub fn unb64_vec(s: &str, max: usize) -> Option<Vec<u8>> {
    if s.len() > max.div_ceil(3) * 4 {
        return None;
    }
    STANDARD.decode(s).ok().filter(|v| v.len() <= max)
}

fn empty(s: &str) -> bool {
    s.is_empty()
}

/// The first message on every connection (`ws_auth.go`). One of the tokens at most.
///
/// A guest carries neither token. Since meet-signal's door check (cloche
/// e42a65c, 2026-12-13) it shows its door credentials instead: the invite it
/// will knock with, and the return pass when a moderator sent it back to the
/// waiting room. The server checks them at the door without spending
/// anything, and closes a guest without live ones with `invite-invalid`
/// (app.js `guestOpenSocket`).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Auth<'a> {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub room: &'a str,
    pub client_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub creator_token: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_token: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invite: Option<&'a InvitePayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub return_pass: Option<&'a str>,
}

impl<'a> Auth<'a> {
    /// A host's or a reclaiming host's auth: no door credentials.
    pub fn new(room: &'a str, client_id: &'a str) -> Self {
        Self {
            kind: TYPE_AUTH,
            room,
            client_id,
            creator_token: None,
            session_token: None,
            invite: None,
            return_pass: None,
        }
    }

    /// A guest's auth, with its door credentials. An empty `return_pass` is
    /// not sent.
    pub fn guest(
        room: &'a str,
        client_id: &'a str,
        invite: &'a InvitePayload,
        return_pass: &'a str,
    ) -> Self {
        Self {
            invite: Some(invite),
            return_pass: Some(return_pass).filter(|p| !p.is_empty()),
            ..Self::new(room, client_id)
        }
    }
}

impl fmt::Debug for Auth<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Auth")
            .field("room", &self.room)
            .field("client_id", &self.client_id)
            .finish_non_exhaustive()
    }
}

#[derive(Serialize, Deserialize, Default, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InvitePayload {
    #[serde(default, skip_serializing_if = "empty")]
    pub invite_id: String,
    #[serde(default, skip_serializing_if = "empty")]
    pub invite_secret: String,
}

impl fmt::Debug for InvitePayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InvitePayload")
            .field("invite_id", &self.invite_id)
            .finish_non_exhaustive()
    }
}

#[derive(Serialize, Deserialize, Default, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Knock {
    #[serde(rename = "knockId")]
    pub knock_id: String,
    #[serde(default, skip_serializing_if = "empty")]
    pub kp_hash: String,
    #[serde(default, skip_serializing_if = "empty")]
    pub proof: String,
    #[serde(default, skip_serializing_if = "empty")]
    pub name_ct: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invite: Option<InvitePayload>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub returning: bool,
    /// A guest sent back to the waiting room knocks again with the one-use
    /// pass the server gave it (`returned`).
    #[serde(default, skip_serializing_if = "empty")]
    pub return_pass: String,
}

#[derive(Serialize, Deserialize, Default, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    #[serde(rename = "knockId")]
    pub knock_id: String,
    pub decision: String,
    #[serde(default, skip_serializing_if = "empty")]
    pub tag: String,
}

/// The host's proof that an S-holder admitted this knock at this Welcome (spec 1.6).
#[derive(Serialize, Deserialize, Default, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Admit {
    #[serde(rename = "knockId")]
    pub knock_id: String,
    pub admit_auth: String,
}

/// One signaling message. Unknown fields are ignored, as the server's own decoder does.
#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "empty")]
    pub from: String,
    #[serde(default, skip_serializing_if = "empty")]
    pub to: String,
    #[serde(default, skip_serializing_if = "empty")]
    pub data: String,
    /// The bridge's offer (`offer`) or the member's answer (`answer`).
    #[serde(default, skip_serializing_if = "empty")]
    pub sdp: String,
    #[serde(default, skip_serializing_if = "empty")]
    pub client_id: String,
    /// The Delivery Service's commit order.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub seq: u64,
    #[serde(default, skip_serializing_if = "empty")]
    pub admin: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<String>,
    #[serde(default, skip_serializing_if = "empty")]
    pub error: String,
    #[serde(default, skip_serializing_if = "empty")]
    pub code: String,
    /// The per-connection REST capability. A secret: never logged.
    #[serde(default, skip_serializing_if = "empty")]
    pub token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub knock: Option<Knock>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Outcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invite: Option<InvitePayload>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admit: Option<Admit>,
    /// `chat-refused`: why the server refused the sender's oldest frame
    /// (`size` or `rate`).
    #[serde(default, skip_serializing_if = "empty")]
    pub reason: String,
    /// `chat-refused`: wait this long before the next frame.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub retry_after_ms: u64,
    /// `direct`: kp-request, kp, welcome or msg (meet-signal direct.go).
    /// `file`: ctl, chunk or ack (file.go).
    #[serde(rename = "kind", default, skip_serializing_if = "empty")]
    pub direct_kind: String,
    /// `direct` and `direct-refused`: the sender's own number for a message.
    #[serde(rename = "ref", default, skip_serializing_if = "is_zero")]
    pub reference: u64,
    /// `page-map`: who each pooled receive mid now carries.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slots: Vec<PageSlot>,
    /// `share-state`: whether `client_id` now holds a share slot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sharing: Option<bool>,
    /// `host-directive`: one change to the host-held room state, from `from`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directive: Option<Directive>,
    /// `joined` and the Welcome: the host-held room state, once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directives: Option<DirectiveState>,
    /// `returned`: a moderator sent this member back to the waiting room;
    /// the pass goes with its next knock.
    #[serde(default, skip_serializing_if = "empty")]
    pub return_pass: String,
    /// `peek`: a waiting guest's sealed snapshot; to moderators with `client_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peek: Option<Peek>,
    /// `door-count`: the waiting room's coarse size, to waiting guests.
    #[serde(default, skip_serializing_if = "empty")]
    pub door_count: String,
    /// `joined` (to a connection not yet let in) and `room-rules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<RoomRules>,
    /// `joined` to a host taking its seat back: let into the group, but not
    /// ready yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub admitting: Vec<String>,
    /// `invite-revoke`: every link, not one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub all: bool,
    /// `invite-list-resp`: every invite the room holds, with no secrets.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub invites: Vec<InviteSummary>,
    /// `joined`: the room was opened with a verified host token (Together).
    /// Only the server says it; the plan itself is never named.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paid: bool,
    /// `joined` to a host link opened while people are in the room without
    /// the host: outside the group, it may only end the meeting.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub host_pass: bool,
    /// `file`, kind `chunk`: every member this chunk is for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tos: Vec<String>,
    /// `joined`: the server relays `file` frames. An older one closes the
    /// line on a frame it does not know, so only its word lets one be sent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub files: bool,
}

/// A waiting guest's sealed peephole snapshot (meet-signal peephole.go `Peek`).
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Peek {
    #[serde(rename = "knockId", default)]
    pub knock_id: String,
    #[serde(default)]
    pub seq: u64,
    #[serde(default)]
    pub ct: String,
}

/// A moderator's directive (meet-signal `directive.go` `Directive`), as
/// sent and as the server relays it.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Directive {
    #[serde(default)]
    pub action: String,
    /// On `spotlight`, as sent: `add`, `remove` or `clear`.
    #[serde(default, skip_serializing_if = "empty")]
    pub op: String,
    #[serde(default, skip_serializing_if = "empty")]
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// On `spotlight`: the whole set; absent means empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spotlight: Vec<String>,
    /// The room's directive order after this change.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub seq: u64,
    /// On `set_room_rules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<RoomRules>,
    /// On `door_note`, as sent: the sealed note; absent clears it.
    #[serde(default, skip_serializing_if = "empty")]
    pub note: String,
}

/// The host-held room state a new member is told once (meet-signal
/// `DirectiveState`): who the host is, the spotlight, pins, co-hosts, the
/// lock, guest share and chat, the cover, the rules and who may speak.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DirectiveState {
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub spotlight: Vec<String>,
    #[serde(default)]
    pub seq: u64,
    #[serde(default)]
    pub multi_pin_all: bool,
    #[serde(default)]
    pub multi_pin: bool,
    #[serde(default)]
    pub cohosts: Vec<String>,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub guest_share_disabled: bool,
    #[serde(default)]
    pub guest_chat_disabled: bool,
    #[serde(default)]
    pub covered: bool,
    #[serde(default)]
    pub rules: Option<RoomRules>,
    #[serde(default)]
    pub speakers: Vec<String>,
}

/// One invite as `invite-list-resp` describes it (meet-signal protocol.go
/// `InviteSummary`): never its secret or hash.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InviteSummary {
    #[serde(default)]
    pub invite_id: String,
    /// `active`, `revoked`, `expired` or `spent`.
    #[serde(default)]
    pub status: String,
    /// Seconds since 1970.
    #[serde(default)]
    pub created_at: i64,
    /// Milliseconds since 1970; zero when it never runs out.
    #[serde(default)]
    pub expires_at: i64,
    /// Knocks that came with it.
    #[serde(default)]
    pub uses: u64,
    #[serde(default)]
    pub max_uses: u64,
}

/// One pooled receive mid and the member on it (`page-map`).
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PageSlot {
    #[serde(default)]
    pub mid: String,
    #[serde(default)]
    pub client_id: String,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl Message {
    pub fn of(kind: &str) -> Self {
        Self {
            kind: kind.to_owned(),
            ..Self::default()
        }
    }
}

impl fmt::Debug for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Message")
            .field("type", &self.kind)
            .field("client_id", &self.client_id)
            .field("knock", &self.knock)
            .field("outcome", &self.outcome)
            .field("invite", &self.invite)
            .finish_non_exhaustive()
    }
}

pub const TYPE_AUTH: &str = "auth";
pub const TYPE_JOINED: &str = "joined";
pub const TYPE_ERROR: &str = "error";
pub const TYPE_KNOCK: &str = "knock";
pub const TYPE_OUTCOME: &str = "outcome";
pub const TYPE_INVITE_CREATE: &str = "invite-create";
pub const TYPE_INVITE_CREATED: &str = "invite-created";
/// `{all: true}`: the host retires every invite link; each knock waiting at
/// the door is turned away, as a `knock-withdrawn` before the answer.
pub const TYPE_INVITE_REVOKE: &str = "invite-revoke";
/// The server's answer: the links no longer work.
pub const TYPE_INVITE_REVOKED: &str = "invite-revoked";
/// The host asks for every invite the room holds.
pub const TYPE_INVITE_LIST: &str = "invite-list";
/// The server's answer to `invite-list`, in `invites`.
pub const TYPE_INVITE_LIST_RESP: &str = "invite-list-resp";
pub const TYPE_READY: &str = "ready";
pub const TYPE_MLS_COMMIT: &str = "mls-commit";
pub const TYPE_MLS_WELCOME: &str = "mls-welcome";
pub const TYPE_MEMBER_JOINED: &str = "member-joined";
/// Asks for a bridge endpoint; the server answers with `offer`.
pub const TYPE_MEDIA_JOIN: &str = "media-join";
pub const TYPE_OFFER: &str = "offer";
pub const TYPE_ANSWER: &str = "answer";
/// A pooled receiver's page size; the first one turns its offers pooled.
pub const TYPE_PAGE: &str = "page";
/// Asked by the member, answered by the server with `{token}` for `/bridge`.
pub const TYPE_BRIDGE_TOKEN: &str = "bridge-token";
/// The server's `{slots: [{mid, clientId}]}` for a pooled receiver.
pub const TYPE_PAGE_MAP: &str = "page-map";
/// One MLS application message, relayed to every ready member, the sender
/// included, with no `from` (meet-signal chat.go).
pub const TYPE_CHAT: &str = "chat";
/// `{reason, retryAfterMs}`, to the sender only: its oldest frame was refused.
pub const TYPE_CHAT_REFUSED: &str = "chat-refused";
/// One member's seat picture, sealed like `chat`: out `{data}` to every ready
/// member (the sender included) or `{to, data}` to one; in `{from, data}`.
/// Paid rooms only: a free room answers a coded `needs-paid-room` error
/// (meet-signal seatimage.go).
pub const TYPE_SEAT_IMAGE: &str = "seat-image";
/// `{reason, retryAfterMs}`, to the sender only: size, rate or gone.
pub const TYPE_SEAT_IMAGE_REFUSED: &str = "seat-image-refused";
/// The `error` code a free room answers a Together action with: room
/// rules, Let speak, a seat picture (meet-signal plan.go).
pub const CODE_NEEDS_PAID_ROOM: &str = "needs-paid-room";
/// `{to, kind, data, ref}` out; `{from, kind, data}` in: one member's frame to
/// one other, for their two-person group (meet-signal direct.go).
pub const TYPE_DIRECT: &str = "direct";
/// `{ref, reason, retryAfterMs}`, to the sender only. Reasons: size, rate,
/// gone (not a ready member), off (guest chat is off).
pub const TYPE_DIRECT_REFUSED: &str = "direct-refused";
/// File share (meet-signal file.go): a word about a transfer, a chunk or an
/// ack. The server reads none of them.
pub const TYPE_FILE: &str = "file";
pub const TYPE_FILE_REFUSED: &str = "file-refused";
/// `{clientId, sharing}` to every member at each share grant and free, and
/// each live share to a member who arrives later (meet-signal share.go).
pub const TYPE_SHARE_STATE: &str = "share-state";
/// Asks for a share slot once the share is on the `sv` sender; refused with a
/// coded `error` (no-share-slot, share-rate, guest-share-disabled).
pub const TYPE_SHARE_START: &str = "share-start";
/// Gives the slot back. Never refused.
pub const TYPE_SHARE_STOP: &str = "share-stop";
/// `{from, directive}`: a moderator changed the host-held room state, or asks
/// this member to mute (meet-signal directive.go).
pub const TYPE_HOST_DIRECTIVE: &str = "host-directive";
/// The host's seat has ended: nobody directs the room now.
pub const TYPE_HOST_DEPARTED: &str = "host-departed";
/// The host ended the meeting for all; the server closes every connection.
pub const TYPE_MEETING_ENDED: &str = "meeting_ended";
/// `{returnPass}`: a moderator sent this member back to the waiting room,
/// and the socket closes next.
pub const TYPE_RETURNED: &str = "returned";
/// A knock a re-knock replaced, or whose guest left (host and co-hosts).
pub const TYPE_KNOCK_WITHDRAWN: &str = "knock-withdrawn";
/// A removal rotated the invite: the new one, to the moderators.
pub const TYPE_INVITE_ROTATED: &str = "invite-rotated";
pub const TYPE_MEMBER_LEFT: &str = "member-left";
/// This member leaves on purpose: a host's seat ends at once, where a dropped
/// line keeps it for the grace window.
pub const TYPE_LEAVE: &str = "leave";
/// Guest out `{peek: {knockId, seq, ct}}`; moderators in `{clientId, peek}`
/// (meet-signal peephole.go). Every refusal is a silent drop.
pub const TYPE_PEEK: &str = "peek";
/// `{data}`: the host's sealed note, to waiting guests and back to the host;
/// no data means none (meet-signal doornote.go).
pub const TYPE_DOOR_NOTE: &str = "door-note";
/// `{doorCount}`: `just-you`, `few`, `several` or `many`, to waiting guests
/// only (meet-signal doorcount.go).
pub const TYPE_DOOR_COUNT: &str = "door-count";
/// `{rules}`: the room rules changed, to connections at the door.
pub const TYPE_ROOM_RULES: &str = "room-rules";

/// One room rule (WR-2, `meeting/rules/rules.ts`): the camera or the mic must
/// be on, must be off, or is the member's own choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Rule {
    On,
    Off,
    #[default]
    Any,
}

/// A rule as sent: any value at all, so an unknown one reads as [`Rule::Any`].
#[derive(Deserialize)]
#[serde(untagged)]
enum LooseRule {
    Text(String),
    Other(serde::de::IgnoredAny),
}

impl From<Option<LooseRule>> for Rule {
    fn from(v: Option<LooseRule>) -> Rule {
        match v {
            Some(LooseRule::Text(t)) if t == "on" => Rule::On,
            Some(LooseRule::Text(t)) if t == "off" => Rule::Off,
            _ => Rule::Any,
        }
    }
}

#[derive(Deserialize)]
struct WireRules {
    #[serde(default)]
    camera: Option<LooseRule>,
    #[serde(default)]
    mic: Option<LooseRule>,
}

/// The room's rules for cameras and mics, as room meta, `joined` and
/// `room-rules` carry them. The server can't see either under E2EE: each
/// guest's own app applies them. Read as the web's `parseRules`: anything
/// unknown is the member's choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "WireRules")]
pub struct RoomRules {
    pub camera: Rule,
    pub mic: Rule,
}

impl From<WireRules> for RoomRules {
    fn from(w: WireRules) -> RoomRules {
        RoomRules {
            camera: w.camera.into(),
            mic: w.mic.into(),
        }
    }
}

impl RoomRules {
    /// These rules, or `None` when they ask nothing.
    pub fn asks(self) -> Option<RoomRules> {
        (self != RoomRules::default()).then_some(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knock_json_matches_server_field_names() {
        let m = Message {
            knock: Some(Knock {
                knock_id: "a".into(),
                kp_hash: "b".into(),
                proof: "c".into(),
                name_ct: "d".into(),
                invite: Some(InvitePayload {
                    invite_id: "e".into(),
                    invite_secret: "f".into(),
                }),
                returning: false,
                return_pass: String::new(),
            }),
            ..Message::of(TYPE_KNOCK)
        };
        assert_eq!(
            serde_json::to_string(&m).unwrap(),
            r#"{"type":"knock","knock":{"knockId":"a","kpHash":"b","proof":"c","nameCt":"d","invite":{"inviteId":"e","inviteSecret":"f"}}}"#
        );
    }

    #[test]
    fn door_messages_match_server_field_names() {
        let m = Message {
            peek: Some(Peek {
                knock_id: "k".into(),
                seq: 3,
                ct: "c".into(),
            }),
            ..Message::of(TYPE_PEEK)
        };
        assert_eq!(
            serde_json::to_string(&m).unwrap(),
            r#"{"type":"peek","peek":{"knockId":"k","seq":3,"ct":"c"}}"#
        );
        let d = Message {
            directive: Some(Directive {
                action: "door_note".into(),
                note: "n".into(),
                ..Directive::default()
            }),
            ..Message::of(TYPE_HOST_DIRECTIVE)
        };
        assert_eq!(
            serde_json::to_string(&d).unwrap(),
            r#"{"type":"host-directive","directive":{"action":"door_note","note":"n"}}"#
        );
        let c: Message =
            serde_json::from_str(r#"{"type":"door-count","doorCount":"few"}"#).unwrap();
        assert_eq!(c.door_count, "few");
        let j: Message =
            serde_json::from_str(r#"{"type":"joined","rules":{"camera":"on"}}"#).unwrap();
        assert!(!j.paid, "a joined that says nothing is a free room");
        let paid: Message = serde_json::from_str(r#"{"type":"joined","paid":true}"#).unwrap();
        assert!(paid.paid);
        assert_eq!(j.rules.map(|r| r.camera), Some(Rule::On));
    }

    #[test]
    fn the_invite_list_reads_as_the_server_sends_it() {
        let m: Message = serde_json::from_str(
            r#"{"type":"invite-list-resp","invites":[{"inviteId":"i1","status":"active","createdAt":1700000000,"uses":2},{"inviteId":"i2","status":"revoked","createdAt":1700000100,"expiresAt":1700000200000,"uses":0,"maxUses":3}]}"#,
        )
        .unwrap();
        assert_eq!(m.kind, TYPE_INVITE_LIST_RESP);
        assert_eq!(m.invites.len(), 2);
        assert_eq!(m.invites[0].uses, 2);
        assert_eq!(m.invites[0].expires_at, 0);
        assert_eq!(m.invites[1].expires_at, 1_700_000_200_000);
        assert_eq!(m.invites[1].max_uses, 3);
        let empty: Message = serde_json::from_str(r#"{"type":"invite-list-resp"}"#).unwrap();
        assert!(empty.invites.is_empty());
        assert_eq!(
            serde_json::to_string(&Message::of(TYPE_INVITE_LIST)).unwrap(),
            r#"{"type":"invite-list"}"#
        );
    }

    #[test]
    fn debug_hides_secrets() {
        let m: Message = serde_json::from_str(
            r#"{"type":"joined","clientId":"x","token":"TOPSECRETTOKEN","invite":{"inviteId":"i","inviteSecret":"TOPSECRETINVITE"},"seq":4,"rules":{}}"#,
        )
        .unwrap();
        let d = format!("{m:?}");
        assert!(!d.contains("TOPSECRET"), "{d}");
        assert_eq!(m.token, "TOPSECRETTOKEN");
        let a = Auth {
            creator_token: Some("TOPSECRETC"),
            ..Auth::new("r", "c")
        };
        assert!(!format!("{a:?}").contains("TOPSECRET"));
        assert_eq!(
            serde_json::to_string(&a).unwrap(),
            r#"{"type":"auth","room":"r","clientId":"c","creatorToken":"TOPSECRETC"}"#
        );
    }

    #[test]
    fn a_guest_shows_its_invite_and_return_pass_at_the_door() {
        // As app.js guestOpenSocket and meet-signal's authMessage (cloche e42a65c).
        let invite = InvitePayload {
            invite_id: "i".into(),
            invite_secret: "TOPSECRETINVITE".into(),
        };
        let a = Auth::guest("r", "c", &invite, "");
        assert!(!format!("{a:?}").contains("TOPSECRET"));
        assert_eq!(
            serde_json::to_string(&a).unwrap(),
            r#"{"type":"auth","room":"r","clientId":"c","invite":{"inviteId":"i","inviteSecret":"TOPSECRETINVITE"}}"#
        );
        let a = Auth::guest("r", "c", &invite, "TOPSECRETPASS");
        assert!(!format!("{a:?}").contains("TOPSECRET"));
        assert_eq!(
            serde_json::to_string(&a).unwrap(),
            r#"{"type":"auth","room":"r","clientId":"c","invite":{"inviteId":"i","inviteSecret":"TOPSECRETINVITE"},"returnPass":"TOPSECRETPASS"}"#
        );
    }

    #[test]
    fn base64_is_strict_and_bounded() {
        assert_eq!(unb64::<2>(&b64(&[1, 2])), Some([1, 2]));
        assert_eq!(unb64::<3>(&b64(&[1, 2])), None);
        assert_eq!(unb64::<2>("AQI"), None, "missing padding is refused");
        assert_eq!(unb64_vec(&b64(&[0; 10]), 8), None);
    }

    #[test]
    fn rules_read_as_the_web_reads_them() {
        let read = |s: &str| {
            serde_json::from_str::<RoomRules>(s)
                .ok()
                .and_then(RoomRules::asks)
        };
        assert_eq!(
            read(r#"{"camera":"on","mic":"off"}"#),
            Some(RoomRules {
                camera: Rule::On,
                mic: Rule::Off
            })
        );
        assert_eq!(
            read(r#"{"camera":"loud","mic":"off"}"#),
            Some(RoomRules {
                camera: Rule::Any,
                mic: Rule::Off
            })
        );
        assert_eq!(read(r#"{"camera":"any","mic":"any"}"#), None);
        assert_eq!(read(r#"{"camera":1}"#), None);
        assert_eq!(read("null"), None);
    }
}
