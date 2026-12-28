//! End to end against a real meet-signal: a native host lets a native guest in.
//! The guest knocks; the host checks the proof, fetches the guest's KeyPackage
//! through the server, checks it is the one the knock named, adds it to the
//! group (the room id) and sends the commit and the Welcome with `admitAuth`.
//! The guest checks the pair, joins, runs the post-join checks, announces ready,
//! and both hold the same SFrame base key.
//!
//! Run: scripts/e2e-signal.sh

use std::time::Duration;

use cloche_net::{create_room, fetch_key_package, upload_key_package, Signal};
use rustwinui_engine::admission::{verify_knock_proof, AdmissionKeys, KnockFields};
use rustwinui_engine::guest::{
    check_welcome, host_admit, new_client_id, post_join_check, prepare_knock, WelcomeVerdict,
};
use rustwinui_engine::invite::{encode_room_secret, parse_invite};
use rustwinui_engine::protocol::{
    b64, unb64, unb64_vec, Message, TYPE_INVITE_CREATE, TYPE_INVITE_CREATED, TYPE_KNOCK,
    TYPE_MEMBER_JOINED, TYPE_MLS_COMMIT, TYPE_MLS_WELCOME, TYPE_READY,
};

const T: Duration = Duration::from_secs(10);
const SFRAME_BASE_KEY: &str = "SFrame 1.0 Base Key";

#[test]
#[ignore = "needs a running meet-signal: scripts/e2e-signal.sh"]
fn host_lets_the_guest_in() {
    let origin = std::env::var("CLOCHE_E2E_ORIGIN").expect("CLOCHE_E2E_ORIGIN");
    let p = cloche_primitives::backend();

    // Host: room, secret, connection, its own package, ready, group, invite.
    let room = new_client_id(p).unwrap();
    let creator = create_room(&origin, &room, None, None).unwrap();
    let mut secret = [0u8; 16];
    p.random(&mut secret).unwrap();
    let host_id = new_client_id(p).unwrap();
    let (mut host, host_joined) =
        Signal::connect(&origin, &room, &host_id, Some(&creator)).unwrap();
    let mut host_mls = cloche_mls::Client::new(host_id.as_bytes()).unwrap();
    upload_key_package(
        &origin,
        &room,
        &host_joined.token,
        &host_id,
        &host_mls.key_package().unwrap(),
    )
    .unwrap();
    host.send(&Message::of(TYPE_READY)).unwrap();
    host_mls.create_group(room.as_bytes()).unwrap();
    host.send(&Message::of(TYPE_INVITE_CREATE)).unwrap();
    let inv = host
        .recv_kind(TYPE_INVITE_CREATED, T)
        .unwrap()
        .invite
        .unwrap();
    let link = format!(
        "{origin}/{room}#v1.{}.{}.{}",
        inv.invite_id,
        inv.invite_secret,
        *encode_room_secret(&secret)
    );

    // Guest: knock.
    let invite = parse_invite(&link).unwrap();
    let guest_id = new_client_id(p).unwrap();
    let (mut guest, guest_joined) = Signal::visit(
        invite.origin(),
        invite.room_id(),
        &guest_id,
        &invite.payload(),
        "",
    )
    .unwrap();
    let mut guest_mls = cloche_mls::Client::new(guest_id.as_bytes()).unwrap();
    let kp = guest_mls.key_package().unwrap();
    upload_key_package(
        invite.origin(),
        invite.room_id(),
        &guest_joined.token,
        &guest_id,
        &kp,
    )
    .unwrap();
    let (knock, pending) = prepare_knock(p, &invite, &guest_id, &kp, "Théo").unwrap();
    guest.send(&knock).unwrap();

    // Host: check the knock, take the package the knock named, add it.
    let got = host.recv_kind(TYPE_KNOCK, T).unwrap();
    let k = got.knock.unwrap();
    let host_keys = AdmissionKeys::derive(p, &secret, &room).unwrap();
    let f = KnockFields {
        room_id: &room,
        client_id: &got.client_id,
        kp_hash: unb64(&k.kp_hash).unwrap(),
        knock_id: unb64(&k.knock_id).unwrap(),
    };
    assert!(verify_knock_proof(p, &host_keys, &f, &unb64::<32>(&k.proof).unwrap()).unwrap());
    let fetched = fetch_key_package(&origin, &room, &host_joined.token, &got.client_id).unwrap();
    assert_eq!(
        p.sha256(&fetched).unwrap(),
        f.kp_hash,
        "the server handed over the package the knock named"
    );
    assert!(
        fetch_key_package(&origin, &room, &host_joined.token, &got.client_id).is_err(),
        "packages are single use"
    );
    let added = host_mls
        .add_member(room.as_bytes(), &fetched, got.client_id.as_bytes())
        .unwrap();
    host.send(&Message {
        data: b64(&added.commit),
        ..Message::of(TYPE_MLS_COMMIT)
    })
    .unwrap();
    let admit = host_admit(p, &host_keys, &f, &added.welcome).unwrap();
    host.send(&Message {
        to: got.client_id.clone(),
        data: b64(&added.welcome),
        admit: Some(admit),
        ..Message::of(TYPE_MLS_WELCOME)
    })
    .unwrap();

    // Guest: check the pair, join, run the post-join checks, announce ready.
    let w = guest.recv_kind(TYPE_MLS_WELCOME, T).unwrap();
    let welcome = unb64_vec(&w.data, 1 << 20).unwrap();
    assert_eq!(
        check_welcome(p, &pending, w.admit.as_ref(), &welcome),
        WelcomeVerdict::Join
    );
    assert!(w.seq >= 1, "the Welcome carries the commit order");
    let joined = guest_mls.join_from_welcome(&welcome).unwrap();
    post_join_check(
        &room,
        &joined.group_id,
        &joined.latch_host_key,
        &joined.member_signature_keys,
    )
    .expect("group id and latch_host check out");
    // The host's fetch used up the first package, and the server refuses ready
    // without one (app.js joinedFromWelcome): upload a fresh one first.
    let fresh = guest_mls.key_package().unwrap();
    upload_key_package(
        invite.origin(),
        invite.room_id(),
        &guest_joined.token,
        &guest_id,
        &fresh,
    )
    .unwrap();
    guest.send(&Message::of(TYPE_READY)).unwrap();

    let announced = host.recv_kind(TYPE_MEMBER_JOINED, T).unwrap();
    assert_eq!(announced.client_id, guest_id);
    assert_eq!(
        guest_mls
            .export_secret(room.as_bytes(), SFRAME_BASE_KEY, 16)
            .unwrap(),
        host_mls
            .export_secret(room.as_bytes(), SFRAME_BASE_KEY, 16)
            .unwrap(),
        "both hold the same media base key"
    );

    guest.close();
    host.close();
}
