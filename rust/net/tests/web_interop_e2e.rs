//! Interop with the web client's own code: a host made of client/src/admission
//! and mls-wasm (tests/interop/web_host.mjs) admits this native guest through a
//! real meet-signal. Proves the native KeyPackage, knock proof and sealed name
//! are accepted by the web, and the web's Welcome and admitAuth by the native
//! guest; the epoch authenticators must then match byte for byte.
//!
//! Run: CLOCHE_WEB_MLS=<mls-wasm Node pkg> scripts/e2e-signal.sh

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::time::Duration;

use cloche_net::{create_room, fetch_key_package, upload_key_package, Signal};
use rustwinui_engine::admission::{
    open_display_name, verify_knock_proof, AdmissionKeys, KnockFields,
};
use rustwinui_engine::guest::{
    check_welcome, host_admit, new_client_id, post_join_check, prepare_knock, WelcomeVerdict,
};
use rustwinui_engine::invite::{encode_room_secret, parse_invite};
use rustwinui_engine::protocol::{
    b64, unb64, unb64_vec, Message, TYPE_INVITE_CREATE, TYPE_INVITE_CREATED, TYPE_KNOCK,
    TYPE_MEMBER_JOINED, TYPE_MLS_COMMIT, TYPE_MLS_WELCOME, TYPE_READY,
};

const T: Duration = Duration::from_secs(15);

fn field(line: &str, key: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(line).expect("web host prints JSON");
    v[key].as_str().unwrap_or_default().to_owned()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[test]
#[ignore = "needs meet-signal, the cloche repo and an mls-wasm Node build: scripts/e2e-signal.sh"]
fn web_host_admits_native_guest() {
    let origin = std::env::var("CLOCHE_E2E_ORIGIN").expect("CLOCHE_E2E_ORIGIN");
    let repo = std::env::var("CLOCHE_REPO").expect("CLOCHE_REPO");
    let pkg = std::env::var("CLOCHE_WEB_MLS").expect("CLOCHE_WEB_MLS");
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/interop");
    let mut host = Command::new("node")
        .current_dir(dir)
        .args([
            "--no-warnings",
            "--import",
            "./register.mjs",
            "web_host.mjs",
            &origin,
            &repo,
            &pkg,
        ])
        .stdout(Stdio::piped())
        .spawn()
        .expect("node");
    let mut lines = BufReader::new(host.stdout.take().unwrap()).lines();
    let link = field(&lines.next().expect("link line").unwrap(), "link");

    let p = cloche_primitives::backend();
    let invite = parse_invite(&link).expect("native parses the web's invite link");
    let me = new_client_id(p).unwrap();
    let (mut sig, joined) = Signal::visit(
        invite.origin(),
        invite.room_id(),
        &me,
        &invite.payload(),
        "",
    )
    .unwrap();
    let mut mls = cloche_mls::Client::new(me.as_bytes()).unwrap();
    let kp = mls.key_package().unwrap();
    upload_key_package(invite.origin(), invite.room_id(), &joined.token, &me, &kp).unwrap();
    let (knock, pending) = prepare_knock(p, &invite, &me, &kp, "Ana Lúcia").unwrap();
    sig.send(&knock).unwrap();

    let w = sig
        .recv_kind(TYPE_MLS_WELCOME, T)
        .expect("the web host's Welcome");
    let welcome = unb64_vec(&w.data, 1 << 20).unwrap();
    assert_eq!(
        check_welcome(p, &pending, w.admit.as_ref(), &welcome),
        WelcomeVerdict::Join,
        "web admitAuth verifies natively"
    );
    let j = mls
        .join_from_welcome(&welcome)
        .expect("native joins the web's group");
    post_join_check(
        invite.room_id(),
        &j.group_id,
        &j.latch_host_key,
        &j.member_signature_keys,
    )
    .expect("post-join checks");
    let fresh = mls.key_package().unwrap();
    upload_key_package(
        invite.origin(),
        invite.room_id(),
        &joined.token,
        &me,
        &fresh,
    )
    .unwrap();
    sig.send(&Message::of(TYPE_READY)).unwrap();

    let done = lines.next().expect("result line").unwrap();
    assert_eq!(
        field(&done, "name"),
        "Ana Lúcia",
        "the web host opened the native sealed name"
    );
    assert_eq!(field(&done, "clientId"), me);
    assert_eq!(
        field(&done, "epochAuthenticator"),
        hex(&mls
            .epoch_authenticator(invite.room_id().as_bytes())
            .unwrap()),
        "web and native hold the same group state"
    );
    assert!(host.wait().unwrap().success());
    sig.close();
}

/// A native host's admission of one knock: check it, take the package it named,
/// add it, send the commit and the Welcome with `admitAuth`. Returns the name.
fn admit_one(
    p: &dyn cloche_primitives::Primitives,
    origin: &str,
    room: &str,
    token: &str,
    keys: &AdmissionKeys,
    sig: &mut Signal,
    mls: &mut cloche_mls::Client,
) -> String {
    let got = sig.recv_kind(TYPE_KNOCK, T).expect("a knock");
    let k = got.knock.unwrap();
    let f = KnockFields {
        room_id: room,
        client_id: &got.client_id,
        kp_hash: unb64(&k.kp_hash).unwrap(),
        knock_id: unb64(&k.knock_id).unwrap(),
    };
    assert!(
        verify_knock_proof(p, keys, &f, &unb64::<32>(&k.proof).unwrap()).unwrap(),
        "knock proof"
    );
    let name = open_display_name(
        p,
        keys,
        room,
        &got.client_id,
        &unb64_vec(&k.name_ct, 1024).unwrap(),
    )
    .unwrap();
    let kp = fetch_key_package(origin, room, token, &got.client_id).unwrap();
    assert_eq!(p.sha256(&kp).unwrap(), f.kp_hash);
    let added = mls
        .add_member(room.as_bytes(), &kp, got.client_id.as_bytes())
        .unwrap();
    sig.send(&Message {
        data: b64(&added.commit),
        ..Message::of(TYPE_MLS_COMMIT)
    })
    .unwrap();
    sig.send(&Message {
        to: got.client_id.clone(),
        data: b64(&added.welcome),
        admit: Some(host_admit(p, keys, &f, &added.welcome).unwrap()),
        ..Message::of(TYPE_MLS_WELCOME)
    })
    .unwrap();
    name
}

#[test]
#[ignore = "needs meet-signal, the cloche repo and an mls-wasm Node build: scripts/e2e-signal.sh"]
fn native_host_admits_web_guest_who_follows_the_next_commit() {
    let origin = std::env::var("CLOCHE_E2E_ORIGIN").expect("CLOCHE_E2E_ORIGIN");
    let repo = std::env::var("CLOCHE_REPO").expect("CLOCHE_REPO");
    let pkg = std::env::var("CLOCHE_WEB_MLS").expect("CLOCHE_WEB_MLS");
    let p = cloche_primitives::backend();

    // Native host.
    let room = new_client_id(p).unwrap();
    let creator = create_room(&origin, &room, None, None).unwrap();
    let mut secret = [0u8; 16];
    p.random(&mut secret).unwrap();
    let host_id = new_client_id(p).unwrap();
    let (mut host, hj) = Signal::connect(&origin, &room, &host_id, Some(&creator)).unwrap();
    let mut host_mls = cloche_mls::Client::new(host_id.as_bytes()).unwrap();
    upload_key_package(
        &origin,
        &room,
        &hj.token,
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
    let keys = AdmissionKeys::derive(p, &secret, &room).unwrap();

    // Web guest: knocks with the native host's link, using the web's own code.
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/interop");
    let mut web = Command::new("node")
        .current_dir(dir)
        .args([
            "--no-warnings",
            "--import",
            "./register.mjs",
            "web_guest.mjs",
            &link,
            &repo,
            &pkg,
        ])
        .stdout(Stdio::piped())
        .spawn()
        .expect("node");
    let mut lines = BufReader::new(web.stdout.take().unwrap()).lines();

    let name = admit_one(
        p,
        &origin,
        &room,
        &hj.token,
        &keys,
        &mut host,
        &mut host_mls,
    );
    assert_eq!(
        name, "Ines from the web",
        "the native host opened the web's sealed name"
    );
    let web_id = field(&lines.next().expect("admitted line").unwrap(), "admitted");
    assert_eq!(
        host.recv_kind(TYPE_MEMBER_JOINED, T).unwrap().client_id,
        web_id,
        "web guest joined the native group"
    );

    // A native guest knocks next; the web guest must follow the commit that adds it.
    let invite = parse_invite(&link).unwrap();
    let b_id = new_client_id(p).unwrap();
    let (mut b, bj) = Signal::visit(&origin, &room, &b_id, &invite.payload(), "").unwrap();
    let mut b_mls = cloche_mls::Client::new(b_id.as_bytes()).unwrap();
    let kp = b_mls.key_package().unwrap();
    upload_key_package(&origin, &room, &bj.token, &b_id, &kp).unwrap();
    let (knock, pending) = prepare_knock(p, &invite, &b_id, &kp, "Bo").unwrap();
    b.send(&knock).unwrap();
    admit_one(
        p,
        &origin,
        &room,
        &hj.token,
        &keys,
        &mut host,
        &mut host_mls,
    );
    let w = b.recv_kind(TYPE_MLS_WELCOME, T).unwrap();
    let welcome = unb64_vec(&w.data, 1 << 20).unwrap();
    assert_eq!(
        check_welcome(p, &pending, w.admit.as_ref(), &welcome),
        WelcomeVerdict::Join
    );
    let j = b_mls.join_from_welcome(&welcome).unwrap();
    post_join_check(
        &room,
        &j.group_id,
        &j.latch_host_key,
        &j.member_signature_keys,
    )
    .unwrap();

    let web_auth = field(
        &lines.next().expect("epoch line").unwrap(),
        "epochAuthenticator",
    );
    let host_auth = hex(&host_mls.epoch_authenticator(room.as_bytes()).unwrap());
    assert_eq!(
        web_auth, host_auth,
        "the web guest accepted the native host's commit"
    );
    assert_eq!(
        hex(&b_mls.epoch_authenticator(room.as_bytes()).unwrap()),
        host_auth,
        "and the new native guest agrees"
    );
    assert!(web.wait().unwrap().success());
    b.close();
    host.close();
}
