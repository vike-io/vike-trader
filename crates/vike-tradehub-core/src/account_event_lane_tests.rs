//! [`super::account_event_sender`]: puts an account's identity on the ONE venue-tagged payload
//! that carries no symbol.
//!
//! Gates the pairing: `route_key_of` renders the bare venue id for the DEFAULT account and
//! `vike_execution::EventSender::routed` stamps nothing when the key equals the venue, so a
//! single-account box emits `route_key: None` with unchanged journal bytes — which lets
//! `make_engine_for_account` call it unconditionally. Driven through the REAL `EventSender` and
//! ingest channel: "does the payload change" is the question, not "is a field set".

use super::account_event_sender;
use vike_model::accounts::account_keys::{AccountLabel, route_key_of};
use vike_model::events::{AccountState, Event};

const VENUE: &str = "binance";

/// What the lane actually delivered, given the account label the mount would have resolved.
fn delivered(label: &AccountLabel) -> AccountState {
    let (plain, mut rx) = vike_execution::event_channel(4);
    let scoped = account_event_sender(
        &plain,
        vike_execution::testing::account_key(&route_key_of(VENUE, label)),
    );
    scoped
        .blocking_send(Event::AccountState(AccountState {
            venue: vike_model::Venue::from_word(VENUE).expect("a venue word"),
            balances: vec![(vike_model::Asset::USDT, 100.0)],
            timestamp: 1,
            route_key: None,
        }))
        .expect("receiver alive");
    match rx.blocking_recv() {
        Some(vike_execution::Ingest::Event(Event::AccountState(a))) => a,
        other => panic!("expected an AccountState ingest, got {other:?}"),
    }
}

/// THE INERTNESS HALF (every existing deployment).
#[test]
fn the_default_accounts_lane_leaves_the_payload_byte_identical() {
    let got = delivered(&AccountLabel::Default);
    assert_eq!(
        got.route_key, None,
        "a box with no labelled account must emit the payload it always emitted"
    );
    assert_eq!(
        serde_json::to_string(&got).expect("serialize"),
        r#"{"venue":"binance","balances":[["USDT",100.0]],"timestamp":1}"#,
        "…and that means no `route_key` key on the wire at all"
    );
}

/// THE WORKING HALF: a labelled account's lane stamps the key `vike_core`'s router folds on,
/// the SAME string as the engine's own `route_key`.
#[test]
fn a_labelled_accounts_lane_stamps_the_engines_own_route_key() {
    let label = AccountLabel::parse("ALT").expect("a valid label");
    let expected = route_key_of(VENUE, &label);
    assert_ne!(expected, VENUE, "precondition: a labelled account decorates its key");
    assert_eq!(delivered(&label).route_key, Some(vike_execution::testing::account_key(&expected)));
}
