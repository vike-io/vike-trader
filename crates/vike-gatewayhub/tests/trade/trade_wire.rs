//! **The trade class on the wire, from a hostile or confused peer, and the two stateless queries.**
//!
//! A raw peer sends what a client library never would: a frame that is not a verb, a value over its
//! bound, a length prefix over the ceiling. The daemon answers each with a protocol `Bye` or a closed
//! connection, never a panic and never a hang, and a well-behaved client opens fine afterwards.
//! The arming table and the preflight legs are asked through the client crate's real one-shots. An order key
//! the client never declared ends the lease too, a client that does not say it reads order keys opens no lease, and a
//! tradehub that holds a session table speaks the keys with the daemon end to end (decision 0317's N5″ amendment).
#![cfg(feature = "trade")]

use std::sync::Arc;
use std::time::Duration;

use vike_execution::{ExecutionClient, Ingest};
use vike_gatewayhub::testkit::gateway::trade_keys;
use vike_gatewayhub::testkit::trade::TradeLaneScript;
use vike_gatewayhub_client::proto::{
    ArmingRowWire, ArmingTableWire, ClockRiskInfoWire, NetReadingWire, PreflightAnswer,
    PreflightLegWire, PreflightPlanWire, PreflightStep, Request, Response, ServerTimeGapWire,
    TradeBye, TradeDown, TradeUp,
};
use vike_gatewayhub_client::test_support::fake_trade_peer::{account, lane_with_capacity};
use vike_gatewayhub_client::trade::{TradeLeaseBuilder, rpc};
use vike_hub_protocol::auth::Scope;
use vike_log::poll::wait_until;
use vike_model::AccountTier;
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{ClockRisk, GridSource, Venue, VenueAdapterDeclarationView};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

use vike_gatewayhub::testkit::{raw_peer, trade_rig};

use raw_peer::Raw;
use trade_rig::{
    Rig, accepted, fast_trade_timings, open, order, quick_config, rig, rig_with, start_args,
};
use vike_gatewayhub::testkit::gateway::TradeKit;

fn trade_open(client_id: &str) -> Request {
    Request::TradeOpen {
        client_id: client_id.to_string(),
        venue: vike_model::Venue::Binance,
        account: vike_model::accounts::account_keys::AccountLabel::Default,
        tier: AccountTier::Demo,
        resume: None,
        takeover: false,
        row: None,
    }
}

fn raw_lease(rig: &Rig) -> Raw {
    let mut raw = Raw::open(rig.gw.addr(), &trade_keys(), Scope::Trade);
    raw.reads_order_keys();
    raw.send(&trade_open("hostile"));
    assert!(matches!(raw.recv::<Response>(), Response::TradeOpened(_)));
    raw
}

/// **A client that does not say it reads order keys opens no lease** (an older tradehub, which writes order ids as
/// text): its `TradeOpen` is answered `TradeRefused` with `TradeWireTooOld` and the update to make, before the account
/// is asked for, and the connection stays positional, answering its next question. A `Reads` that drops the word after
/// one that said it is refused the same way: the last `Reads` is what the client reads. A client that says it opens.
#[test]
fn a_client_that_does_not_read_order_keys_is_refused_before_any_lease_opens() {
    let rig = rig();
    let tier_asks = || {
        rig.lane
            .calls()
            .iter()
            .filter(|c| matches!(c, vike_gatewayhub::testkit::trade::TradeCall::AccountTier { .. }))
            .count()
    };
    let before = tier_asks();
    let silent = Raw::open(rig.gw.addr(), &trade_keys(), Scope::Trade);
    let mut dropped = Raw::open(rig.gw.addr(), &trade_keys(), Scope::Trade);
    dropped.reads_order_keys();
    dropped.send(&vike_hub_protocol::handshake::HandshakeFrame::Reads {
        features: vec!["a_word_no_daemon_reads".to_string()],
    });
    for mut raw in [silent, dropped] {
        raw.send(&trade_open("older-tradehub"));
        match raw.recv::<Response>() {
            Response::TradeRefused { block_word, text } => {
                assert_eq!(block_word.block(), vike_model::ArmingBlock::TradeWireTooOld, "{text}");
                assert!(text.contains("order keys only"), "{text}");
            }
            other => panic!("an older tradehub is refused by name: {other:?}"),
        }
        raw.send(&Request::ArmingQuery);
        assert!(
            matches!(raw.recv::<Response>(), Response::ArmingTable(_)),
            "the connection stays positional"
        );
    }
    assert_eq!(tier_asks(), before, "no lease was opened: the account was never asked for");
    let _lease = raw_lease(&rig);
    assert_eq!(tier_asks(), before + 1, "the client that reads order keys opens");
}

/// The next frame that is not a heartbeat.
fn next_down(raw: &mut Raw) -> TradeDown {
    crate::next_down(raw, Duration::from_secs(5), |f| matches!(f, TradeDown::Heartbeat))
}

#[test]
fn a_frame_that_is_not_a_verb_ends_the_lease_with_a_protocol_bye() {
    let rig = rig();
    let mut raw = raw_lease(&rig);
    raw.send(&serde_json::json!({ "NoSuchVerb": { "x": 1 } }));
    match next_down(&mut raw) {
        TradeDown::Bye(TradeBye::Protocol(words)) => {
            assert!(words.contains("undecodable"), "{words}");
        }
        other => panic!("{other:?}"),
    }
    assert!(raw.closed_within(Duration::from_secs(3)), "the connection stays open after a Bye");
}

/// An older tradehub's `Submit` still naming the order client id under its retired key ends the lease
/// BY NAME: decoding it would default the id away and send the order unnamed.
#[test]
fn a_retired_order_client_id_key_ends_the_lease_by_name() {
    let rig = rig();
    let mut raw = raw_lease(&rig);
    let (old, new) = vike_model::orders::client_id::RETIRED_ORDER_CLIENT_ID_KEYS[0];
    let submit = TradeUp::Submit { command_sequence: 1, order: order("c1") };
    // the lease's coded form (`[place, payload]`), as a lease writes it
    let mut writer = Some(vike_model::lease_names::LeaseState::Out(Box::default()));
    let mut submit = vike_model::orders::client_id::with_order_lease_naming(
        &vike_order_sessions::test_support::table(),
        &mut writer,
        || serde_json::to_value(submit),
    )
    .unwrap();
    let request = submit[1]["order"].as_object_mut().expect("the order is an object");
    let id = request.remove(new).expect("the order names its id");
    request.insert(old.to_string(), id);
    raw.send(&submit);
    match next_down(&mut raw) {
        TradeDown::Bye(TradeBye::Protocol(words)) => {
            assert!(words.contains(&format!("`{old}` is now `{new}`")), "{words}");
        }
        other => panic!("{other:?}"),
    }
    assert!(raw.closed_within(Duration::from_secs(3)), "the connection stays open after a Bye");
}

#[test]
fn a_value_over_its_bound_ends_the_lease_with_a_protocol_bye() {
    let rig = rig();
    // An order id and a symbol have no length on the lease (a key, a name's number; a declaration's text is bounded
    // where it is written and where it is read): the bounds left are a declared name's, a venue's own id's, the empty
    // id and a list's count.
    for hostile in [
        TradeUp::OrderSessions(vike_model::orders::client_id::OrderKeyDeclarations {
            names: vec![(1, 1, "x".repeat(300))],
            ..Default::default()
        }),
        TradeUp::Cancel {
            command_sequence: 1,
            order_client_id: OrderIdKey::EMPTY,
            intent: vike_model::OrderCancelIntent::Unspecified,
        },
        TradeUp::AdoptRestored {
            command_sequence: 1,
            pairs: Vec::new(),
            venue_ids: vec![(key("c1"), "y".repeat(1000).into())],
        },
        TradeUp::WireIds { rid: 1, order_client_ids: vec![key("c1"); 8193] },
    ] {
        let mut raw = raw_lease(&rig);
        raw.send(&hostile);
        assert!(
            matches!(next_down(&mut raw), TradeDown::Bye(TradeBye::Protocol(_))),
            "{hostile:?}"
        );
        assert!(raw.closed_within(Duration::from_secs(3)));
    }
}

/// A key whose session row or foreign number the client never declared names no order the daemon can tell: the lease
/// ends with a protocol `Bye`, as for an undecodable frame. (Written by hand: the raw peer declares what it writes.)
#[test]
fn an_undeclared_order_key_ends_the_lease_with_a_protocol_bye() {
    let rig = rig();
    for undeclared in [[5, 7, 0, 0, 0], [0, 9, 0, 0, 0]] {
        let mut raw = raw_lease(&rig);
        // `Confirm` is `TradeUp`'s place 6 on the lease (`vike_model::lease_codes`)
        raw.send(&serde_json::json!([6, { "command_sequence": 1, "order_client_id": undeclared }]));
        match next_down(&mut raw) {
            TradeDown::Bye(TradeBye::Protocol(words)) => {
                assert!(words.contains("not declared"), "{words}");
            }
            other => panic!("{other:?}"),
        }
        assert!(raw.closed_within(Duration::from_secs(3)));
    }
}

/// A tradehub whose core holds the session table speaks order keys with a daemon that advertises them: each keyed and
/// declared order reaches the adapter (an undeclared key would have ended the lease), and each event comes back named
/// by the core's own key.
#[test]
fn a_keyed_lease_carries_its_orders_and_events_across_the_real_daemon() {
    const WAIT: Duration = Duration::from_secs(5);
    let rig = rig();
    let table = Arc::new(OrderSessions::new());
    let (mut events, mut lane) = lane_with_capacity(64);
    events.sessions = Some(table.clone());
    let session = TradeLeaseBuilder::new(rig.gw.trade_link(), account("tradehub-1"), events)
        .with_timings(fast_trade_timings())
        .open()
        .expect("the lease opens");
    assert!(matches!(
        session.start_adapter(start_args()).expect("answered"),
        vike_gatewayhub_client::proto::AdapterReply::Running { .. }
    ));
    let adapter = rig.lane.adapter("binance", None).expect("the adapter was started");
    let ids = ["E000000k3x9q2m7d1p4OL", "manual-1"];
    let mut exec = session.execution_client();
    for id in ids {
        // the core names its orders in its own table, never the daemon's
        let request = vike_model::OrderRequest { order_client_id: table.parse(id), ..order(id) };
        exec.submit(&request, &table).expect("sent");
    }
    assert!(wait_until(WAIT, || adapter.submitted().len() == ids.len()));
    for id in ids {
        assert!(adapter.emit(accepted(id)));
    }
    let seen = lane.collect_until(WAIT, ids.len(), |i| matches!(i, Ingest::GatewayEvent(_)));
    assert_eq!(seen.len(), ids.len(), "{seen:?}");
    for (ingest, id) in seen.iter().zip(ids) {
        let Ingest::GatewayEvent(event) = ingest else { panic!("{ingest:?}") };
        assert_eq!(event.event.order_client_id().copied(), Some(table.parse(id)), "{id}");
    }
}

#[test]
fn a_length_prefix_over_the_up_ceiling_closes_the_connection_and_the_daemon_survives() {
    let rig = rig();
    let mut raw = raw_lease(&rig);
    // 1 MiB declared, over the 256 KiB trade ceiling: a framing fault, the stream is desynced.
    raw.send_bytes(&(1_048_576u32).to_be_bytes());
    assert!(raw.closed_within(Duration::from_secs(3)));
    // And an ordinary client still opens afterwards.
    let (session, _lane) = open(&rig, "tradehub-1");
    assert!(matches!(
        session.start_adapter(start_args()).expect("answered"),
        vike_gatewayhub_client::proto::AdapterReply::Running { .. }
    ));
}

fn table() -> ArmingTableWire {
    ArmingTableWire {
        properties: [(
            Venue::Binance,
            VenueAdapterDeclarationView {
                adapter_present: true,
                addresses_accounts: true,
                takes_reconcile_trigger: false,
                grid_source: GridSource::InHand,
                clock_declaration_word: vike_model::ClockDeclarationKind::Wired,
            },
        )]
        .into(),
        rows: vec![ArmingRowWire {
            venue: vike_model::Venue::Binance,
            label: vike_model::accounts::account_keys::AccountLabel::Default,
            tier: Some(AccountTier::Demo),
            effective: Some(AccountTier::Demo),
            block_word: vike_model::ArmingBlockWire::from_word("none"),
            account_ids: vec![3],
            book: Some("spot".into()),
        }],
        key_changed: Vec::new(),
        start_inputs: Default::default(),
    }
}

#[test]
fn the_arming_table_and_the_preflight_legs_are_the_lanes_and_bounded() {
    let legs = vec![
        PreflightLegWire::Clock {
            venue: vike_model::Venue::Binance,
            leg: ServerTimeGapWire::ServerTime { server_ms: 10, local_ms: 11, rtt_ms: 2 },
            reason: None,
            at_stake: None,
        },
        PreflightLegWire::Network {
            reading: NetReadingWire::Alive,
            rounds: Some(7),
            since_ms: None,
        },
    ];
    let rig = rig_with(
        TradeLaneScript::new(&["binance"]).with_arming(table()).with_legs(legs.clone()),
        quick_config(),
        TradeKit::default(),
    );
    let link = rig.gw.trade_link();
    assert_eq!(rpc::arming_table(&link).expect("the table"), table());
    let batch = rpc::preflight(&link, &[Venue::Binance], PreflightStep::Batch).expect("legs");
    assert_eq!(batch.legs, legs);
    assert_eq!(batch.plan, None);

    // A venue this build has no adapter for is refused in words, and nothing is probed.
    let err = rpc::preflight(&link, &[Venue::Bybit], PreflightStep::Batch).expect_err("not served");
    assert!(err.to_string().contains("bybit") && err.to_string().contains("binance"), "{err}");
    let many: Vec<Venue> = Venue::ALL.iter().copied().cycle().take(100).collect();
    let err = rpc::preflight(&link, &many, PreflightStep::Batch).expect_err("too many");
    assert!(err.to_string().contains("100 venues"), "{err}");
    // A word this build has no venue for (a newer tradehub's), a short one or one far past any venue's length, is
    // a request it cannot read: refused in words naming it on a connection that answers the next question, and
    // nothing is probed.
    let mut raw = Raw::open(rig.gw.addr(), &trade_keys(), Scope::Trade);
    for word in ["kalshi".to_string(), "v".repeat(500)] {
        raw.send(&serde_json::json!({ "PreflightQuery": { "venues": [word], "step": "Batch" } }));
        match raw.recv::<Response>() {
            Response::Error(text) => assert!(text.contains(&word), "{text}"),
            other => panic!("a venue word this build cannot read is refused: {other:?}"),
        }
    }
    raw.send(&Request::ArmingQuery);
    assert!(
        matches!(raw.recv::<Response>(), Response::ArmingTable(_)),
        "the connection answers on"
    );
    let probes = rig
        .lane
        .calls()
        .iter()
        .filter(|c| matches!(c, vike_gatewayhub::testkit::trade::TradeCall::Preflight { .. }))
        .count();
    assert_eq!(probes, 1, "only the served query reached the lane");
}

/// **Every preflight question reaches the lane with its step and its venues, and its answer comes back
/// whole**: the plan travels in its own field, the legs of a read in `legs`. The daemon holds no schedule
/// of its own: a resample is the CALLER's second question, and the lane sees it as one.
#[test]
fn each_preflight_step_reaches_the_lane_and_its_answer_comes_back() {
    let lists = PreflightPlanWire {
        clock_risks: [(
            "binance".to_string(),
            ClockRiskInfoWire { class: ClockRisk::NonceWindow, remedy: "sync it".to_string() },
        )]
        .into(),
        wired_clock_reads: 1,
        credential_venues: vec!["binance".to_string()],
    };
    let answer = lists.clone();
    let rig = rig_with(
        TradeLaneScript::new(&["binance"]).with_arming(table()).with_preflight(
            move |venues, step| match step {
                PreflightStep::Plan => {
                    PreflightAnswer { legs: Vec::new(), plan: Some(answer.clone()) }
                }
                other => PreflightAnswer {
                    legs: vec![PreflightLegWire::Network {
                        reading: NetReadingWire::Dead(format!("{other:?} {venues:?}")),
                        rounds: None,
                        since_ms: Some(5),
                    }],
                    plan: None,
                },
            },
        ),
        quick_config(),
        TradeKit::default(),
    );
    let link = rig.gw.trade_link();
    let venues = [Venue::Binance];
    let plan = rpc::preflight(&link, &venues, PreflightStep::Plan).expect("the plan");
    assert_eq!(plan.plan, Some(lists), "the plan crosses in its own field");
    assert!(plan.legs.is_empty(), "a plan measures nothing");
    for step in [PreflightStep::Clock, PreflightStep::Credential, PreflightStep::Network] {
        let got = rpc::preflight(&link, &venues, step).expect("a read");
        assert_eq!(got.plan, None, "{step:?}");
        assert_eq!(
            got.legs,
            vec![PreflightLegWire::Network {
                reading: NetReadingWire::Dead(format!("{step:?} [\"binance\"]")),
                rounds: None,
                since_ms: Some(5),
            }],
            "{step:?}: the lane saw the step and the venues"
        );
    }
    let asked: Vec<PreflightStep> = rig
        .lane
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            vike_gatewayhub::testkit::trade::TradeCall::Preflight { step, .. } => Some(step),
            _ => None,
        })
        .collect();
    assert_eq!(
        asked,
        [
            PreflightStep::Plan,
            PreflightStep::Clock,
            PreflightStep::Credential,
            PreflightStep::Network
        ]
    );
}
