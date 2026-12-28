//! The Windows shell's C ABI against a real meet-signal: a host opens a room, a guest knocks
//! with its invite, the host lets them in, the guest leaves and the host sees them go. The
//! same calls the WinUI app makes, over the shared engine (cloche-session).
//!
//! Run: scripts/e2e-signal.sh (CLOCHE_E2E_ORIGIN names the server). It builds this crate with
//! CLOCHE_ROOMS_ONLY=1, since its local meet-signal has no video bridge for the call to join.

use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use rustwinui_core::*;

type Event = (i32, i32, Option<String>, Option<String>);

fn text(p: *const c_char) -> Option<String> {
    (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
}

extern "C" fn on_host(ud: *mut c_void, kind: i32, end: i32, a: *const c_char, b: *const c_char) {
    let tx = unsafe { &*(ud as *const Sender<Event>) };
    let _ = tx.send((kind, end, text(a), text(b)));
}

extern "C" fn on_visit(ud: *mut c_void, kind: i32, end: i32, t: *const c_char) {
    let tx = unsafe { &*(ud as *const Sender<Event>) };
    let _ = tx.send((kind, end, text(t), None));
}

/// The first event of `kind`, failing on an early end.
fn wait(rx: &Receiver<Event>, kind: i32, ended: i32, what: &str) -> Event {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let left = until.saturating_duration_since(Instant::now());
        let e = rx
            .recv_timeout(left)
            .unwrap_or_else(|_| panic!("no {what} in time"));
        if e.0 == kind {
            return e;
        }
        assert_ne!(e.0, ended, "ended before {what}: {e:?}");
    }
}

#[test]
#[ignore = "needs a running meet-signal: scripts/e2e-signal.sh"]
fn a_guest_knocks_is_let_in_and_leaves() {
    let origin = std::env::var("CLOCHE_E2E_ORIGIN").expect("CLOCHE_E2E_ORIGIN");
    let origin = CString::new(origin).unwrap();
    unsafe {
        let host = core_new();
        let guest = core_new();
        assert!(!host.is_null() && !guest.is_null());

        let (htx, hrx) = channel::<Event>();
        let htx = Box::into_raw(Box::new(htx));
        let name = CString::new("Host").unwrap();
        assert_eq!(
            core_host_start(
                host,
                origin.as_ptr(),
                std::ptr::null(),
                name.as_ptr(),
                on_host,
                htx.cast()
            ),
            CORE_OK
        );
        let (_, _, link, code) = wait(&hrx, CORE_HOST_OPEN, CORE_HOST_ENDED, "the open room");
        let link = link.expect("the invite link");
        assert!(code.is_some_and(|c| !c.is_empty()), "a room code");

        let link = CString::new(link).unwrap();
        assert_eq!(core_invite_set(guest, link.as_ptr()), CORE_OK);
        let (gtx, grx) = channel::<Event>();
        let gtx = Box::into_raw(Box::new(gtx));
        let name = CString::new("Guest").unwrap();
        assert_eq!(
            core_visit_start(guest, name.as_ptr(), on_visit, gtx.cast()),
            CORE_OK
        );
        wait(&grx, CORE_VISIT_KNOCKING, CORE_VISIT_ENDED, "knocking");
        let (_, _, id, typed) = wait(&hrx, CORE_HOST_KNOCK, CORE_HOST_ENDED, "the knock");
        assert_eq!(typed.as_deref(), Some("Guest"));
        let id = CString::new(id.expect("the knocker's id")).unwrap();
        assert_eq!(core_host_answer(host, id.as_ptr(), 1), CORE_OK);

        wait(&grx, CORE_VISIT_ADMITTED, CORE_VISIT_ENDED, "admission");
        let (_, _, joined, _) = wait(&hrx, CORE_HOST_JOINED, CORE_HOST_ENDED, "the join");
        assert_eq!(joined.as_deref(), id.to_str().ok());

        assert_eq!(core_visit_stop(guest), CORE_OK);
        let (_, end, ..) = wait(&grx, CORE_VISIT_ENDED, -1, "the guest's end");
        assert_eq!(end, CORE_END_LEFT);
        let (_, _, left, _) = wait(&hrx, CORE_HOST_LEFT, CORE_HOST_ENDED, "the leave");
        assert_eq!(left.as_deref(), id.to_str().ok());

        assert_eq!(core_host_stop(host), CORE_OK);
        let (_, end, ..) = wait(&hrx, CORE_HOST_ENDED, -1, "the host's end");
        assert_eq!(end, CORE_END_LEFT);

        core_free(guest);
        core_free(host);
        drop(Box::from_raw(gtx));
        drop(Box::from_raw(htx));
    }
}

#[test]
#[ignore = "needs a running meet-signal: scripts/e2e-signal.sh"]
fn a_guest_told_not_now_hears_it() {
    let origin = std::env::var("CLOCHE_E2E_ORIGIN").expect("CLOCHE_E2E_ORIGIN");
    let origin = CString::new(origin).unwrap();
    unsafe {
        let host = core_new();
        let guest = core_new();
        let (htx, hrx) = channel::<Event>();
        let htx = Box::into_raw(Box::new(htx));
        let name = CString::new("Host").unwrap();
        assert_eq!(
            core_host_start(
                host,
                origin.as_ptr(),
                std::ptr::null(),
                name.as_ptr(),
                on_host,
                htx.cast()
            ),
            CORE_OK
        );
        let (_, _, link, _) = wait(&hrx, CORE_HOST_OPEN, CORE_HOST_ENDED, "the open room");
        let link = CString::new(link.unwrap()).unwrap();
        assert_eq!(core_invite_set(guest, link.as_ptr()), CORE_OK);
        let (gtx, grx) = channel::<Event>();
        let gtx = Box::into_raw(Box::new(gtx));
        let name = CString::new("Later").unwrap();
        assert_eq!(
            core_visit_start(guest, name.as_ptr(), on_visit, gtx.cast()),
            CORE_OK
        );
        let (_, _, id, _) = wait(&hrx, CORE_HOST_KNOCK, CORE_HOST_ENDED, "the knock");
        let id = CString::new(id.unwrap()).unwrap();
        assert_eq!(core_host_answer(host, id.as_ptr(), 0), CORE_OK);
        let (_, end, ..) = wait(&grx, CORE_VISIT_ENDED, -1, "the guest's end");
        assert_eq!(end, CORE_END_NOT_NOW);

        assert_eq!(core_visit_stop(guest), CORE_OK);
        assert_eq!(core_host_stop(host), CORE_OK);
        wait(&hrx, CORE_HOST_ENDED, -1, "the host's end");
        core_free(guest);
        core_free(host);
        drop(Box::from_raw(gtx));
        drop(Box::from_raw(htx));
    }
}

/// The first room event (`CORE_VISIT_ROOM` or `CORE_HOST_ROOM`) of `type`, as JSON.
fn wait_room(
    rx: &Receiver<Event>,
    kind: i32,
    ended: i32,
    ty: &str,
    ok: impl Fn(&serde_json::Value) -> bool,
) -> serde_json::Value {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let left = until.saturating_duration_since(Instant::now());
        let e = rx
            .recv_timeout(left)
            .unwrap_or_else(|_| panic!("no {ty} in time"));
        assert_ne!(e.0, ended, "ended before {ty}: {e:?}");
        if e.0 != kind {
            continue;
        }
        let v: serde_json::Value = serde_json::from_str(e.2.as_deref().unwrap()).unwrap();
        if v["type"] == ty && ok(&v) {
            return v;
        }
    }
}

#[test]
#[ignore = "needs a running meet-signal: scripts/e2e-signal.sh"]
fn the_room_talks_and_the_host_directs_it() {
    let origin = std::env::var("CLOCHE_E2E_ORIGIN").expect("CLOCHE_E2E_ORIGIN");
    let origin = CString::new(origin).unwrap();
    unsafe {
        let host = core_new();
        let guest = core_new();
        let (htx, hrx) = channel::<Event>();
        let htx = Box::into_raw(Box::new(htx));
        let name = CString::new("Host").unwrap();
        assert_eq!(
            core_host_start(
                host,
                origin.as_ptr(),
                std::ptr::null(),
                name.as_ptr(),
                on_host,
                htx.cast()
            ),
            CORE_OK
        );
        let (_, _, link, _) = wait(&hrx, CORE_HOST_OPEN, CORE_HOST_ENDED, "the open room");
        let link = CString::new(link.unwrap()).unwrap();

        // The host's note reaches the door before the guest knocks.
        let note = CString::new("Back in five").unwrap();
        assert_eq!(core_room_door_note(host, note.as_ptr()), CORE_OK);
        wait_room(&hrx, CORE_HOST_ROOM, CORE_HOST_ENDED, "doorNote", |v| {
            v["text"] == "Back in five"
        });

        assert_eq!(core_invite_set(guest, link.as_ptr()), CORE_OK);
        let (gtx, grx) = channel::<Event>();
        let gtx = Box::into_raw(Box::new(gtx));
        let name = CString::new("Guest").unwrap();
        assert_eq!(
            core_visit_start(guest, name.as_ptr(), on_visit, gtx.cast()),
            CORE_OK
        );
        wait_room(&grx, CORE_VISIT_ROOM, CORE_VISIT_ENDED, "doorNote", |v| {
            v["text"] == "Back in five"
        });
        let knocks = wait_room(&hrx, CORE_HOST_ROOM, CORE_HOST_ENDED, "knocks", |v| {
            v["waiting"].as_array().is_some_and(|w| !w.is_empty())
        });
        assert_eq!(knocks["waiting"][0]["name"], "Guest");
        let id = knocks["waiting"][0]["id"].as_str().unwrap().to_owned();
        let cid = CString::new(id.clone()).unwrap();
        assert_eq!(core_room_answer(host, cid.as_ptr(), 0), CORE_OK);
        wait(&grx, CORE_VISIT_ADMITTED, CORE_VISIT_ENDED, "admission");
        wait(&hrx, CORE_HOST_JOINED, CORE_HOST_ENDED, "the join");

        // A guest's room message reaches the host, and is delivered.
        let body = CString::new("hello room").unwrap();
        let mut sent = 0u64;
        // The room takes messages a moment after it lets the guest in.
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            match core_room_say(guest, body.as_ptr(), &mut sent) {
                CORE_OK => break,
                CORE_ERR_STATE if Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(50))
                }
                other => panic!("say: {other}"),
            }
        }
        assert!(sent > 0, "a message id");
        let m = wait_room(&hrx, CORE_HOST_ROOM, CORE_HOST_ENDED, "message", |_| true);
        assert_eq!(m["body"], "hello room");
        assert_eq!(m["from"], id.as_str());
        assert_eq!(m["direct"], false);
        wait_room(&grx, CORE_VISIT_ROOM, CORE_VISIT_ENDED, "delivered", |v| {
            v["id"] == sent
        });

        // The host's direct message reaches the guest alone.
        let body = CString::new("just you").unwrap();
        assert_eq!(
            core_room_say_to(host, cid.as_ptr(), body.as_ptr(), std::ptr::null_mut()),
            CORE_OK
        );
        let m = wait_room(&grx, CORE_VISIT_ROOM, CORE_VISIT_ENDED, "message", |_| true);
        assert_eq!(m["body"], "just you");
        assert_eq!(m["direct"], true);
        assert_eq!(m["fromHost"], true);

        // A hand goes up; a reaction lands; an unknown reaction is refused.
        assert_eq!(core_room_hand(guest, 1), CORE_OK);
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let left = until.saturating_duration_since(Instant::now());
            let e = hrx.recv_timeout(left).expect("the raised hand");
            if e.0 == CORE_HOST_PEOPLE {
                let v: serde_json::Value = serde_json::from_str(e.2.as_deref().unwrap()).unwrap();
                let raised = v["people"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|p| p["id"] == id.as_str() && p["hand"] == true);
                if raised {
                    break;
                }
            }
        }

        let thumbs = CString::new("👍").unwrap();
        assert_eq!(core_room_react(guest, thumbs.as_ptr()), CORE_OK);
        let r = wait_room(&hrx, CORE_HOST_ROOM, CORE_HOST_ENDED, "reaction", |_| true);
        assert_eq!(r["emoji"], "👍");
        let odd = CString::new("🦀").unwrap();
        assert_eq!(core_room_react(guest, odd.as_ptr()), CORE_ERR_REFUSED);

        // Files start off; the host turns them on, and the guest's reaches the host whole.
        assert_eq!(core_set_file_share(guest, 1), CORE_OK);
        assert_eq!(core_set_file_share(host, 1), CORE_OK);
        wait_room(&grx, CORE_VISIT_ROOM, CORE_VISIT_ENDED, "fileRoom", |v| {
            v["on"] == true && v["block"].is_null() && v["canSet"] == false
        });
        let data: Vec<u8> = (0..70_000u32).map(|i| (i % 251) as u8).collect();
        let files = CString::new(r#"[{"name":"a.txt","size":70000,"mime":"text/plain"}]"#).unwrap();
        let mut ids = std::ptr::null_mut();
        assert_eq!(
            core_file_offer(guest, std::ptr::null(), files.as_ptr(), &mut ids),
            CORE_OK
        );
        let list: Vec<String> = serde_json::from_str(&text(ids).unwrap()).unwrap();
        core_string_free(ids);
        let fid = CString::new(list[0].as_str()).unwrap();
        let o = wait_room(&hrx, CORE_HOST_ROOM, CORE_HOST_ENDED, "fileOffer", |_| true);
        assert_eq!(
            (&o["id"], &o["size"]),
            (&list[0].as_str().into(), &70_000.into())
        );
        assert_eq!(core_file_answer(host, fid.as_ptr(), 1), CORE_OK);
        for (at, end) in [(0, 65_536), (65_536, 70_000)] {
            let n = wait_room(&grx, CORE_VISIT_ROOM, CORE_VISIT_ENDED, "fileNeed", |_| {
                true
            });
            assert_eq!((&n["at"], &n["len"]), (&at.into(), &(end - at).into()));
            let part = &data[at..end];
            assert_eq!(
                core_file_push(guest, fid.as_ptr(), at as u32, part.as_ptr(), part.len()),
                CORE_OK
            );
        }
        for (at, end) in [(0, 65_536), (65_536, 70_000)] {
            let c = wait_room(&hrx, CORE_HOST_ROOM, CORE_HOST_ENDED, "fileChunk", |_| true);
            assert_eq!(c["at"], at);
            let sent = rustwinui_engine::protocol::b64(&data[at..end]);
            assert_eq!(c["data"], sent.as_str());
            assert_eq!(core_file_wrote(host, fid.as_ptr(), end as u32, 1), CORE_OK);
        }
        wait_room(
            &hrx,
            CORE_HOST_ROOM,
            CORE_HOST_ENDED,
            "fileReceived",
            |_| true,
        );
        let s = wait_room(&grx, CORE_VISIT_ROOM, CORE_VISIT_ENDED, "fileSent", |_| {
            true
        });
        assert_eq!(s["arrived"], 1);
        let odd = CString::new("odd").unwrap();
        assert_eq!(core_file_cancel(host, odd.as_ptr()), CORE_ERR_NULL_ARG);

        // A guest has no host tools.
        let lock = CString::new("lock_room").unwrap();
        assert_eq!(
            core_room_direct(guest, lock.as_ptr(), std::ptr::null(), std::ptr::null(), 1),
            CORE_ERR_REFUSED
        );
        assert_eq!(core_room_end_for_all(guest), CORE_ERR_REFUSED);

        // The host mutes the guest, locks the room, makes them a co-host and sets the rules.
        let mute = CString::new("mute_participant").unwrap();
        assert_eq!(
            core_room_direct(host, mute.as_ptr(), std::ptr::null(), cid.as_ptr(), -1),
            CORE_OK
        );
        // (No call here, so the guest's mic is already off: the mute turns nothing off.)
        assert_eq!(
            core_room_direct(host, lock.as_ptr(), std::ptr::null(), std::ptr::null(), 1),
            CORE_OK
        );
        wait_room(&grx, CORE_VISIT_ROOM, CORE_VISIT_ENDED, "room", |v| {
            v["locked"] == true
        });
        let promote = CString::new("promote_cohost").unwrap();
        assert_eq!(
            core_room_direct(host, promote.as_ptr(), std::ptr::null(), cid.as_ptr(), -1),
            CORE_OK
        );
        wait_room(&grx, CORE_VISIT_ROOM, CORE_VISIT_ENDED, "room", |v| {
            v["cohosts"]
                .as_array()
                .is_some_and(|c| c.iter().any(|x| x == id.as_str()))
        });
        let off = CString::new("off").unwrap();
        let any = CString::new("any").unwrap();
        assert_eq!(core_room_rules(host, any.as_ptr(), off.as_ptr()), CORE_OK);
        wait_room(&grx, CORE_VISIT_ROOM, CORE_VISIT_ENDED, "room", |v| {
            v["rules"]["mic"] == "off"
        });
        let bad = CString::new("loud").unwrap();
        assert_eq!(
            core_room_rules(host, bad.as_ptr(), off.as_ptr()),
            CORE_ERR_NULL_ARG
        );

        // The host ends the room for everyone.
        assert_eq!(core_room_end_for_all(host), CORE_OK);
        let (_, end, ..) = wait(&grx, CORE_VISIT_ENDED, -1, "the guest's end");
        assert_eq!(end, CORE_END_ROOM_ENDED);
        let (_, end, ..) = wait(&hrx, CORE_HOST_ENDED, -1, "the host's end");
        assert_eq!(end, CORE_END_LEFT);

        assert_eq!(core_visit_stop(guest), CORE_OK);
        assert_eq!(core_host_stop(host), CORE_OK);
        assert_eq!(core_room_hand(host, 1), CORE_ERR_STATE);
        core_free(guest);
        core_free(host);
        drop(Box::from_raw(gtx));
        drop(Box::from_raw(htx));
    }
}

/// Every capture deterrence word a guest hears up to the message `body`.
fn captures_until(rx: &Receiver<Event>, body: &str) -> Vec<bool> {
    let mut seen = vec![];
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let left = until.saturating_duration_since(Instant::now());
        let e = rx
            .recv_timeout(left)
            .unwrap_or_else(|_| panic!("no {body} in time"));
        assert_ne!(e.0, CORE_VISIT_ENDED, "ended before {body}: {e:?}");
        if e.0 != CORE_VISIT_ROOM {
            continue;
        }
        let v: serde_json::Value = serde_json::from_str(e.2.as_deref().unwrap()).unwrap();
        if v["type"] == "captureDeterrence" {
            seen.push(v["on"].as_bool().unwrap());
        }
        if v["type"] == "message" && v["body"] == body {
            return seen;
        }
    }
}

/// The host's capture deterrence switch reaches everyone in a paid room, whoever comes late too,
/// and holds while people come and go. In a free room (a server that sells the pass, and a host
/// without one) nobody hears it.
#[test]
#[ignore = "needs a running meet-signal: scripts/e2e-signal.sh"]
fn capture_deterrence_reaches_a_paid_room_and_holds_as_people_come_and_go() {
    const CAPTURE: &str = "captureDeterrence";
    let origin = std::env::var("CLOCHE_E2E_ORIGIN").expect("CLOCHE_E2E_ORIGIN");
    let origin = CString::new(origin).unwrap();
    unsafe {
        let host = core_new();
        let (htx, hrx) = channel::<Event>();
        let htx = Box::into_raw(Box::new(htx));
        let name = CString::new("Host").unwrap();
        assert_eq!(
            core_host_start(
                host,
                origin.as_ptr(),
                std::ptr::null(),
                name.as_ptr(),
                on_host,
                htx.cast()
            ),
            CORE_OK
        );
        // The room's first state can come before the open room's link.
        let (mut link, mut paid) = (None, None);
        while link.is_none() || paid.is_none() {
            let e = hrx
                .recv_timeout(Duration::from_secs(20))
                .expect("the open room");
            if e.0 == CORE_HOST_OPEN {
                link = e.2;
            } else if e.0 == CORE_HOST_ROOM {
                let v: serde_json::Value = serde_json::from_str(e.2.as_deref().unwrap()).unwrap();
                if v["type"] == "room" {
                    paid = v["paid"].as_bool();
                }
            }
        }
        let (link, paid) = (CString::new(link.unwrap()).unwrap(), paid.unwrap());
        println!("the room is {}", if paid { "paid" } else { "free" });

        // Knocks, and the host lets them in.
        let come_in = |name: &str| {
            let guest = core_new();
            assert_eq!(core_invite_set(guest, link.as_ptr()), CORE_OK);
            let (tx, rx) = channel::<Event>();
            let tx = Box::into_raw(Box::new(tx));
            let cname = CString::new(name).unwrap();
            assert_eq!(
                core_visit_start(guest, cname.as_ptr(), on_visit, tx.cast()),
                CORE_OK
            );
            let knocks = wait_room(&hrx, CORE_HOST_ROOM, CORE_HOST_ENDED, "knocks", |v| {
                v["waiting"][0]["name"] == name
            });
            let id = CString::new(knocks["waiting"][0]["id"].as_str().unwrap()).unwrap();
            assert_eq!(core_room_answer(host, id.as_ptr(), 0), CORE_OK);
            wait(&rx, CORE_VISIT_ADMITTED, CORE_VISIT_ENDED, "admission");
            wait(&hrx, CORE_HOST_JOINED, CORE_HOST_ENDED, "the join");
            (guest, rx, tx)
        };
        let hears = |rx: &Receiver<Event>, on: bool| {
            if paid {
                wait_room(rx, CORE_VISIT_ROOM, CORE_VISIT_ENDED, CAPTURE, |v| {
                    v["on"] == on
                });
            }
        };

        let (ama, arx, atx) = come_in("Ama");
        assert_eq!(core_set_capture_deterrence(host, 1), CORE_OK);
        if paid {
            wait_room(&hrx, CORE_HOST_ROOM, CORE_HOST_ENDED, CAPTURE, |v| {
                v["on"] == true
            });
        }
        hears(&arx, true);

        // Bo comes in after the host switched it on, then leaves.
        let (bo, brx, btx) = come_in("Bo");
        hears(&brx, true);
        assert_eq!(core_visit_stop(bo), CORE_OK);
        wait(&hrx, CORE_HOST_LEFT, CORE_HOST_ENDED, "Bo leaving");
        let body = CString::new("still here").unwrap();
        assert_eq!(
            core_room_say(host, body.as_ptr(), std::ptr::null_mut()),
            CORE_OK
        );
        assert!(
            captures_until(&arx, "still here").is_empty(),
            "no gap in a paid room, and no word in a free one"
        );

        assert_eq!(core_set_capture_deterrence(host, 0), CORE_OK);
        hears(&arx, false);

        core_visit_stop(ama);
        core_host_stop(host);
        for ctx in [ama, bo, host] {
            core_free(ctx);
        }
        for tx in [atx, btx, htx] {
            drop(Box::from_raw(tx));
        }
    }
}

#[test]
#[ignore = "needs a running meet-signal: scripts/e2e-signal.sh"]
fn the_host_lists_every_invite_and_revokes_one() {
    let origin = std::env::var("CLOCHE_E2E_ORIGIN").expect("CLOCHE_E2E_ORIGIN");
    let origin = CString::new(origin).unwrap();
    unsafe {
        let host = core_new();
        let (htx, hrx) = channel::<Event>();
        let htx = Box::into_raw(Box::new(htx));
        let name = CString::new("Host").unwrap();
        assert_eq!(
            core_host_start(
                host,
                origin.as_ptr(),
                std::ptr::null(),
                name.as_ptr(),
                on_host,
                htx.cast()
            ),
            CORE_OK
        );
        wait(&hrx, CORE_HOST_OPEN, CORE_HOST_ENDED, "the open room");

        // The room's first link, marked as the one the panel shows.
        assert_eq!(core_room_list_invites(host), CORE_OK);
        let first = wait_room(&hrx, CORE_HOST_ROOM, CORE_HOST_ENDED, "invites", |_| true);
        let rows = first["invites"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["status"], "active");
        assert_eq!(rows[0]["current"], true);
        let old = rows[0]["id"].as_str().unwrap().to_owned();

        // A fresh link: the list comes again by itself, the old one revoked.
        assert_eq!(core_room_invites(host, 1), CORE_OK);
        wait_room(&hrx, CORE_HOST_ROOM, CORE_HOST_ENDED, "invite", |v| {
            v["state"] == "live"
        });
        let after = wait_room(&hrx, CORE_HOST_ROOM, CORE_HOST_ENDED, "invites", |v| {
            v["invites"].as_array().is_some_and(|r| r.len() == 2)
        });
        let rows = after["invites"].as_array().unwrap();
        let fresh = rows.iter().find(|r| r["id"] != old.as_str()).unwrap();
        assert_eq!(fresh["status"], "active");
        assert_eq!(fresh["current"], true);
        let gone = rows.iter().find(|r| r["id"] == old.as_str()).unwrap();
        assert_eq!(gone["status"], "revoked");

        // That one link goes: the panel's link is gone too, and the list says so.
        let id = CString::new(fresh["id"].as_str().unwrap()).unwrap();
        assert_eq!(core_room_revoke_invite(host, id.as_ptr()), CORE_OK);
        wait_room(&hrx, CORE_HOST_ROOM, CORE_HOST_ENDED, "invite", |v| {
            v["state"] == "revoked"
        });
        wait_room(&hrx, CORE_HOST_ROOM, CORE_HOST_ENDED, "invites", |v| {
            v["invites"]
                .as_array()
                .is_some_and(|r| r.iter().all(|i| i["status"] == "revoked"))
        });

        assert_eq!(core_host_stop(host), CORE_OK);
        wait(&hrx, CORE_HOST_ENDED, -1, "the host's end");
        core_free(host);
        drop(Box::from_raw(htx));
    }
}
