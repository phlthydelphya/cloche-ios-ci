//! The guest's side of the door: build a knock, then read the answer.
//!
//! Mirrors `client/src/admission/guest.ts` (spec 1.5, 2.5, 3.3). The KeyPackage
//! leaves the device only through the key-package store; the knock carries its
//! hash. The display name leaves only sealed under `K_name`. A host decision is
//! believed only if its tag verifies under `K_admit`; an untagged outcome is
//! believed only for the decisions the server itself issues, which say nothing
//! about the host.

use cloche_primitives::{Primitives, Result};

use crate::admission::{
    admit_auth, decision_tag, knock_proof, new_knock_id, seal_display_name, verify_admit_auth,
    verify_decision_tag, AdmissionKeys, Decision, KnockFields, KNOCK_ID_LEN, KP_HASH_LEN,
};
use crate::invite::Invite;
use crate::protocol::{b64, unb64, Admit, Knock, Message, Outcome, TYPE_KNOCK};

/// Longest display name sent, in UTF-8 bytes (the web caps names at 64).
pub const MAX_NAME_BYTES: usize = 64;

/// What the guest keeps between sending a knock and reading its answer.
pub struct PendingKnock {
    room_id: String,
    client_id: String,
    kp_hash: [u8; KP_HASH_LEN],
    knock_id: [u8; KNOCK_ID_LEN],
    keys: AdmissionKeys,
}

impl std::fmt::Debug for PendingKnock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingKnock")
            .field("room_id", &self.room_id)
            .finish_non_exhaustive()
    }
}

impl PendingKnock {
    fn fields(&self) -> KnockFields<'_> {
        KnockFields {
            room_id: &self.room_id,
            client_id: &self.client_id,
            kp_hash: self.kp_hash,
            knock_id: self.knock_id,
        }
    }

    pub fn knock_id_b64(&self) -> String {
        b64(&self.knock_id)
    }
}

/// Builds the `knock` message for `invite`, as `client_id`, offering `key_package`.
pub fn prepare_knock(
    p: &dyn Primitives,
    invite: &Invite,
    client_id: &str,
    key_package: &[u8],
    display_name: &str,
) -> Result<(Message, PendingKnock)> {
    let name = trim_to_bytes(display_name.trim(), MAX_NAME_BYTES);
    let keys = AdmissionKeys::derive(p, invite.room_secret(), invite.room_id())?;
    let pending = PendingKnock {
        room_id: invite.room_id().to_owned(),
        client_id: client_id.to_owned(),
        kp_hash: p.sha256(key_package)?,
        knock_id: new_knock_id(p)?,
        keys,
    };
    let f = pending.fields();
    let knock = Knock {
        knock_id: b64(&f.knock_id),
        kp_hash: b64(&f.kp_hash),
        proof: b64(&knock_proof(p, &pending.keys, &f)?),
        name_ct: b64(&seal_display_name(
            p,
            &pending.keys,
            f.room_id,
            f.client_id,
            name,
        )?),
        invite: Some(invite.payload()),
        returning: false,
        return_pass: String::new(),
    };
    Ok((
        Message {
            knock: Some(knock),
            ..Message::of(TYPE_KNOCK)
        },
        pending,
    ))
}

/// How a knock ended, as the guest may believe it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KnockAnswer {
    /// The host decided, and the tag proves an S-holder said it.
    Host(Decision),
    /// The server ended the knock: expired, no-host, full, invite-invalid or locked.
    Server(ServerOutcome),
    /// Not for this knock, or a host decision whose tag does not verify: ignore it.
    Ignore,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerOutcome {
    Expired,
    NoHost,
    Full,
    InviteInvalid,
    Locked,
}

fn host_decision(s: &str) -> Option<Decision> {
    Some(match s {
        "not-now" => Decision::NotNow,
        "denied" => Decision::Denied,
        "password" => Decision::Password,
        "incompatible-client" => Decision::IncompatibleClient,
        _ => return None,
    })
}

fn server_outcome(s: &str) -> Option<ServerOutcome> {
    Some(match s {
        "expired" => ServerOutcome::Expired,
        "no-host" => ServerOutcome::NoHost,
        "full" => ServerOutcome::Full,
        "invite-invalid" => ServerOutcome::InviteInvalid,
        "locked" => ServerOutcome::Locked,
        _ => return None,
    })
}

/// Reads an `outcome` for `pending`. Fail closed: anything unproven is `Ignore`.
pub fn read_outcome(p: &dyn Primitives, pending: &PendingKnock, outcome: &Outcome) -> KnockAnswer {
    let Some(id) = unb64::<KNOCK_ID_LEN>(&outcome.knock_id) else {
        return KnockAnswer::Ignore;
    };
    if !cloche_primitives::constant_time_eq(&id, &pending.knock_id) {
        return KnockAnswer::Ignore;
    }
    if let Some(d) = host_decision(&outcome.decision) {
        return match unb64::<32>(&outcome.tag) {
            Some(t)
                if matches!(
                    verify_decision_tag(p, &pending.keys, &pending.fields(), d, &t),
                    Ok(true)
                ) =>
            {
                KnockAnswer::Host(d)
            }
            _ => KnockAnswer::Ignore,
        };
    }
    match (server_outcome(&outcome.decision), outcome.tag.is_empty()) {
        (Some(s), true) => KnockAnswer::Server(s),
        _ => KnockAnswer::Ignore,
    }
}

/// What the guest may do with a Welcome (spec 1.6, guest.ts `receive`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WelcomeVerdict {
    /// The pair `{welcome, admitAuth}` verifies: join, then run the post-join checks.
    Join,
    /// Not for this knock: drop it.
    Drop,
    /// For this knock, but no admit or an admit that does not verify: keep
    /// waiting (an honest host's later Welcome is still accepted).
    Wait,
}

/// Checks a relayed Welcome before any MLS processing. `welcome` is the bytes
/// exactly as relayed; `admitAuth` binds their SHA-256.
pub fn check_welcome(
    p: &dyn Primitives,
    pending: &PendingKnock,
    admit: Option<&Admit>,
    welcome: &[u8],
) -> WelcomeVerdict {
    let Some(admit) = admit else {
        return WelcomeVerdict::Wait;
    };
    match unb64::<KNOCK_ID_LEN>(&admit.knock_id) {
        Some(id) if cloche_primitives::constant_time_eq(&id, &pending.knock_id) => {}
        _ => return WelcomeVerdict::Drop,
    }
    let (Ok(hash), Some(tag)) = (p.sha256(welcome), unb64::<32>(&admit.admit_auth)) else {
        return WelcomeVerdict::Wait;
    };
    match verify_admit_auth(p, &pending.keys, &pending.fields(), &hash, &tag) {
        Ok(true) => WelcomeVerdict::Join,
        _ => WelcomeVerdict::Wait,
    }
}

/// Why a joined group was refused after joining (both mean "no host" to the guest).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostJoinCheck {
    /// The group's id is not this room's id.
    GroupId,
    /// The `latch_host` key is not any member's signature key.
    LatchHost,
}

/// The two post-join checks (guest.ts `joinAndCheck`). On `Err`, the caller
/// discards the group and returns to the gate.
pub fn post_join_check(
    room_id: &str,
    group_id: &[u8],
    latch_host_key: &[u8],
    member_signature_keys: &[Vec<u8>],
) -> std::result::Result<(), PostJoinCheck> {
    if !cloche_primitives::constant_time_eq(group_id, room_id.as_bytes()) {
        return Err(PostJoinCheck::GroupId);
    }
    if !member_signature_keys
        .iter()
        .any(|k| cloche_primitives::constant_time_eq(k, latch_host_key))
    {
        return Err(PostJoinCheck::LatchHost);
    }
    Ok(())
}

/// Host: the `admit` for a Welcome it is about to send to the knock `f`.
pub fn host_admit(
    p: &dyn Primitives,
    keys: &AdmissionKeys,
    f: &KnockFields<'_>,
    welcome: &[u8],
) -> Result<Admit> {
    let hash = p.sha256(welcome)?;
    Ok(Admit {
        knock_id: b64(&f.knock_id),
        admit_auth: b64(&admit_auth(p, keys, f, &hash)?),
    })
}

/// The host's tag for `d` on a knock it has verified (used by hosts and tests).
pub fn host_outcome(
    p: &dyn Primitives,
    keys: &AdmissionKeys,
    f: &KnockFields<'_>,
    d: Decision,
) -> Result<Outcome> {
    let decision = match d {
        Decision::NotNow => "not-now",
        Decision::Denied => "denied",
        Decision::Password => "password",
        Decision::IncompatibleClient => "incompatible-client",
    };
    Ok(Outcome {
        knock_id: b64(&f.knock_id),
        decision: decision.to_owned(),
        tag: b64(&decision_tag(p, keys, f, d)?),
    })
}

fn trim_to_bytes(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// A fresh client id: 16 random bytes, base64url without padding (22 characters),
/// inside the server's `^[A-Za-z0-9_-]{1,64}$`.
pub fn new_client_id(p: &dyn Primitives) -> Result<String> {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine as _;
    let mut b = [0u8; 16];
    p.random(&mut b)?;
    Ok(URL_SAFE_NO_PAD.encode(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::admission::open_display_name;
    use crate::invite::{encode_room_secret, parse_invite};

    const S: [u8; 16] = [
        0x8a, 0x3f, 0x10, 0x77, 0xc2, 0x05, 0x9e, 0x41, 0xd3, 0x6b, 0x28, 0xf0, 0x1c, 0xae, 0x55,
        0x93,
    ];

    fn invite() -> Invite {
        let link = format!(
            "https://getcloche.app/AbCdEfGhIjKlMnOpQrStUv#v1.0123456789abcdefghij_-.ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopq.{}",
            *encode_room_secret(&S)
        );
        parse_invite(&link).unwrap()
    }

    #[test]
    fn knock_verifies_for_the_host_and_tags_round_trip() {
        for p in cloche_primitives::all_backends() {
            let inv = invite();
            let (msg, pending) =
                prepare_knock(p, &inv, "guest-1", b"key package bytes", "  Mina Okafor  ").unwrap();
            let k = msg.knock.as_ref().unwrap();
            assert_eq!(msg.kind, "knock");
            assert_eq!(
                k.invite.as_ref().unwrap().invite_id,
                "0123456789abcdefghij_-"
            );

            // The host holds S too: it can check the proof and open the name.
            let host_keys = AdmissionKeys::derive(p, &S, inv.room_id()).unwrap();
            let f = KnockFields {
                room_id: inv.room_id(),
                client_id: "guest-1",
                kp_hash: unb64(&k.kp_hash).unwrap(),
                knock_id: unb64(&k.knock_id).unwrap(),
            };
            assert_eq!(f.kp_hash, p.sha256(b"key package bytes").unwrap());
            assert!(crate::admission::verify_knock_proof(
                p,
                &host_keys,
                &f,
                &unb64::<32>(&k.proof).unwrap()
            )
            .unwrap());
            let name = open_display_name(
                p,
                &host_keys,
                inv.room_id(),
                "guest-1",
                &protocol_vec(&k.name_ct),
            );
            assert_eq!(name.as_deref(), Some("Mina Okafor"));

            let out = host_outcome(p, &host_keys, &f, Decision::NotNow).unwrap();
            assert_eq!(
                read_outcome(p, &pending, &out),
                KnockAnswer::Host(Decision::NotNow)
            );

            // A forged or replayed tag, another knock, or a server claiming a host decision: ignored.
            let mut forged = out.clone();
            forged.decision = "denied".into();
            assert_eq!(read_outcome(p, &pending, &forged), KnockAnswer::Ignore);
            let mut untagged = out.clone();
            untagged.tag.clear();
            assert_eq!(read_outcome(p, &pending, &untagged), KnockAnswer::Ignore);
            let mut other = out.clone();
            other.knock_id = b64(&[0u8; 16]);
            assert_eq!(read_outcome(p, &pending, &other), KnockAnswer::Ignore);

            // Server outcomes are believed only untagged and only from the server's own list.
            let srv = Outcome {
                knock_id: out.knock_id.clone(),
                decision: "full".into(),
                tag: String::new(),
            };
            assert_eq!(
                read_outcome(p, &pending, &srv),
                KnockAnswer::Server(ServerOutcome::Full)
            );
            let odd = Outcome {
                decision: "admit".into(),
                ..srv.clone()
            };
            assert_eq!(read_outcome(p, &pending, &odd), KnockAnswer::Ignore);
        }
    }

    #[test]
    fn names_are_trimmed_to_64_bytes_on_a_char_boundary() {
        let long = "é".repeat(40); // 80 bytes
        let t = trim_to_bytes(&long, MAX_NAME_BYTES);
        assert_eq!(t.len(), 64);
        assert!(t.chars().all(|c| c == 'é'));
    }

    #[test]
    fn client_ids_fit_the_server_pattern() {
        let p = cloche_primitives::all_backends()[0];
        let id = new_client_id(p).unwrap();
        assert_eq!(id.len(), 22);
        assert!(id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
    }

    fn protocol_vec(s: &str) -> Vec<u8> {
        crate::protocol::unb64_vec(s, 1024).unwrap()
    }

    #[test]
    fn welcome_needs_the_right_pair() {
        for p in cloche_primitives::all_backends() {
            let inv = invite();
            let (_, pending) = prepare_knock(p, &inv, "guest-1", b"kp", "Mina").unwrap();
            let host_keys = AdmissionKeys::derive(p, &S, inv.room_id()).unwrap();
            let f = pending.fields();
            let welcome = b"welcome bytes exactly as relayed";
            let admit = host_admit(p, &host_keys, &f, welcome).unwrap();
            assert_eq!(
                check_welcome(p, &pending, Some(&admit), welcome),
                WelcomeVerdict::Join
            );

            // Swapped Welcome bytes, no admit, a forged authenticator: keep waiting.
            assert_eq!(
                check_welcome(p, &pending, Some(&admit), b"another group's welcome"),
                WelcomeVerdict::Wait
            );
            assert_eq!(
                check_welcome(p, &pending, None, welcome),
                WelcomeVerdict::Wait
            );
            let mut forged = admit.clone();
            forged.admit_auth = b64(&[0u8; 32]);
            assert_eq!(
                check_welcome(p, &pending, Some(&forged), welcome),
                WelcomeVerdict::Wait
            );
            // Another knock's Welcome: drop.
            let other = Admit {
                knock_id: b64(&[1u8; 16]),
                ..admit
            };
            assert_eq!(
                check_welcome(p, &pending, Some(&other), welcome),
                WelcomeVerdict::Drop
            );
        }
    }

    #[test]
    fn post_join_checks() {
        let host = vec![9u8; 32];
        let members = vec![vec![1u8; 32], host.clone()];
        assert_eq!(post_join_check("room", b"room", &host, &members), Ok(()));
        assert_eq!(
            post_join_check("room", b"other", &host, &members),
            Err(PostJoinCheck::GroupId)
        );
        assert_eq!(
            post_join_check("room", b"room", &[5u8; 32], &members),
            Err(PostJoinCheck::LatchHost)
        );
    }
}
