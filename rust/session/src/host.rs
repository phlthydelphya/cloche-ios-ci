//! The host's side of a room (app.js `joinAsHost`, `hostKnock`, the admitted
//! queue, `removeMember`): the invite link, the knocks waiting at the door
//! with the names they knocked with, the host's answers to them, and the
//! departures the host commits out of the group. A co-host keeps the same
//! list of knocks (app.js `cohostKnock`) and asks the host to answer.
//!
//! The host is the group's only committer (the server refuses anyone else's
//! commits), so each Add and Remove here is made, merged and sent at once;
//! the session installs its media key and the room hears of the new epoch.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

use cloche_net::fetch_key_package;
use cloche_primitives::Primitives;
use rustwinui_engine::admission::{
    open_display_name, open_peek, verify_knock_proof, AdmissionKeys, Decision, KnockFields,
    PeekContext, PeekSnapshot, MAX_PEEK_LEN,
};
use rustwinui_engine::guest::{host_admit, host_outcome};
use rustwinui_engine::invite::encode_room_secret;
use rustwinui_engine::protocol::{
    b64, unb64, unb64_vec, Directive, InvitePayload, Message, TYPE_INVITE_CREATE,
    TYPE_INVITE_CREATED, TYPE_INVITE_LIST, TYPE_INVITE_REVOKE, TYPE_INVITE_REVOKED,
    TYPE_MLS_COMMIT, TYPE_MLS_WELCOME, TYPE_OUTCOME,
};

use crate::End;

/// Largest sealed name read from a knock; the web seals at most 64 bytes.
const MAX_NAME_CT: usize = 1024;
/// A co-host's relayed answer greys its row until the knock leaves the list,
/// or this long (app.js `RELAY_BUSY_MS`): the host's Let in may only retry.
const RELAY_BUSY: Duration = Duration::from_secs(15);

/// The host's answer to a knock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// Into the room: the Add, then the Welcome.
    LetIn,
    /// "Not now": the guest may knock again.
    NotNow,
    /// "Not today".
    Deny,
}

/// Someone waiting at the door.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    pub id: String,
    /// The name they knocked with; `None` when it could not be opened.
    pub name: Option<String>,
    /// Sent back to the waiting room by a moderator.
    pub returning: bool,
    /// Co-host: an answer went to the host, who has not acted on it yet.
    pub busy: bool,
    /// The latest peek through the peephole; `None` until one comes.
    pub peek: Option<Peephole>,
}

/// What the peephole last showed of a waiting guest (WaitingRoom.tsx `PeepholeView`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Peephole {
    /// A peek came but did not open: "No preview".
    Unreadable,
    Seen(PeekSnapshot),
}

/// What the shell asked of the host, done by the room's thread.
#[derive(Debug, Clone)]
pub(crate) enum HostAsk {
    Answer(String, Answer),
    AdmitAll,
    Direct(Directive),
    /// Host: the note to the waiting room; blank takes it down.
    Note(String),
    /// Host: a fresh invite link in place of every one before it, or none.
    Invites {
        renew: bool,
    },
    /// Host: every invite the room holds, as [`InviteRow`]s.
    ListInvites,
    /// Host: one invite link stops working.
    RevokeInvite(String),
}

/// The room's invite link, as the host's share panel shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InviteLink {
    /// A link is on its way; one from before no longer works.
    Making,
    Live(String),
    /// Every link was revoked: no one new can knock until a fresh one is made.
    Revoked,
}

/// One invite the room holds, as the host's invite list shows it: never its
/// secret, which only the link the host made holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InviteRow {
    pub id: String,
    /// `active`, `revoked`, `expired` or `spent`, as the server says.
    pub status: String,
    /// Seconds since 1970.
    pub created_at: i64,
    /// Milliseconds since 1970; zero when it never runs out.
    pub expires_at: i64,
    pub uses: u64,
    pub max_uses: u64,
    /// The link the share panel shows now.
    pub current: bool,
}

/// Which change to the invites the server has yet to answer.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Invites {
    Settled,
    Creating,
    /// Revoking every link, then creating one.
    Rotating,
    Revoking,
    /// Revoking this one link.
    RevokingOne(String),
}

/// A verified knock.
struct Knocked {
    id: String,
    knock_id: [u8; 16],
    kp_hash: [u8; 32],
    name: Option<String>,
    returning: bool,
    /// Co-host: when its relayed answer stops greying the row.
    busy_until: Option<Instant>,
    /// The latest peek's seq: an older or repeated one is dropped.
    peek_seq: u64,
    peek: Option<Peephole>,
}

/// What an answer did.
pub(crate) enum Answered {
    /// Nothing changed in the group (an outcome, a retry, an unknown knock).
    Door,
    /// The guest's leaf is in: the group moved to a new epoch, and its name
    /// is among the host's names.
    LetIn,
}

pub(crate) struct Host {
    origin: String,
    room_id: String,
    group_id: Vec<u8>,
    /// The connection's REST capability, for key packages.
    token: String,
    secret: [u8; 16],
    /// The names the host let people in with.
    pub names: BTreeMap<String, String>,
    invites: Invites,
    /// The id of the link the share panel shows.
    live: Option<String>,
    /// The host asked for the invite list on this seat: it is asked again
    /// after each change, so it stays true.
    listing: bool,
}

/// The knocks waiting at the door, as the host or a co-host sees them: each
/// proof checked and each name opened under the room secret's keys.
pub(crate) struct Knocks {
    room_id: String,
    keys: AdmissionKeys,
    list: Vec<Knocked>,
    /// Knocks already answered: a re-sent one is not shown (3.9).
    answered: HashSet<[u8; 16]>,
    /// The knock each guest was let in on.
    let_in: HashMap<String, [u8; 16]>,
}

impl Knocks {
    /// The door of `room_id`, under the keys of its room secret.
    pub fn new(p: &dyn Primitives, secret: &[u8; 16], room_id: &str) -> Result<Self, End> {
        Ok(Self {
            room_id: room_id.to_owned(),
            keys: AdmissionKeys::derive(p, secret, room_id).map_err(|_| End::Local)?,
            list: Vec::new(),
            answered: HashSet::new(),
            let_in: HashMap::new(),
        })
    }

    /// Who waits at the door, in the order they knocked.
    pub fn waiting(&self) -> Vec<Waiting> {
        self.list
            .iter()
            .map(|k| Waiting {
                id: k.id.clone(),
                name: k.name.clone(),
                returning: k.returning,
                busy: k.busy_until.is_some(),
                peek: k.peek.clone(),
            })
            .collect()
    }

    /// A `knock`: kept when its proof verifies. A knock is untrusted input
    /// the server relays, so a bad one is dropped, never an end. True when
    /// the door changed.
    pub fn on_knock(&mut self, p: &dyn Primitives, m: &Message) -> bool {
        let Some(k) = m.knock.as_ref() else {
            return false;
        };
        let (Some(kp_hash), Some(knock_id), Some(proof)) = (
            unb64::<32>(&k.kp_hash),
            unb64::<16>(&k.knock_id),
            unb64::<32>(&k.proof),
        ) else {
            return false;
        };
        if self.answered.contains(&knock_id) || m.client_id.is_empty() {
            return false;
        }
        let f = KnockFields {
            room_id: &self.room_id,
            client_id: &m.client_id,
            kp_hash,
            knock_id,
        };
        if !verify_knock_proof(p, &self.keys, &f, &proof).unwrap_or(false) {
            return false;
        }
        // The guest's own words: cleaned as every name the room shows.
        let name = unb64_vec(&k.name_ct, MAX_NAME_CT)
            .and_then(|ct| open_display_name(p, &self.keys, &self.room_id, &m.client_id, &ct))
            .map(|n| crate::talk::neutralise_name(n.trim()))
            .filter(|n| !n.is_empty());
        // A re-knock replaces the one it withdrew.
        self.list.retain(|w| w.id != m.client_id);
        self.list.push(Knocked {
            id: m.client_id.clone(),
            knock_id,
            kp_hash,
            name,
            returning: k.returning,
            busy_until: None,
            peek_seq: 0,
            peek: None,
        });
        true
    }

    /// `knock-withdrawn`: a re-knock replaced it, or the guest left.
    pub fn withdrawn(&mut self, m: &Message) -> bool {
        let Some(knock_id) = m.knock.as_ref().and_then(|k| unb64::<16>(&k.knock_id)) else {
            return false;
        };
        let before = self.list.len();
        self.list.retain(|k| k.knock_id != knock_id);
        self.list.len() != before
    }

    fn done(&mut self, at: usize, answered: Answered) -> Answered {
        let k = self.list.remove(at);
        self.answered.insert(k.knock_id);
        if matches!(answered, Answered::LetIn) {
            self.let_in.insert(k.id, k.knock_id);
        }
        answered
    }

    /// Host: `id`'s Let in never reached it, as the line dropped. Its knock,
    /// which the server still holds, may show again.
    pub fn never_in(&mut self, id: &str) {
        if let Some(knock_id) = self.let_in.remove(id) {
            self.answered.remove(&knock_id);
        }
    }

    /// Every knock leaves the list: a co-host lost the role. True when the
    /// door changed.
    pub fn clear(&mut self) -> bool {
        let had = !self.list.is_empty();
        self.list.clear();
        had
    }

    /// Co-host: an answer about `id` went to the host. True when it is listed.
    pub fn relayed(&mut self, id: &str) -> bool {
        let until = Instant::now() + RELAY_BUSY;
        let mut listed = false;
        for k in self.list.iter_mut().filter(|k| id.is_empty() || k.id == id) {
            k.busy_until = Some(until);
            listed = true;
        }
        listed
    }

    /// Co-host: the rows whose relayed answer the server refused (`id`, or
    /// every row when it names none), or that waited too long, stop being
    /// greyed. True when the door changed.
    pub fn free(&mut self, id: Option<&str>) -> bool {
        let now = Instant::now();
        let mut changed = false;
        for k in &mut self.list {
            let freed = match (id, k.busy_until) {
                (_, None) => false,
                (Some(id), _) => id.is_empty() || k.id == id,
                (None, Some(until)) => now >= until,
            };
            if freed {
                k.busy_until = None;
                changed = true;
            }
        }
        changed
    }

    /// A `peek` (app.js `onPeek`): kept, latest first, when it is about a
    /// listed knock from its own guest and newer than the last. True when
    /// the door changed.
    pub fn on_peek(&mut self, p: &dyn Primitives, m: &Message) -> bool {
        let Some(peek) = m.peek.as_ref().filter(|k| k.seq > 0) else {
            return false;
        };
        let (Some(knock_id), Some(sealed)) = (
            unb64::<16>(&peek.knock_id),
            unb64_vec(&peek.ct, MAX_PEEK_LEN),
        ) else {
            return false;
        };
        let Some(k) = self
            .list
            .iter_mut()
            .find(|k| k.knock_id == knock_id && k.id == m.client_id)
        else {
            return false;
        };
        if peek.seq <= k.peek_seq {
            return false;
        }
        let who = PeekContext {
            room_id: &self.room_id,
            client_id: &k.id,
            knock_id: &k.knock_id,
            seq: peek.seq,
        };
        k.peek_seq = peek.seq;
        k.peek = Some(match open_peek(p, &self.keys, &who, &sealed) {
            Some(snap) => Peephole::Seen(snap),
            None => Peephole::Unreadable,
        });
        true
    }

    /// Host: the note as the server took it (`door-note`, its receipt).
    pub fn note(&self, p: &dyn Primitives, m: &Message) -> Option<String> {
        crate::door::note_of(p, &self.keys, &self.room_id, m)
    }

    /// Host: `text` as a `door_note` directive's sealed note.
    pub fn seal_note(&self, p: &dyn Primitives, text: &str) -> Option<String> {
        crate::door::sealed_note(p, &self.keys, &self.room_id, text)
    }

    /// The ids of every listed knock, in the order they knocked.
    pub fn ids(&self) -> Vec<String> {
        self.list.iter().map(|k| k.id.clone()).collect()
    }
}

impl Host {
    pub fn new(origin: &str, room_id: &str, token: &str, secret: [u8; 16]) -> Self {
        Self {
            origin: origin.to_owned(),
            room_id: room_id.to_owned(),
            group_id: room_id.as_bytes().to_vec(),
            token: token.to_owned(),
            secret,
            names: BTreeMap::new(),
            invites: Invites::Settled,
            live: None,
            listing: false,
        }
    }

    /// Back in its seat under a new connection's `token`. A change of the
    /// invites the server had not answered is asked again.
    pub fn reclaimed(
        &mut self,
        send: &mut dyn FnMut(&Message) -> Result<(), End>,
        token: &str,
    ) -> Result<Option<InviteLink>, End> {
        token.clone_into(&mut self.token);
        let link = match std::mem::replace(&mut self.invites, Invites::Settled) {
            Invites::Settled => None,
            Invites::Creating | Invites::Rotating => self.change_invites(send, true)?,
            Invites::Revoking => self.change_invites(send, false)?,
            Invites::RevokingOne(id) => {
                self.revoke_invite(send, &id)?;
                None
            }
        };
        if self.listing && self.invites_settled() {
            self.list_invites(send)?;
        }
        Ok(link)
    }

    /// The server's answer to a change of the invites is in: a Let in may
    /// go. Revoking turns away everyone at the door, so one asked meanwhile
    /// waits (admission/host.ts, rules A and B; an admission here goes out
    /// whole, so a change never crosses one).
    pub fn invites_settled(&self) -> bool {
        self.invites == Invites::Settled
    }

    /// Asks for the room's first invite.
    pub fn create_invite(
        &mut self,
        send: &mut dyn FnMut(&Message) -> Result<(), End>,
    ) -> Result<(), End> {
        self.invites = Invites::Creating;
        send(&Message::of(TYPE_INVITE_CREATE))
    }

    /// Revokes every invite link (app.js `hostRevokeAllInvites`) and, to
    /// `renew`, makes a fresh one (`hostRotateInvite`). Nothing while an
    /// earlier change is on its way.
    pub fn change_invites(
        &mut self,
        send: &mut dyn FnMut(&Message) -> Result<(), End>,
        renew: bool,
    ) -> Result<Option<InviteLink>, End> {
        if !self.invites_settled() {
            return Ok(None);
        }
        self.invites = if renew {
            Invites::Rotating
        } else {
            Invites::Revoking
        };
        send(&Message {
            all: true,
            ..Message::of(TYPE_INVITE_REVOKE)
        })?;
        Ok(renew.then_some(InviteLink::Making))
    }

    /// Asks for every invite the room holds; the answer comes as
    /// `invite-list-resp`, and again after each change from now on.
    pub fn list_invites(
        &mut self,
        send: &mut dyn FnMut(&Message) -> Result<(), End>,
    ) -> Result<(), End> {
        self.listing = true;
        send(&Message::of(TYPE_INVITE_LIST))
    }

    /// Revokes the one invite `id`: whoever waits with it is turned away.
    /// False while an earlier change is on its way, for the caller to ask
    /// again once it settles.
    pub fn revoke_invite(
        &mut self,
        send: &mut dyn FnMut(&Message) -> Result<(), End>,
        id: &str,
    ) -> Result<bool, End> {
        if !self.invites_settled() {
            return Ok(false);
        }
        self.invites = Invites::RevokingOne(id.to_owned());
        send(&Message {
            invite: Some(InvitePayload {
                invite_id: id.to_owned(),
                ..InvitePayload::default()
            }),
            ..Message::of(TYPE_INVITE_REVOKE)
        })?;
        Ok(true)
    }

    /// `invite-list-resp`: the rows, newest first.
    pub fn invite_rows(&self, m: &Message) -> Vec<InviteRow> {
        let mut rows: Vec<InviteRow> = m
            .invites
            .iter()
            .map(|i| InviteRow {
                id: i.invite_id.clone(),
                status: i.status.clone(),
                created_at: i.created_at,
                expires_at: i.expires_at,
                uses: i.uses,
                max_uses: i.max_uses,
                current: self.live.as_deref() == Some(i.invite_id.as_str()),
            })
            .collect();
        rows.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        rows
    }

    /// `invite-created`, `invite-revoked`, or `invite-rotated` (a removal
    /// renewed the link on the server): what the share panel shows now.
    pub fn on_invite(
        &mut self,
        send: &mut dyn FnMut(&Message) -> Result<(), End>,
        m: &Message,
    ) -> Result<Option<InviteLink>, End> {
        let link = match m.kind.as_str() {
            TYPE_INVITE_REVOKED if self.invites == Invites::Rotating => {
                self.create_invite(send)?;
                return Ok(None);
            }
            TYPE_INVITE_REVOKED => {
                match std::mem::replace(&mut self.invites, Invites::Settled) {
                    // One link: the panel's own only if it was that one.
                    Invites::RevokingOne(id) if self.live.as_deref() != Some(id.as_str()) => None,
                    _ => {
                        self.live = None;
                        Some(InviteLink::Revoked)
                    }
                }
            }
            // A change on its way that retires every link retires this one
            // too; one that retires a single link does not.
            kind if kind != TYPE_INVITE_CREATED
                && !self.invites_settled()
                && !matches!(self.invites, Invites::RevokingOne(_)) =>
            {
                return Ok(None)
            }
            kind => {
                if kind == TYPE_INVITE_CREATED {
                    self.invites = Invites::Settled;
                }
                m.invite.as_ref().map(|i| {
                    self.live = Some(i.invite_id.clone());
                    InviteLink::Live(self.link(i))
                })
            }
        };
        if self.listing {
            send(&Message::of(TYPE_INVITE_LIST))?;
        }
        Ok(link)
    }

    /// The invite link for a server invite (app.js `inviteLink`).
    pub fn link(&self, invite: &InvitePayload) -> String {
        format!(
            "{}/{}#v1.{}.{}.{}",
            self.origin,
            self.room_id,
            invite.invite_id,
            invite.invite_secret,
            *encode_room_secret(&self.secret)
        )
    }

    /// The host's answer to `id`'s knock. A key package that can't be fetched
    /// leaves the knock waiting for another Let in (R2-M2).
    pub fn answer(
        &mut self,
        p: &dyn Primitives,
        mls: &mut cloche_mls::Client,
        send: &mut dyn FnMut(&Message) -> Result<(), End>,
        (knocks, id): (&mut Knocks, &str),
        answer: Answer,
    ) -> Result<Answered, End> {
        let Some(at) = knocks.list.iter().position(|k| k.id == id) else {
            return Ok(Answered::Door);
        };
        let keys = &knocks.keys;
        let k = &knocks.list[at];
        let f = KnockFields {
            room_id: &self.room_id,
            client_id: &k.id,
            kp_hash: k.kp_hash,
            knock_id: k.knock_id,
        };
        let decision = match answer {
            Answer::NotNow => Some(Decision::NotNow),
            Answer::Deny => Some(Decision::Denied),
            Answer::LetIn => None,
        };
        let outcome = |d: Decision| -> Result<Message, End> {
            Ok(Message {
                outcome: Some(host_outcome(p, keys, &f, d).map_err(|_| End::Local)?),
                to: f.client_id.to_owned(),
                ..Message::of(TYPE_OUTCOME)
            })
        };
        if let Some(d) = decision {
            send(&outcome(d)?)?;
            return Ok(knocks.done(at, Answered::Door));
        }
        let Ok(kp) = fetch_key_package(&self.origin, &self.room_id, &self.token, &k.id) else {
            return Ok(Answered::Door);
        };
        // The package must be the one the knock's proof named.
        if p.sha256(&kp).ok() != Some(k.kp_hash) {
            send(&outcome(Decision::IncompatibleClient)?)?;
            return Ok(knocks.done(at, Answered::Door));
        }
        let added = match mls.add_member(&self.group_id, &kp, k.id.as_bytes()) {
            Ok(added) => added,
            Err(cloche_mls::MlsError::Guest(_)) => {
                send(&outcome(Decision::IncompatibleClient)?)?;
                return Ok(knocks.done(at, Answered::Door));
            }
            Err(_) => return Err(End::Local),
        };
        send(&Message {
            data: b64(&added.commit),
            ..Message::of(TYPE_MLS_COMMIT)
        })?;
        let admit = host_admit(p, keys, &f, &added.welcome).map_err(|_| End::Local)?;
        send(&Message {
            to: k.id.clone(),
            data: b64(&added.welcome),
            admit: Some(admit),
            ..Message::of(TYPE_MLS_WELCOME)
        })?;
        if let Some(name) = &k.name {
            self.names.insert(k.id.clone(), name.clone());
        }
        Ok(knocks.done(at, Answered::LetIn))
    }

    /// Commits `id` out of the group (app.js `removeMember`): a departure, or
    /// a leaf whose Welcome the server refused. True when the group moved.
    pub fn remove(
        &mut self,
        mls: &mut cloche_mls::Client,
        send: &mut dyn FnMut(&Message) -> Result<(), End>,
        id: &str,
    ) -> Result<bool, End> {
        self.names.remove(id);
        let leaves: Vec<u32> = mls
            .members(&self.group_id)
            .unwrap_or_default()
            .into_iter()
            .filter(|m| m.identity == id.as_bytes())
            .map(|m| m.index)
            .collect();
        if leaves.is_empty() {
            return Ok(false);
        }
        let commit = mls
            .remove_members(&self.group_id, &leaves)
            .map_err(|_| End::Local)?;
        send(&Message {
            data: b64(&commit),
            ..Message::of(TYPE_MLS_COMMIT)
        })?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustwinui_engine::guest::{new_client_id, prepare_knock};
    use rustwinui_engine::invite::parse_invite;

    fn host() -> (Host, Knocks, String) {
        let p = cloche_primitives::backend();
        let room = new_client_id(p).unwrap();
        let host = Host::new("https://meet.example", &room, "t", [7; 16]);
        let knocks = Knocks::new(p, &[7; 16], &room).unwrap();
        let link = host.link(&InvitePayload {
            invite_id: "0123456789abcdefghij_-".into(),
            invite_secret: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopq".into(),
        });
        (host, knocks, link)
    }

    fn knock(link: &str, id: &str, name: &str) -> Message {
        let p = cloche_primitives::backend();
        let invite = parse_invite(link).unwrap();
        let mls = cloche_mls::Client::new(id.as_bytes()).unwrap();
        let kp = mls.key_package().unwrap();
        let (mut m, _) = prepare_knock(p, &invite, id, &kp, name).unwrap();
        m.client_id = id.to_owned();
        m
    }

    #[test]
    fn the_invites_change_one_at_a_time() {
        use rustwinui_engine::protocol::TYPE_INVITE_ROTATED;
        let (mut host, _, _) = host();
        let mut sent: Vec<Message> = Vec::new();
        let mut send = |m: &Message| {
            sent.push(m.clone());
            Ok(())
        };
        let heard = |kind: &str, id: &str| Message {
            invite: Some(InvitePayload {
                invite_id: id.into(),
                invite_secret: "s".into(),
            }),
            ..Message::of(kind)
        };
        let live = |l: Option<InviteLink>| match l {
            Some(InviteLink::Live(link)) => link.contains("#v1.").then_some(link),
            _ => None,
        };
        host.create_invite(&mut send).unwrap();
        assert!(!host.invites_settled());
        let first = host.on_invite(&mut send, &heard(TYPE_INVITE_CREATED, "one"));
        assert!(live(first.unwrap()).unwrap().contains("#v1.one.s."));
        assert!(host.invites_settled());

        // A fresh link: revoke, then create; nothing else starts meanwhile,
        // and a link a removal made in between is not shown.
        assert_eq!(
            host.change_invites(&mut send, true),
            Ok(Some(InviteLink::Making))
        );
        assert_eq!(host.change_invites(&mut send, false), Ok(None));
        let between = host.on_invite(&mut send, &heard(TYPE_INVITE_ROTATED, "kick"));
        assert_eq!(between, Ok(None));
        let revoked = host.on_invite(&mut send, &heard(TYPE_INVITE_REVOKED, "*"));
        assert_eq!(revoked, Ok(None));
        assert!(!host.invites_settled());
        let second = host.on_invite(&mut send, &heard(TYPE_INVITE_CREATED, "two"));
        assert!(live(second.unwrap()).unwrap().contains("#v1.two.s."));

        // No link at all, then a removal's own rotation once settled.
        assert_eq!(host.change_invites(&mut send, false), Ok(None));
        let revoked = host.on_invite(&mut send, &heard(TYPE_INVITE_REVOKED, "*"));
        assert_eq!(revoked, Ok(Some(InviteLink::Revoked)));
        assert!(host.invites_settled());
        let kicked = host.on_invite(&mut send, &heard(TYPE_INVITE_ROTATED, "three"));
        assert!(live(kicked.unwrap()).is_some());

        let kinds: Vec<(&str, bool)> = sent.iter().map(|m| (m.kind.as_str(), m.all)).collect();
        assert_eq!(
            kinds,
            [
                ("invite-create", false),
                ("invite-revoke", true),
                ("invite-create", false),
                ("invite-revoke", true),
            ]
        );
    }

    #[test]
    fn the_invite_list_follows_each_change_and_one_link_can_go() {
        use rustwinui_engine::protocol::{InviteSummary, TYPE_INVITE_ROTATED};
        let (mut host, _, _) = host();
        let mut sent: Vec<Message> = Vec::new();
        let mut send = |m: &Message| {
            sent.push(m.clone());
            Ok(())
        };
        let heard = |kind: &str, id: &str| Message {
            invite: Some(InvitePayload {
                invite_id: id.into(),
                invite_secret: "s".into(),
            }),
            ..Message::of(kind)
        };
        host.create_invite(&mut send).unwrap();
        host.on_invite(&mut send, &heard(TYPE_INVITE_CREATED, "one"))
            .unwrap();
        host.list_invites(&mut send).unwrap();

        // The answer: newest first, the panel's own link marked.
        let summary = |id: &str, at: i64| InviteSummary {
            invite_id: id.into(),
            status: "active".into(),
            created_at: at,
            ..InviteSummary::default()
        };
        let rows = host.invite_rows(&Message {
            invites: vec![summary("old", 10), summary("one", 20)],
            ..Message::of("invite-list-resp")
        });
        assert_eq!(
            rows.iter()
                .map(|r| (r.id.as_str(), r.current))
                .collect::<Vec<_>>(),
            [("one", true), ("old", false)]
        );

        // Another link goes; the panel's stays, and a Let in waits meanwhile.
        assert_eq!(host.revoke_invite(&mut send, "old"), Ok(true));
        assert!(!host.invites_settled());
        assert_eq!(host.change_invites(&mut send, true), Ok(None));
        assert_eq!(host.revoke_invite(&mut send, "one"), Ok(false));
        // A removal's rotation in between is kept: one link going doesn't retire it.
        let kicked = host.on_invite(&mut send, &heard(TYPE_INVITE_ROTATED, "two"));
        assert!(matches!(kicked, Ok(Some(InviteLink::Live(_)))));
        assert_eq!(
            host.on_invite(&mut send, &heard(TYPE_INVITE_REVOKED, "old")),
            Ok(None)
        );
        assert!(host.invites_settled());

        // The panel's own link goes: no link until the next.
        assert_eq!(host.revoke_invite(&mut send, "two"), Ok(true));
        assert_eq!(
            host.on_invite(&mut send, &heard(TYPE_INVITE_REVOKED, "two")),
            Ok(Some(InviteLink::Revoked))
        );

        // Back in its seat mid-revoke: asked again, and the list too.
        host.revoke_invite(&mut send, "x").unwrap();
        host.reclaimed(&mut send, "t2").unwrap();
        host.on_invite(&mut send, &heard(TYPE_INVITE_REVOKED, "x"))
            .unwrap();

        let kinds: Vec<&str> = sent.iter().map(|m| m.kind.as_str()).collect();
        assert_eq!(
            kinds,
            [
                "invite-create",
                "invite-list",
                "invite-revoke",
                "invite-list",
                "invite-list",
                "invite-revoke",
                "invite-list",
                "invite-revoke",
                "invite-revoke",
                "invite-list",
            ]
        );
        let revoked: Vec<&str> = sent
            .iter()
            .filter(|m| m.kind == "invite-revoke" && !m.all)
            .filter_map(|m| m.invite.as_ref().map(|i| i.invite_id.as_str()))
            .collect();
        assert_eq!(revoked, ["old", "two", "x", "x"]);
    }

    #[test]
    fn a_knock_shows_its_name_and_a_bad_one_is_dropped() {
        let p = cloche_primitives::backend();
        let (_, mut knocks, link) = host();
        assert!(link.starts_with("https://meet.example/"));
        assert!(knocks.on_knock(p, &knock(&link, "g1", "Ama")));
        let mut forged = knock(&link, "g2", "Bo");
        forged.client_id = "g3".into();
        assert!(!knocks.on_knock(p, &forged));
        assert_eq!(
            knocks.waiting(),
            vec![Waiting {
                id: "g1".into(),
                name: Some("Ama".into()),
                returning: false,
                busy: false,
                peek: None,
            }]
        );
    }

    #[test]
    fn an_answered_knock_is_gone_and_not_shown_again() {
        let p = cloche_primitives::backend();
        let (mut host, mut knocks, link) = host();
        let k = knock(&link, "g1", "Ama");
        knocks.on_knock(p, &k);
        let mut mls = cloche_mls::Client::new(b"h").unwrap();
        let mut sent = Vec::new();
        let mut send = |m: &Message| {
            sent.push(m.clone());
            Ok(())
        };
        let a = host
            .answer(p, &mut mls, &mut send, (&mut knocks, "g1"), Answer::NotNow)
            .unwrap();
        assert!(matches!(a, Answered::Door));
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].kind, TYPE_OUTCOME);
        assert_eq!(sent[0].outcome.as_ref().unwrap().decision, "not-now");
        assert!(knocks.waiting().is_empty());
        assert!(!knocks.on_knock(p, &k));
    }

    #[test]
    fn a_withdrawn_knock_leaves_the_door() {
        let p = cloche_primitives::backend();
        let (_, mut knocks, link) = host();
        let k = knock(&link, "g1", "Ama");
        knocks.on_knock(p, &k);
        assert!(knocks.withdrawn(&k));
        assert!(knocks.waiting().is_empty());
    }

    #[test]
    fn the_peephole_keeps_the_latest_peek_of_a_listed_knock() {
        use crate::door::{GuestDoor, Showing};
        let p = cloche_primitives::backend();
        let (_, mut knocks, link) = host();
        let k = knock(&link, "g1", "Ama");
        knocks.on_knock(p, &k);
        let room = knocks.room_id.clone();
        let mut door = GuestDoor::new(p, (&[7; 16], &room), "g1", &k, None).unwrap();
        let show = Showing {
            camera: true,
            mic: false,
            preview_off: false,
            image: Some(&[1, 2, 3]),
        };
        let mut first = door.peek(p, &show).unwrap();
        let mut second = door.peek(p, &show).unwrap();
        second.client_id = "g1".into();
        // From someone else, about g1's knock: dropped.
        first.client_id = "g2".into();
        assert!(!knocks.on_peek(p, &first));
        assert!(knocks.on_peek(p, &second));
        first.client_id = "g1".into();
        assert!(!knocks.on_peek(p, &first), "older than the last");
        assert!(!knocks.on_peek(p, &second), "a replay");
        let Some(Peephole::Seen(snap)) = knocks.waiting()[0].peek.clone() else {
            panic!("no peek");
        };
        assert!(snap.camera && !snap.mic && snap.rules_met);
        assert_eq!(snap.image.as_deref(), Some(&[1, 2, 3][..]));
        // Under another room's secret it does not open.
        let mut other = GuestDoor::new(p, (&[8; 16], &room), "g1", &k, None).unwrap();
        for _ in 0..3 {
            other.peek(p, &show);
        }
        let mut forged = other.peek(p, &show).unwrap();
        forged.client_id = "g1".into();
        assert!(knocks.on_peek(p, &forged));
        assert_eq!(knocks.waiting()[0].peek, Some(Peephole::Unreadable));
    }

    #[test]
    fn a_relayed_answer_greys_the_row_until_refused() {
        let p = cloche_primitives::backend();
        let (_, mut knocks, link) = host();
        knocks.on_knock(p, &knock(&link, "g1", "Ama"));
        knocks.on_knock(p, &knock(&link, "g2", "Bo"));
        assert!(knocks.relayed("g1"));
        assert!(!knocks.relayed("g9"));
        let busy = |k: &Knocks| k.waiting().iter().map(|w| w.busy).collect::<Vec<_>>();
        assert_eq!(busy(&knocks), [true, false]);
        assert!(!knocks.free(None)); // not yet expired
        assert!(knocks.free(Some("g1")));
        assert_eq!(busy(&knocks), [false, false]);
        assert!(knocks.relayed("")); // admit all
        assert_eq!(busy(&knocks), [true, true]);
        assert!(knocks.free(Some("")));
        assert_eq!(knocks.ids(), ["g1", "g2"]);
        assert!(knocks.clear());
        assert!(!knocks.clear());
    }
}
