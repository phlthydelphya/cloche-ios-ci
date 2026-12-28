//! Against a server behind the beta gate (deploy/beta-gate in the cloche repo), such as
//! https://getcloche.app: opening a room without a pass is turned away as `PassRequired`, never
//! as unreachable, and a made-up pass is not taken. Neither request opens a room.
//!
//! Run: `CLOCHE_GATED_ORIGIN=https://getcloche.app cargo test -p cloche-net --test beta_gate_e2e
//! -- --ignored`.

use cloche_net::{beta_pass_active, beta_pass_bot, create_room, NetError};
use rustwinui_engine::beta::parse_beta_pass;

fn origin() -> String {
    std::env::var("CLOCHE_GATED_ORIGIN").expect("CLOCHE_GATED_ORIGIN")
}

#[test]
#[ignore = "needs a server behind the beta gate: CLOCHE_GATED_ORIGIN"]
fn the_gate_asks_for_a_pass_and_refuses_a_made_up_one() {
    let origin = origin();
    // A malformed room id: were the gate ever to let this through, meet-signal would refuse it
    // (400) rather than open a room.
    assert_eq!(
        create_room(&origin, "!", None, None),
        Err(NetError::PassRequired)
    );
    let made_up = parse_beta_pass(&"A".repeat(43), &origin).unwrap();
    assert_eq!(beta_pass_active(&origin, &made_up), Ok(false));
    assert_eq!(
        create_room(&origin, "!", Some(made_up.as_str()), None),
        Err(NetError::PassRequired)
    );
}

#[test]
#[ignore = "needs a server behind the beta gate: CLOCHE_GATED_ORIGIN"]
fn the_gate_names_its_telegram_bot() {
    let bot = beta_pass_bot(&origin()).expect("the gate's notice names its bot");
    assert!(bot.to_ascii_lowercase().ends_with("bot"), "{bot}");
}
