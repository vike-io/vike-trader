//! `AppliedFill.position_after` must report the position of the FILL's symbol.
//!
//! `collect_applied_fills` is set by the runtime iff a strategy is mounted; each entry is
//! handed to that strategy's `on_fill` as the position after THAT fill
//! (`crates/vike-core/src/runtime/hot/order_events.rs`'s `dispatch_applied_fills` reads
//! `af.position_after`).
//!
//! `Engine::position_size` delegates to the engine's PRIMARY symbol, so on an engine
//! carrying `extra_symbols` it would report another instrument's position for a secondary-symbol
//! fill, silently, and a strategy sizing off `on_fill` would act on that inventory. Single-symbol
//! engines read the same `f64` either way (`fill.symbol == self.symbol`).

use vike_execution::testing::RecordingClient;
use vike_execution::{Account, BalanceMode, Engine, EventBusOutbox, EventHandler};
use vike_model::OrderRequest;
use vike_model::RiskLimits;
use vike_model::Venue;
use vike_model::events::Event;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;
use vike_risk::RiskGate;

use crate::fill::fill;

use vike_execution::testing::EngineBuilder;

const VENUE: Venue = Venue::Binance;
const PRIMARY: &str = "BTCUSDT";
const SECONDARY: &str = "ETHUSDT";

fn engine() -> Engine<RecordingClient<OrderSessions>> {
    let mut e = EngineBuilder {
        venue: VENUE,
        symbol: PRIMARY.into(),
        extra_symbols: vec![SECONDARY.to_string()],
        ..Default::default()
    }
    .build();
    // what the runtime sets iff a strategy is mounted
    e.collect_applied_fills = true;
    e
}

fn order(order_client_id: &str, symbol: &str, side: i32, qty: f64) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: VENUE,
        symbol: symbol.into(),
        side,
        qty,
        order_type: vike_model::OrderType::Market,
        ..Default::default()
    }
}

/// Two symbols on one engine: each fill reports ITS OWN symbol's position, not the BTCUSDT `+10.0`
/// that `position_size(PositionSide::Both)` (the primary symbol) would give the ETHUSDT fill.
#[test]
fn each_fill_reports_its_own_symbols_position() {
    let mut e = engine();
    let mut ob = EventBusOutbox::default();

    e.submit_order(&order("b1", PRIMARY, 1, 10.0), 1, &mut ob);
    e.on_event(&Event::Fill(fill(VENUE.word(), "b1", "t-b1", PRIMARY, 1, 10.0, 60_000.0)), &mut ob);

    e.submit_order(&order("e1", SECONDARY, 1, 3.0), 2, &mut ob);
    e.on_event(&Event::Fill(fill(VENUE.word(), "e1", "t-e1", SECONDARY, 1, 3.0, 3_000.0)), &mut ob);

    assert_eq!(e.applied_fills.len(), 2, "both fills must be collected");
    assert_eq!(e.applied_fills[0].fill.symbol.as_str(), PRIMARY);
    assert!(
        (e.applied_fills[0].position_after - 10.0).abs() < 1e-12,
        "{PRIMARY} fill must report the {PRIMARY} position, got {}",
        e.applied_fills[0].position_after
    );
    assert_eq!(e.applied_fills[1].fill.symbol.as_str(), SECONDARY);
    assert!(
        (e.applied_fills[1].position_after - 3.0).abs() < 1e-12,
        "{SECONDARY} fill must report the {SECONDARY} position (3.0), not the {PRIMARY} \
         position (10.0); got {}",
        e.applied_fills[1].position_after
    );
}

/// The per-fill snapshot law: within a multi-fill batch on ONE symbol, each entry carries the
/// position after ITS OWN fill, not the batch total.
#[test]
fn a_multi_fill_batch_still_snapshots_each_fill_separately() {
    let mut e = engine();
    let mut ob = EventBusOutbox::default();

    e.submit_order(&order("b1", PRIMARY, 1, 30.0), 1, &mut ob);
    e.on_event(&Event::Fill(fill(VENUE.word(), "b1", "t1", PRIMARY, 1, 10.0, 60_000.0)), &mut ob);
    e.on_event(&Event::Fill(fill(VENUE.word(), "b1", "t2", PRIMARY, 1, 10.0, 60_100.0)), &mut ob);
    e.on_event(&Event::Fill(fill(VENUE.word(), "b1", "t3", PRIMARY, 1, 10.0, 60_200.0)), &mut ob);

    let got: Vec<f64> = e.applied_fills.iter().map(|a| a.position_after).collect();
    assert_eq!(got.len(), 3);
    for (i, want) in [10.0f64, 20.0, 30.0].iter().enumerate() {
        assert!(
            (got[i] - want).abs() < 1e-12,
            "partial {i} must see the position after ITS fill ({want}), got {}",
            got[i]
        );
    }
}

/// A single-symbol engine (`fill.symbol == self.symbol` for every fill) reads the same value.
#[test]
fn single_symbol_engine_is_unchanged() {
    let mut e = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        VENUE,
        PRIMARY,
    );
    e.share_sessions(vike_order_sessions::test_support::table());
    e.collect_applied_fills = true;
    let mut ob = EventBusOutbox::default();

    e.submit_order(&order("b1", PRIMARY, 1, 7.0), 1, &mut ob);
    e.on_event(&Event::Fill(fill(VENUE.word(), "b1", "t1", PRIMARY, 1, 7.0, 60_000.0)), &mut ob);

    assert_eq!(e.applied_fills.len(), 1);
    assert!((e.applied_fills[0].position_after - 7.0).abs() < 1e-12);
}

/// **F2 (found in review of the multi-currency branch, fixed there).** A fill whose `trade_id` the
/// account already folded under a DIFFERENT (symbol, side, qty, px) is a COLLISION: `Account::apply_fill`
/// refuses it (`colliding_fills_refused`) and books nothing. The fill arm of `Engine::on_event`
/// used to return early only for a `Duplicate`, so it went on to push an `AppliedFill` and answer
/// `Fold::Applied`: a mounted strategy got `on_fill` for a fill the account did not hold, and the
/// per-mount ledger (`dispatch_applied_fills`) booked it. The arm now stops at anything but `Applied`.
#[test]
fn f2_a_fill_the_account_refused_as_a_collision_never_reaches_on_fill() {
    let mut e = engine();
    let mut ob = EventBusOutbox::default();
    e.submit_order(&order("b1", PRIMARY, 1, 10.0), 1, &mut ob);
    e.on_event(
        &Event::Fill(fill(VENUE.word(), "b1", "t-same", PRIMARY, 1, 10.0, 60_000.0)),
        &mut ob,
    );
    assert_eq!(e.applied_fills.len(), 1, "PREMISE: the first fill folded");

    // the same trade id on another symbol and size: the account refuses it as a collision
    e.submit_order(&order("e1", SECONDARY, 1, 3.0), 2, &mut ob);
    let verdict = e.on_event(
        &Event::Fill(fill(VENUE.word(), "e1", "t-same", SECONDARY, 1, 3.0, 3_000.0)),
        &mut ob,
    );
    assert_eq!(e.account.colliding_fills_refused, 1, "PREMISE: the account refused it");
    assert_eq!(e.applied_fills.len(), 1, "a refused fill is not delivered to on_fill");
    assert!(
        matches!(verdict, vike_execution::EventBusFold::Dropped),
        "and the fold says it was dropped, not applied: {verdict:?}"
    );
}
