//! The RiskGate must judge an order against ONE instrument — the ORDER's.
//!
//! An `Engine` admits orders for its primary symbol OR anything in `extra_symbols`
//! (`accepts_symbol_key`), so the `RiskContext` must read the ORDER symbol for everything: its
//! `multiplier_of` and `initial_margin_for`, and also its position (`gate_position_size`), reversal credit and
//! priceless mark. A mixture is worse than either basis alone: `is_covered_reduce` reads
//! `ctx.position_size`, and a covered reduce BYPASSES the min-qty / min-notional floors
//! (deliberately, so a protective bracket leg can always close a position). Fed the WRONG
//! symbol's position, a brand-new short in instrument B is laundered past those floors because the
//! account happens to be long instrument A.
//!
//! A single-symbol engine reads the same `f64` either way (`request.symbol == self.symbol`).

use vike_execution::testing::RecordingClient;
use vike_execution::{Engine, EventBusOutbox, EventHandler};
use vike_model::OrderRequest;
use vike_model::RiskLimits;
use vike_model::Venue;
use vike_model::events::Event;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

use crate::fill::fill;

use vike_execution::testing::EngineBuilder;

const VENUE: Venue = Venue::Binance;
const MOUNTED: &str = "BTCUSDT";
const EXTRA: &str = "ETHUSDT";

/// An engine mounting `BTCUSDT` that also accepts `ETHUSDT`, with a min-qty floor high
/// enough that only a COVERED REDUCE can get a small order past it.
fn engine() -> Engine<RecordingClient<OrderSessions>> {
    EngineBuilder {
        venue: VENUE,
        symbol: MOUNTED.into(),
        limits: RiskLimits { min_qty: Some(10.0), ..RiskLimits::new() },
        extra_symbols: vec![EXTRA.to_string()],
        ..Default::default()
    }
    .build::<OrderSessions>()
}

fn order(
    order_client_id: &str,
    symbol: &str,
    side: i32,
    qty: f64,
    reduce_only: bool,
) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: VENUE,
        symbol: symbol.into(),
        side,
        qty,
        order_type: vike_model::OrderType::Market,
        reduce_only,
        ..Default::default()
    }
}

/// Establish a genuine +10 BTCUSDT position by submitting and filling a passing order.
fn long_10_btc(e: &mut Engine<RecordingClient<OrderSessions>>) {
    let mut ob = EventBusOutbox::default();
    e.submit_order(&order("seed", MOUNTED, 1, 10.0, false), 1, &mut ob);
    e.on_event(
        &Event::Fill(fill(VENUE.word(), "seed", "t-seed", MOUNTED, 1, 10.0, 60_000.0)),
        &mut ob,
    );
    let p = e
        .account
        .positions
        .get(&(
            vike_model::InstrumentKey::new(VENUE, MOUNTED),
            vike_model::events::PositionSide::Both,
        ))
        .map(|p| p.size)
        .unwrap_or(0.0);
    assert!((p - 10.0).abs() < 1e-12, "seed position must be +10 {MOUNTED}, got {p}");
}

/// Long 10 BTCUSDT; a small `reduce_only` SELL of ETHUSDT is an OPENING short in an instrument the
/// account is FLAT in, so the min-qty floor must apply and deny it (with the BTCUSDT +10 as
/// `ctx.position_size`, `is_covered_reduce(-1, +10.0, 0.5)` would bypass the floor).
#[test]
fn foreign_symbol_sell_is_not_laundered_by_the_mounted_symbols_long() {
    let mut e = engine();
    long_10_btc(&mut e);

    let before = e.client.submissions.len();
    let mut ob = EventBusOutbox::default();
    e.submit_order(&order("eth-1", EXTRA, -1, 0.5, true), 2, &mut ob);

    assert_eq!(
        e.client.submissions.len(),
        before,
        "a sub-floor OPENING short in {EXTRA} must be denied: the account is flat in {EXTRA}, \
         and the +10 {MOUNTED} position is a different instrument"
    );
}

/// The anti-stranding bypass still works where it is legitimate: the SAME small `reduce_only`
/// sell, on the symbol actually held, is a covered reduce and passes the floor (so the test above
/// cannot pass by denying everything).
#[test]
fn a_genuine_covered_reduce_on_the_held_symbol_still_bypasses_the_floor() {
    let mut e = engine();
    long_10_btc(&mut e);

    let before = e.client.submissions.len();
    let mut ob = EventBusOutbox::default();
    e.submit_order(&order("btc-red", MOUNTED, -1, 0.5, true), 2, &mut ob);

    assert_eq!(
        e.client.submissions.len(),
        before + 1,
        "a sub-floor reduce COVERED by the real {MOUNTED} position must still pass the floor"
    );
}

/// The converse direction: a foreign-symbol order must not be blocked by a position it has
/// nothing to do with either. Flat in BTCUSDT, an above-floor ETHUSDT open is admitted.
#[test]
fn foreign_symbol_open_above_the_floor_is_admitted() {
    let mut e = engine();
    let before = e.client.submissions.len();
    let mut ob = EventBusOutbox::default();
    e.submit_order(&order("eth-2", EXTRA, -1, 25.0, false), 2, &mut ob);
    assert_eq!(
        e.client.submissions.len(),
        before + 1,
        "an above-floor open in {EXTRA} is an ordinary order and must be admitted"
    );
}

/// A single-symbol engine (`request.symbol == self.symbol`) keeps the common path: covered reduce
/// bypasses the floor, a sub-floor open is denied.
#[test]
fn single_symbol_engine_behaviour_is_unchanged() {
    let mut e = EngineBuilder {
        venue: VENUE,
        symbol: MOUNTED.into(),
        limits: RiskLimits { min_qty: Some(10.0), ..RiskLimits::new() },
        ..Default::default()
    }
    .build::<OrderSessions>();
    // no extra_symbols: the only reachable symbol is the mounted one
    let mut ob = EventBusOutbox::default();
    e.submit_order(&order("s1", MOUNTED, 1, 10.0, false), 1, &mut ob);
    e.on_event(&Event::Fill(fill(VENUE.word(), "s1", "t1", MOUNTED, 1, 10.0, 60_000.0)), &mut ob);

    // covered reduce bypasses the floor
    let before = e.client.submissions.len();
    e.submit_order(&order("s2", MOUNTED, -1, 0.5, true), 2, &mut ob);
    assert_eq!(e.client.submissions.len(), before + 1, "covered reduce still bypasses");

    // a sub-floor OPEN is still denied
    let before = e.client.submissions.len();
    e.submit_order(&order("s3", MOUNTED, 1, 0.5, false), 3, &mut ob);
    assert_eq!(e.client.submissions.len(), before, "sub-floor open still denied");
}
