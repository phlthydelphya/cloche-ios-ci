//! Real MLS groups feeding the media authority, with no network: each member
//! installs every committed epoch's descriptor and they read each other's
//! frames, across an add and a removal.

use cloche_mls::{Applied, Client};
use rustwinui_engine::media::{Epoch, Media};
use rustwinui_engine::sframe::{Drop, Shape};

const ROOM: &[u8] = b"media-room";
const FRAME: &[u8] = b"\xfcopus";

fn epoch(c: &Client) -> Epoch {
    let e = c.media_epoch(ROOM).unwrap();
    Epoch {
        epoch: e.epoch,
        context_hash: e.context_hash,
        self_leaf: e.self_leaf,
        roster: e.roster,
        base_key: e.base_key,
    }
}

fn authority(c: &mut Client) -> Media {
    let p = cloche_primitives::backend();
    let mut m = Media::new(c.allocate_sender_serial(ROOM).unwrap());
    m.install(p, epoch(c), false).unwrap();
    m
}

#[test]
fn members_read_each_others_frames_across_an_add_and_a_removal() {
    let p = cloche_primitives::backend();
    let mut host = Client::new(b"host").unwrap();
    host.create_group(ROOM).unwrap();
    let mut a = Client::new(b"a").unwrap();
    let w = host
        .add_member(ROOM, &a.key_package().unwrap(), b"a")
        .unwrap();
    a.join_from_welcome(&w.welcome).unwrap();
    let (mut hm, mut am) = (authority(&mut host), authority(&mut a));

    let from_host = hm.seal(p, Shape::OPUS, FRAME).unwrap();
    assert_eq!(*am.open(p, Shape::OPUS, &from_host).unwrap(), FRAME);
    let from_a = am.seal(p, Shape::VP8_DELTA, b"\x01\x02\x03vp8").unwrap();
    assert!(hm.open(p, Shape::VP8_DELTA, &from_a).is_ok());

    // The host adds B: everyone moves to epoch 2, and B reads A.
    let mut b = Client::new(b"b").unwrap();
    let add = host
        .add_member(ROOM, &b.key_package().unwrap(), b"b")
        .unwrap();
    assert_eq!(
        a.apply_commit(ROOM, &add.commit).unwrap(),
        Applied::Merged { removal: false }
    );
    b.join_from_welcome(&add.welcome).unwrap();
    hm.install(p, epoch(&host), false).unwrap();
    am.install(p, epoch(&a), false).unwrap();
    let mut bm = authority(&mut b);
    let late = hm.seal(p, Shape::OPUS, FRAME).unwrap();
    let a2 = am.seal(p, Shape::OPUS, FRAME).unwrap();
    assert!(bm.open(p, Shape::OPUS, &a2).is_ok());
    assert!(am.open(p, Shape::OPUS, &late).is_ok());
    // B was not in epoch 1: the host's first frame names an epoch it never had.
    assert_eq!(bm.open(p, Shape::OPUS, &from_host), Err(Drop::UnknownEpoch));

    // The host removes A. B installs with `removal`, so A's old keys are gone:
    // a frame A sealed at epoch 2 and B never opened no longer opens.
    let a_unopened = am.seal(p, Shape::OPUS, FRAME).unwrap();
    let a_leaf = host
        .members(ROOM)
        .unwrap()
        .into_iter()
        .find(|m| m.identity == b"a")
        .unwrap()
        .index;
    let remove = host.remove_members(ROOM, &[a_leaf]).unwrap();
    assert_eq!(
        b.apply_commit(ROOM, &remove).unwrap(),
        Applied::Merged { removal: true }
    );
    assert_eq!(a.apply_commit(ROOM, &remove).unwrap(), Applied::Removed);
    am.close();
    hm.install(p, epoch(&host), true).unwrap();
    bm.install(p, epoch(&b), true).unwrap();
    assert_eq!(
        bm.open(p, Shape::OPUS, &a_unopened),
        Err(Drop::UnknownEpoch)
    );
    let h3 = hm.seal(p, Shape::OPUS, FRAME).unwrap();
    assert!(bm.open(p, Shape::OPUS, &h3).is_ok());
}
