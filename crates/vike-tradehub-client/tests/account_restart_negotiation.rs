//! Feature negotiation for the ACCOUNT RESTART verb (`vike-trader trade account restart`, decision 0314): the client
//! REFUSES CLIENT-SIDE, with nothing on the wire after the handshake, against a node whose `Welcome.features` does not
//! advertise [`FEATURE_ACCOUNT_RESTART`], carries the venue, the account and the engine flag exactly against one that
//! does, and hands the node's refusal on as its words.

use vike_tradehub_client::test_support::fake_node;

use std::net::SocketAddr;
use std::sync::mpsc;

use vike_hub_protocol::call::HubCallError;
use vike_tradehub_client::account_restart;
use vike_tradehub_client::proto::{
    AccountRestartWire, FEATURE_ACCOUNT_RESTART, FEATURE_VENUE_READ, Request, Response,
};

/// The one key the scripted node accepts.
const KEY: &[u8] = b"account-restart-negotiation-test-key";

/// A scripted node advertising `features` that answers every restart with `answer`, and sends the request it was
/// asked on the returned channel.
fn scripted_node(
    features: Vec<String>,
    answer: Response,
) -> (SocketAddr, mpsc::Receiver<Vec<String>>, mpsc::Receiver<Request>) {
    let (asked_tx, asked_rx) = mpsc::channel();
    let (addr, report) = fake_node::scripted_node(KEY, features, move |req| {
        assert!(matches!(req, Request::AccountRestart { .. }), "unscripted request: {req:?}");
        asked_tx.send(req).expect("the test is listening");
        ("AccountRestart".to_string(), answer.clone())
    });
    (addr, report, asked_rx)
}

/// An OLD node: everything EXCEPT `account-restart` (a neighbour's word included, so the refusal checks THIS one).
fn old_node_features() -> Vec<String> {
    fake_node::features(&["observe", "subscribe", "preview", FEATURE_VENUE_READ])
}

/// ⚠ THE REFUSAL: against a node that does not advertise the word the call errors [`HubCallError::NotOffered`] naming
/// it, and the node received NOTHING after the handshake.
#[test]
fn an_account_restart_is_refused_client_side_against_an_old_node() {
    let (addr, report, asked) = scripted_node(old_node_features(), Response::Pong);
    let err = account_restart(addr, KEY, "dukascopy", "DEFAULT", false)
        .expect_err("must refuse client-side");
    assert!(matches!(err, HubCallError::NotOffered { .. }), "{err:?}");
    assert!(err.to_string().contains(FEATURE_ACCOUNT_RESTART), "names the word: {err}");
    let seen = report.recv().expect("scripted node reports");
    assert!(seen.is_empty(), "NOTHING may be sent after auth on a refusal, saw: {seen:?}");
    assert!(asked.try_recv().is_err(), "the node was asked nothing");
}

/// …and against a node that advertises it, the call carries the venue, the account and the engine flag exactly, and the
/// node's outcome comes back as it is.
#[test]
fn an_account_restart_carries_its_words_and_returns_the_outcome() {
    let mut features = old_node_features();
    features.push(FEATURE_ACCOUNT_RESTART.into());
    let (addr, report, asked) =
        scripted_node(features, Response::AccountRestart(AccountRestartWire::SessionRestarting));
    let got = account_restart(addr, KEY, "bybit", "ALT", true).expect("advertised ⇒ served");
    assert_eq!(got, AccountRestartWire::SessionRestarting);
    assert_eq!(report.recv().expect("report"), vec!["AccountRestart".to_string()]);
    assert_eq!(
        asked.recv().expect("the node was asked"),
        Request::AccountRestart { venue: "bybit".into(), account: "ALT".into(), engine: true }
    );
}

/// The node's refusal is ITS words, surfaced as [`HubCallError::Refused`]: an answer, not a fault.
#[test]
fn the_nodes_refusal_is_its_words() {
    let mut features = old_node_features();
    features.push(FEATURE_ACCOUNT_RESTART.into());
    let words = "bybit#ALT holds a position: close it first";
    let (addr, _report, _asked) = scripted_node(features, Response::Error(words.into()));
    let err = account_restart(addr, KEY, "bybit", "ALT", true).expect_err("the node said no");
    assert!(matches!(&err, HubCallError::Refused { .. }), "{err:?}");
    assert!(err.to_string().contains(words), "{err}");
}
