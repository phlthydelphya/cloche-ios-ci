//! End to end against a real meet-signal: a guest knocks with a real X-Wing
//! KeyPackage, a host (the engine's host-side checks, standing in for the web
//! host) verifies the proof, opens the sealed name and answers "not now" with a
//! tag, and the guest verifies that tag. Every byte crosses the real server.
//!
//! Run: scripts/e2e-signal.sh  (sets CLOCHE_E2E_ORIGIN and runs with --ignored)

use std::time::Duration;

use cloche_net::{create_room, upload_key_package, Signal};
use rustwinui_engine::admission::{
    open_display_name, verify_knock_proof, AdmissionKeys, Decision, KnockFields,
};
use rustwinui_engine::guest::{
    host_outcome, new_client_id, prepare_knock, read_outcome, KnockAnswer,
};
use rustwinui_engine::invite::{encode_room_secret, parse_invite};
use rustwinui_engine::protocol::{
    unb64, unb64_vec, Message, TYPE_INVITE_CREATE, TYPE_INVITE_CREATED, TYPE_KNOCK, TYPE_OUTCOME,
};

const T: Duration = Duration::from_secs(10);

#[test]
#[ignore = "needs a running meet-signal: scripts/e2e-signal.sh"]
fn guest_knocks_host_answers_not_now() {
    let origin = std::env::var("CLOCHE_E2E_ORIGIN").expect("CLOCHE_E2E_ORIGIN");
    let p = cloche_primitives::backend();

    // Host: create the room, hold S, connect with the creator token, make an invite.
    let room = new_client_id(p).unwrap(); // 22 base64url characters, like the web's room ids
    let creator = create_room(&origin, &room, None, None).expect("create room");
    let mut secret = [0u8; 16];
    p.random(&mut secret).unwrap();
    let host_id = new_client_id(p).unwrap();
    let (mut host, _joined) =
        Signal::connect(&origin, &room, &host_id, Some(&creator)).expect("host connects");
    host.send(&Message::of(TYPE_INVITE_CREATE)).unwrap();
    let created = host
        .recv_kind(TYPE_INVITE_CREATED, T)
        .expect("invite created");
    let inv = created.invite.expect("invite payload");
    let link = format!(
        "{origin}/{room}#v1.{}.{}.{}",
        inv.invite_id,
        inv.invite_secret,
        *encode_room_secret(&secret)
    );

    // Guest: parse the link, connect, upload a real KeyPackage, knock.
    let invite = parse_invite(&link).expect("guest parses the host's link");
    let guest_id = new_client_id(p).unwrap();
    let (mut guest, joined) = Signal::visit(
        invite.origin(),
        invite.room_id(),
        &guest_id,
        &invite.payload(),
        "",
    )
    .expect("guest connects");
    let mls = cloche_mls::Client::new(guest_id.as_bytes()).unwrap();
    let kp = mls.key_package().unwrap();
    upload_key_package(
        invite.origin(),
        invite.room_id(),
        &joined.token,
        &guest_id,
        &kp,
    )
    .expect("key package stored");
    let (knock, pending) = prepare_knock(p, &invite, &guest_id, &kp, "Mina Okafor").unwrap();
    guest.send(&knock).unwrap();

    // Host: the knock arrives through the server; check it as the web host does.
    let got = host.recv_kind(TYPE_KNOCK, T).expect("host sees the knock");
    assert_eq!(got.client_id, guest_id);
    let k = got.knock.unwrap();
    let host_keys = AdmissionKeys::derive(p, &secret, &room).unwrap();
    let f = KnockFields {
        room_id: &room,
        client_id: &guest_id,
        kp_hash: unb64(&k.kp_hash).unwrap(),
        knock_id: unb64(&k.knock_id).unwrap(),
    };
    assert_eq!(
        f.kp_hash,
        p.sha256(&kp).unwrap(),
        "kpHash binds the uploaded package"
    );
    assert!(
        verify_knock_proof(p, &host_keys, &f, &unb64::<32>(&k.proof).unwrap()).unwrap(),
        "proof verifies"
    );
    let name = open_display_name(
        p,
        &host_keys,
        &room,
        &guest_id,
        &unb64_vec(&k.name_ct, 1024).unwrap(),
    );
    assert_eq!(
        name.as_deref(),
        Some("Mina Okafor"),
        "only the host can read the name"
    );

    let outcome = host_outcome(p, &host_keys, &f, Decision::NotNow).unwrap();
    host.send(&Message {
        outcome: Some(outcome),
        ..Message::of(TYPE_OUTCOME)
    })
    .unwrap();

    // Guest: the answer comes back through the server, and its tag verifies.
    let answer = guest.recv_kind(TYPE_OUTCOME, T).expect("guest hears back");
    assert_eq!(
        read_outcome(p, &pending, &answer.outcome.unwrap()),
        KnockAnswer::Host(Decision::NotNow)
    );

    guest.close();
    host.close();
}
