//! Feature negotiation for the VENUE READ verb (`vike-trader trade venue`): the client REFUSES
//! CLIENT-SIDE, with nothing on the wire after the handshake, against a node whose `Welcome.features`
//! does not advertise [`FEATURE_VENUE_READ`], and round-trips both reads against one that does.
//!
//! Why a feature string and not a `NODE_PROTO_VERSION` bump: the version is folded into the signed auth
//! MAC, so a bump breaks the handshake against every running node. The refusal assertion is "the node saw
//! NOTHING" (`src/test_support/fake_node.rs` records it), not merely "the call errored".

use vike_tradehub_client::test_support::{canned_balance, fake_node};

use std::net::SocketAddr;
use std::sync::mpsc;

use vike_hub_protocol::call::HubCallError;
use vike_model::{VenueRead, VenueReadKind, VenueReadOpenOrder, VenueReadPosition};
use vike_tradehub_client::proto::{
    FEATURE_DIRECTORY, FEATURE_VENUE_READ, FEATURE_VENUE_READ_POSITIONS, Request, Response,
};
use vike_tradehub_client::venue_read;

/// The one key the scripted node accepts (scope separation is proven in
/// `crates/vike-tradehub/tests/daemon/venue_read.rs`).
const KEY: &[u8] = b"venue-read-negotiation-test-key";

/// The real CTF exchange contract: what a node answers on the wire.
const CTF_EXCHANGE: &str = "0xE111180000d2663C0091e4f400237545B87B996B";

fn canned_orders() -> VenueRead {
    VenueRead::OpenOrders {
        orders: vec![VenueReadOpenOrder {
            venue_order_id: "0xabc".into(),
            order_client_id: None,
            symbol: "6710259892".into(),
            side: 1,
            price: Some(0.2),
            trigger_price: None,
            order_type: None,
            qty: 5.0,
            filled_qty: 0.0,
            status: vike_model::OrderStatus::Accepted,
            timestamp_ms: 1_700_000_000_000,
        }],
        truncated: false,
    }
}

fn canned_positions() -> VenueRead {
    VenueRead::Positions {
        positions: vec![VenueReadPosition {
            symbol: "1484".into(),
            title: "Solana Up or Down".into(),
            outcome: "Down".into(),
            qty: 11.11,
            average_price: Some(0.2099),
            price: Some(0.0),
            value: Some(0.0),
            redeemable: true,
        }],
        truncated: false,
    }
}

/// A scripted node advertising `features` that answers each kind with its canned payload, and sends the
/// request it was asked on `asked`.
fn scripted_node(
    features: Vec<String>,
) -> (SocketAddr, mpsc::Receiver<Vec<String>>, mpsc::Receiver<Request>) {
    let (asked_tx, asked_rx) = mpsc::channel();
    let (addr, report) = fake_node::scripted_node(KEY, features, move |req| {
        let reply = match &req {
            Request::VenueRead { kind: VenueReadKind::Balance, .. } => {
                Response::VenueRead(Box::new(canned_balance(CTF_EXCHANGE)))
            }
            Request::VenueRead { kind: VenueReadKind::OpenOrders, .. } => {
                Response::VenueRead(Box::new(canned_orders()))
            }
            Request::VenueRead { kind: VenueReadKind::Positions, .. } => {
                Response::VenueRead(Box::new(canned_positions()))
            }
            other => panic!("unscripted post-auth request: {other:?}"),
        };
        asked_tx.send(req).expect("the test is listening");
        ("VenueRead".to_string(), reply)
    });
    (addr, report, asked_rx)
}

/// An OLD node: everything EXCEPT `venue-read`. It still carries the directory read, so the refusal below
/// checks THIS capability and not a neighbour's.
fn old_node_features() -> Vec<String> {
    fake_node::features(&["observe", "subscribe", "preview", "strategy-verbs", FEATURE_DIRECTORY])
}

/// ⚠ THE REFUSAL: `venue_read` against a node that does not advertise the feature errors
/// [`HubCallError::NotOffered`] naming the capability, and the node received NOTHING after the
/// handshake: what a caller reads as "this node predates the venue read".
#[test]
fn a_venue_read_is_refused_client_side_against_an_old_node() {
    let (addr, report, asked) = scripted_node(old_node_features());
    let err = venue_read(addr, KEY, "polymarket", "DEFAULT", VenueReadKind::Balance)
        .expect_err("must refuse client-side");
    assert!(matches!(err, HubCallError::NotOffered { .. }), "{err:?}");
    assert!(
        err.to_string().contains(FEATURE_VENUE_READ),
        "the refusal names the missing capability: {err}"
    );
    let seen = report.recv().expect("scripted node reports");
    assert!(seen.is_empty(), "NOTHING may be sent after auth on a refusal, saw: {seen:?}");
    assert!(asked.try_recv().is_err(), "the node was asked nothing");
}

/// …and against a node that DOES advertise it, the same call carries the venue, the account and the kind
/// exactly, and each kind round-trips its canned payload.
#[test]
fn both_reads_round_trip_when_advertised() {
    let mut features = old_node_features();
    features.push(FEATURE_VENUE_READ.into());
    for (kind, want) in [
        (VenueReadKind::Balance, canned_balance(CTF_EXCHANGE)),
        (VenueReadKind::OpenOrders, canned_orders()),
    ] {
        let (addr, report, asked) = scripted_node(features.clone());
        let got = venue_read(addr, KEY, "polymarket", "ALT", kind).expect("advertised ⇒ served");
        assert_eq!(got, want);
        assert_eq!(got.kind(), kind);
        assert_eq!(report.recv().expect("report"), vec!["VenueRead".to_string()]);
        assert_eq!(
            asked.recv().expect("the node was asked"),
            Request::VenueRead { venue: "polymarket".into(), account: "ALT".into(), kind }
        );
    }
}

/// ⚠ THE POSITIONS REFUSAL: a node from the build that has `venue-read` but not the positions kind cannot
/// decode the kind's name, so against it `venue_read(Positions)` errors [`HubCallError::NotOffered`]
/// naming `venue-read-positions` and the node receives NOTHING; the two older kinds still go to the same
/// node. Against a node that advertises the new word, positions round-trips.
#[test]
fn positions_owes_its_own_word_and_is_refused_client_side_without_it() {
    let mut older = old_node_features();
    older.push(FEATURE_VENUE_READ.into());
    let (addr, report, asked) = scripted_node(older.clone());
    let err = venue_read(addr, KEY, "polymarket", "DEFAULT", VenueReadKind::Positions)
        .expect_err("must refuse client-side");
    assert!(matches!(err, HubCallError::NotOffered { .. }), "{err:?}");
    assert!(err.to_string().contains(FEATURE_VENUE_READ_POSITIONS), "names the word: {err}");
    let seen = report.recv().expect("scripted node reports");
    assert!(seen.is_empty(), "NOTHING may be sent after auth on a refusal, saw: {seen:?}");
    assert!(asked.try_recv().is_err(), "the node was asked nothing");

    let (addr, _report, _asked) = scripted_node(older.clone());
    let balance = venue_read(addr, KEY, "polymarket", "DEFAULT", VenueReadKind::Balance);
    assert_eq!(balance.expect("the older kinds are unaffected"), canned_balance(CTF_EXCHANGE));

    older.push(FEATURE_VENUE_READ_POSITIONS.into());
    let (addr, report, asked) = scripted_node(older);
    let got = venue_read(addr, KEY, "polymarket", "ALT", VenueReadKind::Positions)
        .expect("advertised ⇒ served");
    assert_eq!(got, canned_positions());
    assert_eq!(got.kind(), VenueReadKind::Positions);
    assert_eq!(report.recv().expect("report"), vec!["VenueRead".to_string()]);
    assert_eq!(
        asked.recv().expect("the node was asked"),
        Request::VenueRead {
            venue: "polymarket".into(),
            account: "ALT".into(),
            kind: VenueReadKind::Positions
        }
    );
}

/// A node that advertises the feature and refuses the read in words (`not offered by <venue>`, the account
/// is not running there, asked too soon) surfaces as [`HubCallError::Refused`] carrying the node's
/// sentence: the node ANSWERED, and the text is the operator's.
#[test]
fn a_node_refusal_is_invalid_data_with_the_nodes_words() {
    let sentence = "not offered by binance: its bridge has no account-wide balance read";
    let (addr, _) = fake_node::scripted_node(KEY, vec![FEATURE_VENUE_READ.into()], move |req| {
        let Request::VenueRead { .. } = req else {
            panic!("expected VenueRead");
        };
        ("VenueRead".to_string(), Response::Error(sentence.into()))
    });
    let err = venue_read(addr, KEY, "binance", "DEFAULT", VenueReadKind::Balance)
        .expect_err("a node refusal must surface");
    assert!(matches!(err, HubCallError::Refused { .. }), "{err:?}");
    assert!(err.to_string().contains(sentence), "carries the node's words: {err}");
}

/// The node's reply payload (`vike_model::VenueRead`, the type the gatewayhub's lease carries) decodes the
/// gatewayhub's OWN golden answers (`fixtures/gatewayhub_wire`'s `VenueReadReply` rows), read as the lease reads them
/// (coded there: a frame is `[place, payload]`, an `Ok` answer `[0, read]`, a read's kind and an order's its place:
/// `vike_model::lease_codes`), writes each back byte for byte as the lease does, and crosses the node wire, in words,
/// as the same value. Read at run time and skipped LOUDLY when the fixture is not there (a packaged crate has no repo
/// around it).
#[test]
fn the_node_reply_decodes_the_gatewayhubs_golden_answers() {
    use std::sync::Arc;
    use vike_model::lease_names::{LeaseIn, LeaseOut, LeaseState};
    use vike_model::orders::client_id::with_order_lease_naming;
    use vike_order_sessions::OrderSessions;
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/gatewayhub_wire/v1_trade_down.jsonl");
    let Ok(text) = std::fs::read_to_string(&path) else {
        eprintln!("SKIPPED: {} is not readable here", path.display());
        return;
    };
    let sessions = Arc::new(OrderSessions::new());
    // a read names no declared name: a fresh lease reads and writes it
    let mut reader = Some(LeaseState::In(Box::<LeaseIn>::default()));
    let mut writer = Some(LeaseState::Out(Box::<LeaseOut>::default()));
    let mut decoded = 0;
    for line in text.lines() {
        let frame: serde_json::Value = serde_json::from_str(line).expect("a golden line is JSON");
        // a reply with an answer that is `Ok` and holds a value: `[place, {"answer": [0, read], ..}]`
        let answer = &frame[1]["answer"];
        let ok = match (answer.get(0).and_then(serde_json::Value::as_u64), answer.get(1)) {
            (Some(0), Some(ok)) if !ok.is_null() => ok,
            _ => continue,
        };
        let Ok(read) = with_order_lease_naming(&sessions, &mut reader, || {
            serde_json::from_value::<VenueRead>(ok.clone())
        }) else {
            continue; // another reply's answer (a reconnect's)
        };
        // …and writes it back byte for byte, so the field ORDER is the gatewayhub's too.
        let written =
            with_order_lease_naming(&sessions, &mut writer, || serde_json::to_value(&read));
        assert_eq!(written.unwrap(), *ok);
        let node = serde_json::to_value(&read).unwrap();
        assert_eq!(
            serde_json::from_value::<VenueRead>(node).unwrap(),
            read,
            "the node wire's words"
        );
        decoded += 1;
    }
    assert!(
        decoded >= 4,
        "the fixture holds a balance, two open-orders (one a stop with its trigger and kind) and a \
         positions answer, found {decoded}"
    );
}
