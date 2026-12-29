//! The wheel-backed watchdog sweep (audit co6), the runtime's PriceBoard write-sites, and (at the
//! bottom) the RISK CLOCK: the margin call and the drawdown latch of every engine off the timer wheel.

use super::*;
use crate::runtime::test_support::{core_of, drive_bar, said_note, said_notes, sim_engine_with};
use crate::testkit::mount_of;
use vike_execution::testing::engine_on;
use vike_model::Venue;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

// ---- audit co6: the watchdog sweep backed by the TimerWheel at the drain boundary ----

/// Backing the watchdog with the [`TimerWheel`] at the drain-loop boundary
/// ([`CoreThread::drive_due_timers`]) drives the SAME sweep at the SAME cadence as the retired
/// per-message `Ingest::Watchdog` dispatch: the confirm-grace ladder transitions are identical to
/// `watchdog_soft_warns_in_grace_then_rejects_after_it`, but now fired via the boundary path
/// instead of a direct `sweep_stuck_orders()`. ack=1000, grace=1000 ⇒ reject 2000, extended 3000.
#[test]
fn watchdog_wheel_matches_direct_sweep_transitions() {
    let mut core = test_core();
    core.hot.config.submit_ack_timeout = Some(std::time::Duration::from_millis(1000));
    core.hot.config.submit_ack_confirm_grace = std::time::Duration::from_millis(1000);
    core.arm_boundary_timers(0); // tick = 500ms; StuckSweep armed at 500ms
    assert!(!core.cold.timers.is_empty(), "the watchdog arms the boundary sweep timer");
    core.hot.engine.submit_order(&stuck_request("c1"), 0, &mut EventBusOutbox::default());

    // boundary at 1500 — inside the grace: stage-1 active confirm, NO reject
    core.drive_due_timers(1500);
    assert_eq!(core.hot.engine.registry[&key("c1")].status, vike_model::OrderStatus::Initialized);
    assert!(core.confirm_named(oid("c1")).is_some(), "flagged awaiting confirm");
    assert_eq!(
        core.hot.engine.client.confirms,
        vec!["c1".to_string()],
        "active confirm issued once"
    );

    // an intermediate boundary (1600) must NOT fire a second sweep — the timer re-armed at 2000
    core.drive_due_timers(1600);
    assert_eq!(
        core.hot.engine.client.confirms,
        vec!["c1".to_string()],
        "no spurious mid-cadence sweep — the wheel fast-skips until the next deadline"
    );

    // boundary at 2500 — past the plain reject deadline but the in-flight-confirm guard DEFERS
    core.drive_due_timers(2500);
    assert_eq!(
        core.hot.engine.registry[&key("c1")].status,
        vike_model::OrderStatus::Initialized,
        "guard defers past the plain deadline, exactly like the direct sweep"
    );

    // boundary at 3500 — past the extended deadline, still pre-ack: backstop reject
    core.drive_due_timers(3500);
    assert_eq!(
        core.hot.engine.registry[&key("c1")].status,
        vike_model::OrderStatus::Rejected,
        "the wheel-driven sweep terminalizes the stuck order identically"
    );
    assert!(!core.confirm_named(oid("c1")).is_some(), "guard bookkeeping self-cleans");
}

/// Default config (watchdog off): arming the boundary timers adds NOTHING, the wheel stays empty,
/// and driving it is a strict no-op — the runtime gates the boundary advance behind `is_empty`, so
/// the wheel-free fold path is byte-identical to today.
#[test]
fn boundary_timers_noop_when_watchdog_disabled() {
    let mut core = test_core(); // submit_ack_timeout defaults to None
    core.arm_boundary_timers(0);
    assert!(core.cold.timers.is_empty(), "no timer armed when the watchdog is disabled");
    core.hot.engine.submit_order(&stuck_request("c1"), 0, &mut EventBusOutbox::default());
    core.drive_due_timers(999_999); // even a huge now fires nothing
    assert_eq!(core.hot.engine.registry[&key("c1")].status, vike_model::OrderStatus::Initialized);
    assert!(core.hot.engine.client.confirms.is_empty(), "disabled watchdog issues no confirm");
}

/// The [`TimerKind::StuckSweep`] timer is self-rescheduling — it fires on EVERY cadence boundary
/// it is due, not once. After each firing boundary the wheel is still armed for the next, so the
/// sweep keeps running across the whole session (the old OS-thread-per-tick cadence).
#[test]
fn watchdog_wheel_rearms_across_cadences() {
    let mut core = test_core();
    core.hot.config.submit_ack_timeout = Some(std::time::Duration::from_millis(1000));
    core.arm_boundary_timers(0);
    core.hot.engine.submit_order(&stuck_request("c1"), 0, &mut EventBusOutbox::default());
    for now in [1500, 2000, 2500, 3000] {
        core.drive_due_timers(now);
        assert!(!core.cold.timers.is_empty(), "the cadence timer re-arms after firing (now={now})");
    }
    // the sweep genuinely ran (stage-1 confirm was issued), proving the fires were real
    assert_eq!(core.hot.engine.client.confirms, vec!["c1".to_string()]);
}

// ---- portfolio-observer PR-1 T4: the runtime's PriceBoard write-sites ----

/// The Quote/Trade tick lanes additionally feed `Engine.price_board` (Tasks 1-3) at
/// dispatch time, alongside the existing `account.set_mark` — a plain field store, no behavior
/// change to the pre-existing account-mark/strategy-dispatch path.
#[test]
fn tick_lanes_feed_the_price_board() {
    let mut core = test_core();
    let venue = core.hot.engine.venue;
    let symbol = core.hot.engine.symbol;
    core.dispatch(Ingest::Quote(QuoteUpdate {
        venue,
        symbol: symbol.as_str().into(),
        quote: TickQuote {
            timestamp: 1_000,
            local_timestamp: 0,
            bid: 99.0,
            ask: 101.0,
            bid_size: 1.0,
            ask_size: 1.0,
            symbol: Default::default(),
        },
        lane: vike_execution::TickLaneNo::NONE,
    }));
    core.dispatch(Ingest::Trade(TradeUpdate {
        venue,
        symbol: symbol.as_str().into(),
        trade: TickTrade {
            timestamp: 2_000,
            local_timestamp: 0,
            price: 100.5,
            size: 1.0,
            is_buyer_maker: false,
            symbol: Default::default(),
        },
        lane: vike_execution::TickLaneNo::NONE,
    }));
    let c = core
        .hot
        .engine
        .price_board
        .cell(vike_model::InstrumentKey::new(venue, &symbol))
        .expect("board fed");
    assert_eq!(c.bid, Some((99.0, 1_000)));
    assert_eq!(c.ask, Some((101.0, 1_000)));
    assert_eq!(c.last_trade, Some((100.5, 2_000)));
    // existing behavior unchanged: account mark = trade price (last write wins)
    assert_eq!(
        core.hot.engine.account_mark(vike_model::InstrumentKey::new(venue, &symbol)),
        Some(100.5)
    );
}

// ---- the CLOCK sweeps EVERY engine, the mounted ones too (owner ruling 2026-10-25) --------------
// «OANDA will be checked for margin once per closed candle, not every 30 seconds: no!! what if the
// candles are 4h, you will check once per 4h?? no, check once per 30 sec.» The margin call and the
// drawdown latch used to run from `drive_strategy`'s closed bar alone for an engine a mount drives, so
// a mount on a 4-hour series was looked at once per 4 hours. The boundary timer now sweeps every live
// engine. Most tests below are the mounted-only node the live root builds when every admitting venue is
// mounted: `PriceOnlyConfig::venues` is EMPTY, so the config is only the clock (cadence and age bound).

/// A mount that trades nothing: the 4-hour series it listens to never closes in these tests.
struct Idle;

impl Strategy<LiveBroker<'_>> for Idle {}

pub(super) fn margin() -> vike_model::MarginCallConfig {
    vike_model::MarginCallConfig {
        maintenance_margin_requirement: 0.05,
        warn_fraction: 0.05,
        buffer: 0.10,
    }
}

/// A clock config: seed 100, the price-only set `venues` (empty = a mounted-only node), and, when `mounted`,
/// a mount of `sim` on a 4-HOUR series.
pub(super) fn clock_config(
    margin_call: Option<vike_model::MarginCallConfig>,
    drawdown: Option<f64>,
    venues: &[&str],
    mounted: bool,
) -> CoreConfig {
    CoreConfig {
        seed_cash: 100.0,
        margin_call,
        max_drawdown: drawdown,
        strategy: mounted
            .then(|| mount_of(vike_model::Venue::Sim, "BTCUSDT", "4h", Box::new(Idle))),
        price_only: Some(PriceOnlyConfig {
            venues: venues
                .iter()
                .map(|v| vike_model::Venue::from_word(v).expect("a venue's word"))
                .collect(),
            sweep_interval: std::time::Duration::from_secs(30),
            max_price_age: std::time::Duration::from_secs(60),
            price_source: Default::default(),
        }),
        ..CoreConfig::default()
    }
}

/// `(primary sim, extra bybit)`, seeds 100 each.
pub(super) fn clock_core(config: CoreConfig) -> CoreThread<RecordingClient<OrderSessions>> {
    core_of(
        sim_engine_with(RecordingClient::<OrderSessions>::default()),
        vec![(
            100.0,
            engine_on(Venue::Bybit, "ETHUSDT", RecordingClient::<OrderSessions>::default()),
        )],
        config,
    )
}

/// The mounted-engine clock skips said (`core.risk.skip.stale_mounted*`).
pub(super) fn mounted_skip_notes(core: &CoreThread<RecordingClient<OrderSessions>>) -> usize {
    let mounted = [NoteCoreRiskId::SkipStaleMounted, NoteCoreRiskId::SkipStaleMountedLatch];
    said_notes(core, &mounted.map(NoteCoreRiskId::word)).len()
}

/// A closed bar of `sim`'s 4-hour series closing at `close`.
fn bar_4h(ts: i64, close: f64) -> (SeriesKey, Bar) {
    let key = SeriesKey::from_words("sim", "BTCUSDT", "4h").expect("roster words");
    (key, flat_bar_unit_volume(ts, close))
}

/// ⚠ **THE RULING: a mounted engine on 4-hour bars is margin-called by the CLOCK, between bars.** Long 10
/// at 100 on a seed of 100 with the market at 40 (a breach), quoted 5 s before the sweep, and NO bar
/// anywhere: the sweep at the first interval releases the reduce-only close. Before the ruling a venue a
/// mount drives was swept only by its own closed bar, and a node with no price-only venue armed no timer.
#[test]
fn a_mounted_engine_on_4h_bars_is_margin_called_by_the_clock_between_bars() {
    let mut core = clock_core(clock_config(Some(margin()), None, &[], true));
    set_position(&mut core.hot.engine, "sim", "BTCUSDT", 10.0, 100.0);
    core.hot.engine.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        40.5,
        25_000,
    );
    core.arm_boundary_timers(0);
    assert!(!core.cold.timers.is_empty(), "a mounted-only node arms the clock");

    core.drive_due_timers(29_000);
    assert!(core.hot.engine.client.submissions.is_empty(), "not due before the interval");
    core.drive_due_timers(30_100);
    let sent = &core.hot.engine.client.submissions;
    assert_eq!(sent.len(), 1, "the breached MOUNTED engine is liquidated at the first sweep");
    assert!(sent[0].reduce_only, "…as a reduce-only close");
    let liquidating = said_note(&core, NoteCoreRiskId::MarginCallLiquidating.word());
    assert!(!liquidating.is_empty(), "{:?}", core.hot.recent);
}

/// The warning band is announced by the clock too: long 20 at 100 on a seed of 100, the market at 100,
/// equity 100 against a maintenance requirement of 100 - inside the 5% band, short of the liquidation line.
#[test]
fn a_mounted_engine_in_the_warning_band_is_warned_by_the_clock_between_bars() {
    let mut core = clock_core(clock_config(Some(margin()), None, &[], true));
    set_position(&mut core.hot.engine, "sim", "BTCUSDT", 20.0, 100.0);
    core.hot.engine.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        100.0,
        100.5,
        25_000,
    );
    core.arm_boundary_timers(0);
    core.drive_due_timers(30_100);
    assert!(
        !said_note(&core, NoteCoreRiskId::MarginCallWarning.word()).is_empty(),
        "warned within one interval of the breach: {:?}",
        core.hot.recent
    );
    assert!(core.hot.engine.client.submissions.is_empty(), "a warning releases nothing");
}

/// ⚠ **THE SAME STALENESS RULES.** A mounted engine whose open position's only price is older than the bound
/// is SKIPPED by the margin call (no liquidation), the skip is said ONCE however many sweeps pass, a
/// fresh quote brings the engine back in the same breath, and a later outage is a new episode. (The
/// drawdown latch is deliberately NOT part of this: it prices a stale MOUNTED engine as the closed bars
/// do, see `a_stale_mounted_engine_does_not_blind_the_clocks_latch…` below.)
#[test]
fn a_mounted_engine_with_a_stale_mark_is_skipped_once_by_the_clock() {
    let mut core = clock_core(clock_config(Some(margin()), None, &[], true));
    set_position(&mut core.hot.engine, "sim", "BTCUSDT", 10.0, 100.0);
    core.hot.engine.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        40.5,
        1,
    ); // stamped at t=1
    core.arm_boundary_timers(0);

    for now in [70_000, 101_000, 132_000] {
        core.drive_due_timers(now);
    }
    assert!(core.hot.engine.client.submissions.is_empty(), "no liquidation off a stale quote");
    assert_eq!(
        mounted_skip_notes(&core),
        1,
        "said once, not at every sweep: {:?}",
        core.hot.recent
    );

    // The feed comes back: a fresh quote, the same breach - the next sweep (due at 162 000) acts.
    core.hot.engine.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        40.5,
        162_500,
    );
    core.drive_due_timers(163_000);
    assert_eq!(core.hot.engine.client.submissions.len(), 1, "liquidated on the fresh mark");

    // A LATER outage (the position is still open) is a new episode and is said again.
    core.drive_due_timers(260_000);
    assert_eq!(mounted_skip_notes(&core), 2, "{:?}", core.hot.recent);
}

/// The drawdown latch rides the clock for a node with no price-only venue: a 50% loss of the capital on
/// the MOUNTED engine flips every engine to liquidate-only at the sweep, with no bar anywhere.
#[test]
fn the_clock_runs_the_drawdown_latch_for_a_mounted_only_node() {
    let mut core = clock_core(clock_config(None, Some(0.2), &[], true));
    set_position(&mut core.hot.engine, "sim", "BTCUSDT", 10.0, 100.0);
    core.hot.engine.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        90.0,
        90.5,
        25_000,
    );
    core.arm_boundary_timers(0);

    core.drive_due_timers(29_000);
    assert_eq!(core.hot.engine.trading_state, TradingState::Active, "not due yet");
    core.drive_due_timers(30_100);
    assert_eq!(core.hot.engine.trading_state, TradingState::Reducing);
    assert_eq!(core.hot.extra_engines[0].1.trading_state, TradingState::Reducing, "account-wide");
    let trips = said_note(&core, NoteCoreRiskId::LatchTripped.word());
    assert!(!trips.is_empty(), "{:?}", core.hot.recent);
}

/// A mounted engine and a price-only one are swept alike, each by its own number: the breached engines of
/// both kinds are liquidated once at the first sweep, in their own books.
#[test]
fn the_clock_sweeps_a_mounted_and_a_price_only_engine_alike() {
    let mut core = clock_core(clock_config(Some(margin()), None, &["bybit"], true));
    for (engine, venue, symbol) in [
        (&mut core.hot.extra_engines[0].1, "bybit", "ETHUSDT"),
        (&mut core.hot.engine, "sim", "BTCUSDT"),
    ] {
        set_position(engine, venue, symbol, 10.0, 100.0);
        let key = engine.instrument(symbol.into());
        engine.price_board.set_quote(key, 40.0, 40.5, 25_000);
    }
    core.arm_boundary_timers(0);
    core.drive_due_timers(30_100);
    assert_eq!(core.hot.engine.client.submissions.len(), 1, "the mounted engine");
    assert_eq!(core.hot.extra_engines[0].1.client.submissions.len(), 1, "the price-only engine");
}

/// TWO ACCOUNTS OF ONE VENUE, both mounted-venue engines: the labelled account's breach is closed in ITS
/// book (`EngineRoute::Engine`), and the default account, flat, is not touched.
#[test]
fn the_clock_closes_a_labelled_accounts_breach_in_its_own_book() {
    let mut alt = engine_on(Venue::Sim, "BTCUSDT", RecordingClient::<OrderSessions>::default());
    alt.route_key = vike_execution::testing::account_key("sim#ALT");
    let mut core = core_of(
        sim_engine_with(RecordingClient::<OrderSessions>::default()),
        vec![(100.0, alt)],
        clock_config(Some(margin()), None, &[], false),
    );
    set_position(&mut core.hot.extra_engines[0].1, "sim", "BTCUSDT", 10.0, 100.0);
    core.hot.extra_engines[0].1.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        40.5,
        25_000,
    );
    core.arm_boundary_timers(0);
    core.drive_due_timers(30_100);
    assert_eq!(core.hot.extra_engines[0].1.client.submissions.len(), 1, "ALT's own book is closed");
    assert!(
        core.hot.engine.client.submissions.is_empty(),
        "…and the default account's is not touched"
    );
}

/// A STOPPED (retired) engine is skipped: its client is detaching, a liquidation could only be refused.
#[test]
fn the_clock_skips_a_stopped_engine() {
    let mut alt = engine_on(Venue::Sim, "BTCUSDT", RecordingClient::<OrderSessions>::default());
    alt.route_key = vike_execution::testing::account_key("sim#ALT");
    let mut core = core_of(
        sim_engine_with(RecordingClient::<OrderSessions>::default()),
        vec![(100.0, alt)],
        clock_config(Some(margin()), None, &[], false),
    );
    set_position(&mut core.hot.extra_engines[0].1, "sim", "BTCUSDT", 10.0, 100.0);
    core.hot.extra_engines[0].1.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        40.5,
        25_000,
    );
    core.cold.retired_engines.with(&mut core.rare, |v| v.push(1));
    core.arm_boundary_timers(0);
    core.drive_due_timers(30_100);
    assert!(
        core.hot.extra_engines[0].1.client.submissions.is_empty(),
        "nothing sent to a dead engine"
    );
    assert_eq!(mounted_skip_notes(&core), 0, "a stop is no skip episode: {:?}", core.hot.recent);
}

/// A stopped engine's FROZEN mark does not blind the clock's latch: the tombstone keeps its position (the
/// operator's to close) but its board never moves again, so priced by the age bound it would read stale for
/// ever and every clock sweep would skip the whole node. It is priced as the bar path prices it, and a real
/// loss on a live engine still trips the latch.
#[test]
fn a_stopped_engines_frozen_mark_does_not_blind_the_clock_latch() {
    let mut alt = engine_on(Venue::Sim, "BTCUSDT", RecordingClient::<OrderSessions>::default());
    alt.route_key = vike_execution::testing::account_key("sim#ALT");
    let mut core = core_of(
        sim_engine_with(RecordingClient::<OrderSessions>::default()),
        vec![
            (100.0, alt),
            (
                100.0,
                engine_on(Venue::Bybit, "ETHUSDT", RecordingClient::<OrderSessions>::default()),
            ),
        ],
        clock_config(None, Some(0.2), &["bybit"], false),
    );
    set_position(&mut core.hot.extra_engines[0].1, "sim", "BTCUSDT", 1.0, 100.0);
    core.hot.extra_engines[0].1.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        100.0,
        100.5,
        1,
    ); // frozen at t=1
    core.cold.retired_engines.with(&mut core.rare, |v| v.push(1));
    set_position(&mut core.hot.extra_engines[1].1, "bybit", "ETHUSDT", 10.0, 100.0);
    core.hot.extra_engines[1].1.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Bybit, "ETHUSDT"),
        50.0,
        50.5,
        25_000,
    );
    core.arm_boundary_timers(0);
    core.drive_due_timers(30_100);
    assert_eq!(core.hot.engine.trading_state, TradingState::Reducing, "{:?}", core.hot.recent);
}

/// ⚠ **NO DOUBLE LIQUIDATION: a bar and the clock in the same moment.** The bar path releases the close; the
/// clock sweep that follows within one interval finds the engine already liquidating and adds nothing
/// (the close has not folded back yet). The quiet window is ONE interval, but the close still IN FLIGHT is
/// netted from the next one for as long as it lives (second review, 1): a sweep after the window does not send
/// the same close again while the first is unfilled; once that order is gone the engine is judged afresh.
#[test]
fn a_bar_then_the_clock_do_not_both_liquidate_an_engine() {
    let mut core = clock_core(clock_config(Some(margin()), None, &[], false));
    set_position(&mut core.hot.engine, "sim", "BTCUSDT", 10.0, 100.0);
    core.hot.engine.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        40.5,
        10_000,
    );
    core.arm_boundary_timers(0);

    let (key, bar) = bar_4h(10_000, 40.0);
    core.hot.engine.now_ms = 10_000;
    drive_bar(&mut core, &key, &crate::BarHistory::from(vec![bar.clone()]));
    assert_eq!(core.hot.engine.client.submissions.len(), 1, "the closed bar liquidates");

    core.drive_due_timers(30_100); // 20 s later, the order not yet folded back
    assert_eq!(core.hot.engine.client.submissions.len(), 1, "the clock adds no second order");
    core.drive_due_timers(61_000); // a whole interval after the release: the window is over, the close is not
    assert_eq!(
        core.hot.engine.client.submissions.len(),
        1,
        "the close still in flight covers the breach: {:?}",
        core.hot.recent
    );
    // the close is gone (a reject, a cancel): the engine is judged afresh
    for order_client_id in core.hot.engine.registry.keys().collect::<Vec<_>>() {
        core.hot.engine.registry.get_mut(&order_client_id).expect("held").status =
            vike_model::OrderStatus::Canceled;
    }
    core.hot.engine.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        40.5,
        91_000,
    );
    core.drive_due_timers(92_000);
    assert_eq!(core.hot.engine.client.submissions.len(), 2, "…and sends the next close");
}

/// The other order of the same moment: the clock liquidates first, the closed bar that lands inside the
/// window adds nothing.
#[test]
fn the_clock_then_a_bar_do_not_both_liquidate_an_engine() {
    let mut core = clock_core(clock_config(Some(margin()), None, &[], false));
    set_position(&mut core.hot.engine, "sim", "BTCUSDT", 10.0, 100.0);
    core.hot.engine.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        40.5,
        25_000,
    );
    core.arm_boundary_timers(0);

    core.drive_due_timers(30_100);
    assert_eq!(core.hot.engine.client.submissions.len(), 1, "the clock liquidates");

    let (key, bar) = bar_4h(35_000, 40.0);
    core.hot.engine.now_ms = 35_000;
    drive_bar(&mut core, &key, &crate::BarHistory::from(vec![bar.clone()]));
    assert_eq!(
        core.hot.engine.client.submissions.len(),
        1,
        "the bar inside the window adds no second order"
    );
    let (key, bar) = bar_4h(61_000, 40.0);
    core.hot.engine.now_ms = 61_000;
    drive_bar(&mut core, &key, &crate::BarHistory::from(vec![bar.clone()]));
    assert_eq!(
        core.hot.engine.client.submissions.len(),
        1,
        "…after the window the close still in flight covers it"
    );
    for order_client_id in core.hot.engine.registry.keys().collect::<Vec<_>>() {
        core.hot.engine.registry.get_mut(&order_client_id).expect("held").status =
            vike_model::OrderStatus::Canceled;
    }
    core.hot.engine.now_ms = 62_000;
    drive_bar(&mut core, &key, &crate::BarHistory::from(vec![bar.clone()]));
    assert_eq!(core.hot.engine.client.submissions.len(), 2, "…and once it is gone it judges again");
}

// ---- third review: a margin call nets the closes already IN FLIGHT ---------------------------------------
//
// The margin call's only guard was the quiet window, armed after ITS OWN release. A close it did not send
// (a manual Flatten or MarketExit, a stuck pre-ack close) armed none, and a close of its own still unfilled
// after one interval was sent AGAIN. The gate nets in-flight reduce-only orders only against a flat book,
// and ig, fxcm, ibkr, ctrader and alpaca put no reduce-only flag on the wire (oanda says `positionFill:
// REDUCE_ONLY` since 2026-11-09), so a second full-size sell flips the position. The margin call now takes the remaining quantity of the engine's live reduce-only
// MARKET closes on that symbol and side from the close it is about to send.

/// A manual `Flatten`/`MarketExit` as the engine holds it: a reduce-only market sell of `qty` on sim/BTCUSDT.
fn manual_close(qty: f64) -> vike_model::OrderRequest {
    vike_model::OrderRequest {
        order_client_id: key("manual"),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty,
        order_type: vike_model::OrderType::Market,
        reduce_only: true,
        timestamp: 0,
        ..Default::default()
    }
}

/// ⚠ **A close in flight that this sweep did not send arms no quiet window, and must still stop a second
/// one.** Long 10 at 100 on a seed of 100, the market at 40 (a full breach), and an operator's flatten of the
/// whole 10 already out and unfilled: the clock sends NOTHING, now or at the sweeps after.
#[test]
fn a_manual_flatten_in_flight_stops_the_clock_sending_a_second_close() {
    let mut core = clock_core(clock_config(Some(margin()), None, &[], false));
    set_position(&mut core.hot.engine, "sim", "BTCUSDT", 10.0, 100.0);
    core.hot.engine.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        40.5,
        25_000,
    );
    core.hot.engine.submit_order(&manual_close(10.0), 0, &mut EventBusOutbox::default());
    assert_eq!(core.hot.engine.client.submissions.len(), 1, "PREMISE: the flatten is out");
    core.arm_boundary_timers(0);

    core.drive_due_timers(30_100);
    assert_eq!(core.hot.engine.client.submissions.len(), 1, "covered: {:?}", core.hot.recent);
    let liquidating = said_note(&core, NoteCoreRiskId::MarginCallLiquidating.word());
    assert!(liquidating.is_empty(), "{:?}", core.hot.recent);
    core.hot.engine.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        40.5,
        60_000,
    );
    core.drive_due_timers(61_000); // past any quiet window: the flatten is still the cover
    assert_eq!(core.hot.engine.client.submissions.len(), 1, "{:?}", core.hot.recent);
}

/// The PARTIAL remainder: an operator's close of 4 is out; the breach asks for all 10, so the clock sends the
/// other 6 and the two together never exceed the position.
#[test]
fn a_partial_close_in_flight_is_netted_from_the_margin_calls_close() {
    let mut core = clock_core(clock_config(Some(margin()), None, &[], false));
    set_position(&mut core.hot.engine, "sim", "BTCUSDT", 10.0, 100.0);
    core.hot.engine.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        40.5,
        25_000,
    );
    core.hot.engine.submit_order(&manual_close(4.0), 0, &mut EventBusOutbox::default());
    core.arm_boundary_timers(0);

    core.drive_due_timers(30_100);
    let sent: Vec<f64> = core.hot.engine.client.submissions.iter().map(|r| r.qty).collect();
    assert_eq!(sent.len(), 2, "the manual close and the remainder: {sent:?}");
    assert!((sent[1] - 6.0).abs() < 1e-9, "only the 6 still missing, sent {}", sent[1]);
}

/// A reduce-only take-profit that RESTS far from the market cannot fill now, so it is not cover: the market
/// close still goes out in full. (Green before the change too - the margin call counted nothing then; this
/// pins that the netting added for the manual flatten does not over-count what only rests.)
#[test]
fn a_resting_take_profit_does_not_stop_the_margin_calls_close() {
    let mut core = clock_core(clock_config(Some(margin()), None, &[], false));
    set_position(&mut core.hot.engine, "sim", "BTCUSDT", 10.0, 100.0);
    core.hot.engine.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        40.5,
        25_000,
    );
    let take_profit = vike_model::OrderRequest {
        order_client_id: key("tp"),
        order_type: vike_model::OrderType::Limit,
        price: Some(500.0),
        ..manual_close(10.0)
    };
    core.hot.engine.submit_order(&take_profit, 0, &mut EventBusOutbox::default());
    core.arm_boundary_timers(0);

    core.drive_due_timers(30_100);
    let sent: Vec<f64> = core.hot.engine.client.submissions.iter().map(|r| r.qty).collect();
    assert_eq!(sent.len(), 2, "the take-profit and the margin call's close: {sent:?}");
    assert!((sent[1] - 10.0).abs() < 1e-9, "the close in full, sent {}", sent[1]);
}

// ---- the adversarial review's findings on the clock (finding 1, 7 and 8) ----------------------------

/// ⚠ **A STALE MOUNTED ENGINE DOES NOT BLIND THE CLOCK'S LATCH** (finding 1). The mount's tick feed is
/// silent (a datahub restart, a deploy; a bar-close-only mount reads stale 60 s after each close and an
/// event-driven book always) while a fresh price-only leg is down: the latch prices the mounted engine as
/// the closed bars do (permissively) and trips on the real loss, where "stale makes the whole evaluation
/// unmeasurable" returned nothing for the node. The MARGIN CALL still skips the stale mounted engine (it
/// acts on orders, so it acts on fresh numbers only), and says so once. Mounted `sim` holds 10 at 100 with
/// its last quote (40) stamped at t=1, a loss of 600 priced permissively; price-only `bybit` holds 10 at 100
/// with a fresh quote at 99, a loss of 10 that is under the threshold ALONE (5% of the 200 base against 20%),
/// so only the mounted engine's loss can trip the latch: a latch that left the stale engine out of the curve
/// would stay Active here, as would one that called the evaluation unmeasurable.
#[test]
fn a_stale_mounted_engine_does_not_blind_the_clocks_latch_and_its_margin_call_skip_is_said_once() {
    let build = |mounted_position: f64| {
        let mut core = clock_core(clock_config(Some(margin()), Some(0.2), &["bybit"], true));
        set_position(&mut core.hot.engine, "sim", "BTCUSDT", mounted_position, 100.0);
        core.hot.engine.price_board.set_quote(
            vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
            40.0,
            40.5,
            1,
        );
        set_position(&mut core.hot.extra_engines[0].1, "bybit", "ETHUSDT", 10.0, 100.0);
        core.hot.extra_engines[0].1.price_board.set_quote(
            vike_model::InstrumentKey::new(vike_model::Venue::Bybit, "ETHUSDT"),
            99.0,
            99.5,
            69_000,
        );
        core.arm_boundary_timers(0);
        core
    };
    // CONTROL: with the mounted engine flat, the fresh leg alone trips nothing.
    let mut control = build(0.0);
    control.drive_due_timers(70_000);
    assert_eq!(
        control.hot.engine.trading_state,
        TradingState::Active,
        "PREMISE: 99 alone is not a trip"
    );

    let mut core = build(10.0);
    core.drive_due_timers(70_000);
    assert_eq!(
        core.hot.engine.trading_state,
        TradingState::Reducing,
        "the stale mounted engine's loss tripped the latch: {:?}",
        core.hot.recent
    );
    assert_eq!(core.hot.extra_engines[0].1.trading_state, TradingState::Reducing, "…account-wide");
    assert!(
        core.hot.engine.client.submissions.is_empty(),
        "the stale mounted engine is not liquidated"
    );
    assert!(core.hot.extra_engines[0].1.client.submissions.is_empty(), "the healthy leg neither");
    core.drive_due_timers(101_000);
    assert_eq!(mounted_skip_notes(&core), 1, "the skip is said once: {:?}", core.hot.recent);
}

/// **A holding margin-call WARNING is said once per EPISODE by the clock** (finding 8): the 64-line ring
/// is shared with fills and rejects, and a band that holds for an hour would otherwise put 120 lines of
/// the same warning into it. The closed-bar pass repeats per bar, as it always did. Long 20 at 100 on a
/// seed of 100, the market at 100 (inside the band, short of liquidation), ten clock intervals; then the
/// band is left (a healthy market) and re-entered: a new episode, a second line.
#[test]
fn a_holding_margin_warning_is_said_once_per_episode_by_the_clock_and_per_bar_as_ever() {
    let mut core = clock_core(clock_config(Some(margin()), None, &[], false));
    set_position(&mut core.hot.engine, "sim", "BTCUSDT", 20.0, 100.0);
    core.arm_boundary_timers(0);
    let warnings = |c: &CoreThread<RecordingClient<OrderSessions>>| {
        said_note(c, NoteCoreRiskId::MarginCallWarning.word()).len()
    };
    let mut now = 30_100;
    let mut sweep = |core: &mut CoreThread<RecordingClient<OrderSessions>>, px: f64| {
        core.hot.engine.price_board.set_quote(
            vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
            px,
            px + 0.5,
            now - 5_000,
        );
        core.drive_due_timers(now);
        now += 30_100;
    };
    for _ in 0..10 {
        sweep(&mut core, 100.0);
    }
    assert_eq!(
        warnings(&core),
        1,
        "ten sweeps of one holding band, one line: {:?}",
        core.hot.recent
    );
    sweep(&mut core, 150.0); // healthy: the episode ends
    assert_eq!(warnings(&core), 1);
    sweep(&mut core, 100.0); // the band again: a new episode
    assert_eq!(warnings(&core), 2, "{:?}", core.hot.recent);
    // the closed-bar pass is untouched: a line per bar
    core.sweep_margin_call(&margin(), 9_000_000);
    core.sweep_margin_call(&margin(), 9_060_000);
    assert_eq!(warnings(&core), 4, "per bar, as ever: {:?}", core.hot.recent);
}

/// A client whose `submit` panics: the stand-in for the `expect("journal append")` a margin call's
/// write-ahead record carries, which unwinds through the same sweep the same way.
#[derive(Default)]
struct PanicIf {
    panics: bool,
    submissions: Vec<vike_model::OrderRequest>,
}

impl vike_execution::ExecutionClient for PanicIf {
    type Sessions = OrderSessions;

    fn poll_events(&mut self) -> Option<vike_model::events::Event> {
        None
    }
    fn submit(
        &mut self,
        request: &vike_model::OrderRequest,
        _sessions: &std::sync::Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        assert!(!self.panics, "the venue client is down");
        self.submissions.push(request.clone());
        Ok(())
    }
    fn cancel(
        &mut self,
        _key: vike_model::orders::client_id::OrderIdKey,
        _sessions: &std::sync::Arc<OrderSessions>,
        _intent: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        Ok(())
    }
}

/// An engine on `venue`/`symbol` that is long 10 at 100 with its last quote (40) fresh at 25 000: a full breach
/// on a seed of 100. Its client panics on submit when `panics`.
fn breached_engine(venue: Venue, symbol: &str, panics: bool) -> Engine<PanicIf> {
    let mut e = engine_on(venue, symbol, PanicIf { panics, submissions: Vec::new() });
    e.account.positions.insert(
        (vike_model::InstrumentKey::new(venue, symbol), vike_model::events::PositionSide::Both),
        PositionEntry { size: 10.0, average_price: 100.0, ..Default::default() },
    );
    e.price_board.set_quote(vike_model::InstrumentKey::new(venue, symbol), 40.0, 40.5, 25_000);
    e
}

/// ⚠ **A PANIC IN THE CLOCK SWEEP LANDS IN THE SAFE STATE, and the clock keeps ticking** (finding 7). The
/// bar path runs under `handle`'s `catch_unwind`; the timer wheel did not, so a margin call that unwound
/// (a journal append that fails, a client that panics) killed the `th-core` thread with no `Halted` state
/// and no cancel sweep. Now the sweep call is guarded like a message is, and the timer re-arms.
#[test]
fn a_panic_in_the_clock_sweep_lands_in_the_safe_state_and_the_clock_keeps_ticking() {
    let engine = breached_engine(Venue::Sim, "BTCUSDT", true);
    let mut core = core_of(engine, Vec::new(), clock_config(Some(margin()), None, &[], false));
    core.arm_boundary_timers(0);

    core.drive_due_timers(30_100); // the breach releases a liquidation; the client panics
    assert_eq!(
        core.fault_words().as_deref(),
        Some("the venue client is down"),
        "the fault is the injected panic's own reason"
    );
    assert_eq!(
        core.hot.engine.trading_state,
        TradingState::Halted,
        "…and the core is in the safe state"
    );
    assert!(!core.cold.timers.is_empty(), "the clock re-armed itself");
    // The order registered before the client panicked is still in flight, so the next tick sends nothing:
    // the thread lives, the first fault stays and the clock goes on ticking.
    core.drive_due_timers(61_000);
    assert_eq!(core.fault_words().as_deref(), Some("the venue client is down"));
    assert!(!core.cold.timers.is_empty(), "…and it re-armed again");
}

/// ⚠ **AN ENGINE WHOSE CLIENT PANICS DOES NOT STOP THE MARGIN CALL OF THE ENGINES BELOW IT** (third review, 2).
/// The sweep walks the engines from the highest index down to 0, and one `catch_unwind` around the whole
/// sweep meant a panic at engine k ended it there for ever: engine 0 (the primary) never got a margin call
/// while engine k kept panicking. Each engine's margin call is now its own stage. Both engines are in a full
/// breach; engine 1's client panics, engine 0's does not: engine 0's close still goes out (a halted core lets a
/// covered reduce through), the fault is engine 1's, said once.
#[test]
fn a_panicking_engine_does_not_stop_the_margin_call_of_the_engines_below_it() {
    let mut core = core_of(
        breached_engine(Venue::Sim, "BTCUSDT", false),
        vec![(100.0, breached_engine(Venue::Bybit, "ETHUSDT", true))],
        clock_config(Some(margin()), None, &[], false),
    );
    core.arm_boundary_timers(0);

    core.drive_due_timers(30_100);
    assert_eq!(
        core.hot.engine.client.submissions.len(),
        1,
        "engine 0 was still swept: {:?}",
        core.hot.recent
    );
    assert_eq!(core.fault_words().as_deref(), Some("the venue client is down"), "engine 1's fault");
    assert_eq!(core.hot.engine.trading_state, TradingState::Halted, "the safe state");
    core.drive_due_timers(61_000);
    assert_eq!(core.cold.risk_clock_faulted.len(), 1, "one fault per stage, not one per sweep");
    assert!(!core.cold.timers.is_empty());
}

/// A client whose UNCLASSIFIED cancel (the GTD sweep's, `OrderCancelIntent::Unspecified`) panics, counted before
/// it does; every other cancel is recorded and answered by nothing, so the order stays live.
#[derive(Default)]
struct PanicsOnExpiryCancel {
    expiry_cancels: usize,
    cancels: Vec<(String, vike_model::OrderCancelIntent)>,
}

impl vike_execution::ExecutionClient for PanicsOnExpiryCancel {
    type Sessions = OrderSessions;

    fn submit(
        &mut self,
        _request: &vike_model::OrderRequest,
        _sessions: &std::sync::Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        Ok(())
    }
    fn cancel(
        &mut self,
        key: vike_model::orders::client_id::OrderIdKey,
        sessions: &std::sync::Arc<OrderSessions>,
        intent: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        if intent == vike_model::OrderCancelIntent::Unspecified {
            self.expiry_cancels += 1;
            panic!("the venue client is down");
        }
        self.cancels.push((sessions.render(key).to_string(), intent));
        Ok(())
    }
}

/// ⚠ **A PANIC BETWEEN BATCHES LANDS IN THE SAFE STATE, AND THE BOOK IS PULLED ONCE** (the dead-core defect). The
/// GTD sweep runs at the drain-loop boundary, outside `handle`'s guard, so a client that panicked on an expiry's
/// cancel unwound the `th-core` thread: nothing halted, nothing cancelled, the snapshot frozen healthy. Now each
/// timer arm runs under `run_guarded`: the core halts and pulls every working order (`RiskOff`) once, the sweep
/// keeps its cadence, and a second expiry that panics again only re-asserts the halt. The first fault stays.
#[test]
fn a_panic_in_a_boundary_sweep_halts_the_core_and_pulls_the_book_once() {
    let mut core = core_of(
        sim_engine_with(PanicsOnExpiryCancel::default()),
        Vec::new(),
        CoreConfig { gtd_sweep: Some(std::time::Duration::from_millis(100)), ..Default::default() },
    );
    let gtd = |id: &str, expiry: i64| vike_model::OrderRequest {
        time_in_force: vike_model::TimeInForce::Gtd,
        gtd_expiry: Some(expiry),
        ..stuck_request(id)
    };
    for request in [gtd("g1", 1_000), gtd("g2", 3_000), stuck_request("r1")] {
        core.hot.engine.submit_order(&request, 0, &mut EventBusOutbox::default());
    }
    core.arm_boundary_timers(0);

    core.drive_due_timers(2_000); // g1 expired: its cancel panics
    assert_eq!(core.hot.engine.client.expiry_cancels, 1, "PREMISE: the sweep reached the client");
    assert_eq!(core.fault_words().as_deref(), Some("the venue client is down"));
    assert_eq!(core.hot.engine.trading_state, TradingState::Halted, "the safe state");
    assert_eq!(core.cold.node_floor, TradingState::Halted);
    let mut pulled: Vec<&str> =
        core.hot.engine.client.cancels.iter().map(|(id, _)| id.as_str()).collect();
    pulled.sort_unstable();
    assert_eq!(pulled, ["g1", "g2", "r1"], "every working order is pulled");
    assert!(
        core.hot
            .engine
            .client
            .cancels
            .iter()
            .all(|(_, i)| *i == vike_model::OrderCancelIntent::RiskOff),
        "as a risk-off cancel"
    );
    assert!(!core.cold.timers.is_empty(), "the sweep kept its cadence");

    core.drive_due_timers(4_000); // g2 expired: its cancel panics again
    assert_eq!(core.hot.engine.client.expiry_cancels, 2, "PREMISE: the second expiry panicked too");
    assert_eq!(core.hot.engine.client.cancels.len(), 3, "the book is pulled once, not per panic");
    assert_eq!(
        core.fault_words().as_deref(),
        Some("the venue client is down"),
        "the first fault stays"
    );
    assert_eq!(core.hot.engine.trading_state, TradingState::Halted);
    assert!(!core.cold.timers.is_empty());
}

/// ⚠ **A PANIC SAYING A HELD STEP'S LINE LEAVES EVERY OTHER SWEEP RUNNING** (the 12-14 regression). The
/// [`TimerKind::StepAwaiting`] arm said `STRATEGY WAITING` outside `run_guarded`, so a panic there unwound out of
/// `drive_due_timers` and dropped every kind still popped in that advance, never re-armed: the stuck-order and expiry
/// sweeps and the risk clock (margin call, drawdown latch) off for the core's life. Now it is guarded like its
/// siblings: the fault is the panic's own, the core is in the safe state, and each sweep due at that instant ran
/// and keeps its cadence.
#[test]
fn a_panic_saying_a_held_steps_line_faults_the_core_and_every_other_sweep_keeps_running() {
    let mut core = core_with(CoreConfig {
        submit_ack_timeout: Some(std::time::Duration::from_secs(60)),
        gtd_sweep: Some(std::time::Duration::from_secs(30)),
        ..clock_config(Some(margin()), Some(0.5), &[], false)
    });
    core.arm_boundary_timers(0);
    // a hold on a slot past every mount: its line names the slot's mount id, an index past the end, and panics
    core.cold.held_steps.push((99, crate::runtime::cold::moment::HeldStep::unsaid(0, 0)));
    core.cold.timers.with(&mut core.rare, |t| t.insert(30_000, TimerKind::StepAwaiting));
    let sweeps = [TimerKind::StuckSweep, TimerKind::GtdSweep, TimerKind::RiskClockSweep];

    core.drive_due_timers(30_100); // the three sweeps and the held step's line fall due together
    let fault = core.fault_words().expect("the panic faults the core");
    assert!(fault.contains("index out of bounds"), "the fault is the panic's own reason: {fault}");
    assert_eq!(core.hot.engine.trading_state, TradingState::Halted, "the safe state");
    assert_eq!(core.cold.node_floor, TradingState::Halted);
    for kind in sweeps {
        assert_eq!(core.cold.periodic_due_ms[kind as usize], 60_000, "{kind:?} ran and re-armed");
    }

    core.drive_due_timers(60_100);
    for kind in sweeps {
        assert_eq!(core.cold.periodic_due_ms[kind as usize], 90_000, "{kind:?} keeps its cadence");
    }
    assert_eq!(core.fault_words(), Some(fault), "the first fault stays");
}
