//! POSITION WITHOUT STOP (`super::cold::reconcile_stops`), driven through the real pass: a synchronous
//! `CoreThread` is handed `Command::ReconcileReports`' payload through `reconcile_reports`, and the
//! assertions read the recent-events ring's notes (what the operator sees, by catalog id and typed
//! figures: `NoteCoreRecon`'s `StopCover*`) and, where the level matters, the log's words.
//!
//! Every test here pairs a fire with the thing that must NOT fire (or the clear that must follow),
//! so a mutation of the production rule reddens the one test that owns it:
//! - cover sources: the report row, the registry (whole and part filled), an armed conditional
//!   (stop and trailing), a held bracket exit, and what is NOT cover (a take-profit, another
//!   account's or another venue's stop);
//! - the size rule: partial cover, the tolerance (absolute and relative), dust, how a size prints;
//! - the edges: named on the second bare pass, one aggregated line, cleared (at WARN), restated on
//!   the summary clock, never repeated;
//! - the exclusions: a venue that cannot rest a stop (said once, in its own words), a stopped
//!   account's tombstone, a flat row, an empty report that does not repeat.
//!
//! The venue under test is one whose row has reduce-only and a stop kind (`vike_venues::capabilities_for`); the
//! `sim` venue of the other white-box suites has no caps row and would read as one that cannot rest a
//! stop. A position is NAMED on its second consecutive bare pass, so most tests run `named`.

use super::*;
use tracing_test::traced_test;
use vike_execution::testing::RecordingClient;
use vike_model::Venue;
use vike_model::events::PositionSide;
use vike_model::{
    OrderRecord, OrderRequest, OrderStatus, OrderStatusReport, OrderType, PositionStatusReport,
};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

use crate::runtime::test_support::{core_of, said_note, said_recon, said_times};
use crate::runtime::{
    NoteCoreRecon, NoteCoreReconBare, NoteCoreReconGap, NoteCoreReconHeld, NoteCoreReconId,
};
use vike_errors::{List, TrimmedFloat};
use vike_execution::recon::HELD_SUMMARY_INTERVAL_MS;
use vike_execution::testing::engine_on;
use vike_marketdata::Symbol;
use vike_model::accounts::account_keys::AccountRef;

type Core = CoreThread<RecordingClient<OrderSessions>>;

const SYMBOL: &str = "BTCUSDT";
const VENUE: Venue = Venue::Binance;
const ALT_KEY: &str = "binance#ALT";
/// The notes that RAISE a position without a stop (every line that opened `POSITION WITHOUT STOP:`).
const RAISED: [NoteCoreReconId; 3] = [
    NoteCoreReconId::StopCoverMissing,
    NoteCoreReconId::StopCoverMissingNoRest,
    NoteCoreReconId::StopCoverBracketStopDied,
];
/// The hourly restatements.
const STILL: [NoteCoreReconId; 2] =
    [NoteCoreReconId::StopCoverStill, NoteCoreReconId::StopCoverStillNoRest];
/// The clears.
const CLEARED: [NoteCoreReconId; 3] = [
    NoteCoreReconId::StopCoverClearedOne,
    NoteCoreReconId::StopCoverCleared,
    NoteCoreReconId::StopCoverClearedMore,
];
/// What the log's WARN line of a raise and of a clear opens with (the log keeps the words).
const RAISED_LOG: &str = "POSITION WITHOUT STOP:";
const CLEARED_LOG: &str = "POSITION WITHOUT STOP cleared:";
/// The venue-independent sentence every raising line carries.
const REPORT_MAY_MISS: &str = "The order report of this venue may not list resting stops \
     (known: bybit); check the venue before placing another stop.";

fn core_on(venue: Venue) -> Core {
    core_of(
        engine_on(venue, SYMBOL, RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        CoreConfig::default(),
    )
}

/// Two accounts of the test venue: the default (engine 0) and `ALT_KEY` (engine 1).
fn two_accounts() -> Core {
    let mut alt = engine_on(VENUE, SYMBOL, RecordingClient::<OrderSessions>::default());
    alt.route_key = vike_execution::testing::account_key(ALT_KEY);
    core_of(
        engine_on(VENUE, SYMBOL, RecordingClient::<OrderSessions>::default()),
        vec![(500.0, alt)],
        CoreConfig::default(),
    )
}

fn position(venue: &str, symbol: &str, side: PositionSide, qty: f64) -> PositionStatusReport {
    PositionStatusReport {
        venue: vike_model::Venue::from_word(venue).expect("a roster venue"),
        symbol: symbol.into(),
        position_side: side,
        qty,
        average_price: 100.0,
        timestamp: 1,
        margin_mode: Default::default(),
        isolated_margin: None,
        delta: None,
        collateral_rate: None,
    }
}

/// Give the engine at `index` a LOCAL position in `symbol` (what its own book holds, apart from what the
/// venue reports). A held bracket exit counts as cover only against one it would close.
fn set_local(c: &mut Core, index: usize, symbol: &str, side: PositionSide, size: f64) {
    let venue = c.engine(index).venue;
    c.engine_mut(index).account.positions.insert(
        (vike_model::InstrumentKey::new(venue, symbol), side),
        vike_execution::PositionEntry { size, average_price: 100.0, ..Default::default() },
    );
}

/// A one-way position of `qty` (signed) on the test venue and symbol.
fn held(qty: f64) -> PositionStatusReport {
    position(VENUE.word(), SYMBOL, PositionSide::Both, qty)
}

/// A live, resting order row of `order_type` on the venue's report, for any symbol.
fn row_on(
    symbol: &str,
    order_client_id: &str,
    side: i32,
    qty: f64,
    order_type: OrderType,
) -> OrderStatusReport {
    OrderStatusReport {
        venue: VENUE,
        symbol: symbol.into(),
        venue_order_id: format!("v-{order_client_id}").into(),
        order_client_id: Some(key(order_client_id)),
        side,
        order_type,
        qty,
        filled_qty: 0.0,
        average_price: 0.0,
        status: OrderStatus::Accepted,
        timestamp: 1,
        price: None,
        trigger_price: None,
        trail: None,
        trail_percent: None,
    }
}

fn row(order_client_id: &str, side: i32, qty: f64, order_type: OrderType) -> OrderStatusReport {
    row_on(SYMBOL, order_client_id, side, qty, order_type)
}

/// The protective SELL stop of a long position.
fn sell_stop(order_client_id: &str, qty: f64) -> OrderStatusReport {
    row(order_client_id, -1, qty, OrderType::Stop)
}

/// A request for the registry or the held map: a stop (the callers change the kind they test).
fn request(order_client_id: &str, venue: &str, side: i32, qty: f64) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::from_word(venue).expect("a venue word"),
        symbol: SYMBOL.into(),
        side,
        qty,
        order_type: OrderType::Stop,
        trigger_price: Some(90.0),
        ..Default::default()
    }
}

/// `req` in the engine's registry under its own order client id, at `status` — the core's own book, apart from
/// the report — handed back for the field a test sets beside the status.
fn in_registry(c: &mut Core, req: OrderRequest, status: OrderStatus) -> &mut OrderRecord {
    let order_client_id = req.order_client_id;
    let mut mo = OrderRecord::new(req);
    mo.status = status;
    c.hot.engine.registry.insert(order_client_id, mo);
    c.hot.engine.registry.get_mut(&order_client_id).expect("just inserted")
}

/// One pass for `venue`'s account `route_key` (`None`: its sole account), a minute after the last,
/// under `quarantine` so nothing folds and the engine's own books stay as the test set them.
fn run_for(
    c: &mut Core,
    venue: &str,
    route_key: Option<&str>,
    orders: Vec<OrderStatusReport>,
    positions: Vec<PositionStatusReport>,
) {
    c.hot.engine.now_ms += 60_000;
    c.reconcile_reports(ReconcileReports {
        venue: vike_model::Venue::from_word(venue).expect("a roster venue"),
        since: 0,
        orders,
        fills: Vec::new(),
        positions,
        policy: vike_execution::recon::ReconcilePolicy {
            default: vike_execution::recon::ReconcileMode::Quarantine,
            ..Default::default()
        },
        balance: None,
        generate_missing_orders: false,
        reconcile_balance: false,
        balance_tol: vike_execution::recon::ReconcileBalanceTolerance::default(),
        route_key: route_key.map(vike_execution::testing::account_key),
        admitted_symbols: None,
        lists_trigger_orders: false,
        fetch_started_ms: None,
        balance_read_ms: None,
        balance_failed: false,
    });
}

fn run(c: &mut Core, orders: Vec<OrderStatusReport>, positions: Vec<PositionStatusReport>) {
    run_for(c, VENUE.word(), None, orders, positions);
}

/// The same reports on two consecutive passes: the second is the one that NAMES a bare position.
fn named(c: &mut Core, orders: Vec<OrderStatusReport>, positions: Vec<PositionStatusReport>) {
    run(c, orders.clone(), positions.clone());
    run(c, orders, positions);
}

fn raised(c: &Core) -> usize {
    said_recon(c, &RAISED).len()
}

fn still(c: &Core) -> usize {
    said_recon(c, &STILL).len()
}

fn cleared(c: &Core) -> usize {
    said_recon(c, &CLEARED).len()
}

/// How many times the ring says `note` exactly.
fn says(c: &Core, note: &NoteCoreRecon) -> usize {
    said_times(c, note.error_code())
}

/// The default account of the test venue.
fn default_account() -> AccountRef {
    AccountRef::sole_account_of(VENUE)
}

/// A position of `size` on `symbol` held `held`, no stop covering any of it.
fn bare_gap(symbol: &str, held: NoteCoreReconHeld, size: f64) -> NoteCoreReconGap {
    NoteCoreReconGap::Bare { symbol: Symbol::new(symbol), held, size: TrimmedFloat(size) }
}

/// A long of `size` on [`SYMBOL`] of which a stop covers `covered`, `size - covered` left.
fn partly(size: f64, covered: f64) -> NoteCoreReconGap {
    NoteCoreReconGap::Partly {
        symbol: Symbol::new(SYMBOL),
        held: NoteCoreReconHeld::Long,
        size: TrimmedFloat(size),
        covered: TrimmedFloat(covered),
        left: TrimmedFloat(size - covered),
    }
}

/// The raise of the test venue's account `account`, whose book is `book`, naming `bare` (first on `symbol`).
fn missing(
    account: AccountRef,
    book: &str,
    bare: NoteCoreReconBare,
    symbol: &str,
) -> NoteCoreRecon {
    let (venue, book, symbol) = (VENUE, book.to_string(), Symbol::new(symbol));
    NoteCoreRecon::StopCoverMissing { account, venue, bare, book, symbol }
}

/// The raise of the default account naming one position, `gap`.
fn missing_one(gap: NoteCoreReconGap) -> NoteCoreRecon {
    missing(default_account(), "binance/DEFAULT", NoteCoreReconBare::One { a: gap }, SYMBOL)
}

/// FIRE, in the operator's words, ONCE, and never again while it stays true: the first bare pass says
/// nothing (it may be an excursion), the second names the account, venue, symbol, direction and size,
/// carries the venue-independent warning about the order report, and puts the account and symbol in
/// the suggested command; the same line reaches the log at WARN. Two more passes add nothing.
#[traced_test]
#[test]
fn a_position_with_no_stop_is_named_once_and_never_repeated() {
    let mut c = core_on(VENUE);
    run(&mut c, Vec::new(), vec![held(0.5)]);
    assert_eq!(raised(&c), 0, "one bare pass is not yet a position: {:?}", c.hot.recent);
    for _ in 0..3 {
        run(&mut c, Vec::new(), vec![held(0.5)]);
    }

    assert_eq!(raised(&c), 1, "{:?}", c.hot.recent);
    let want = missing_one(bare_gap(SYMBOL, NoteCoreReconHeld::Long, 0.5));
    assert_eq!(says(&c, &want), 1, "{:?}", c.hot.recent);
    let words = NoteCoreReconId::StopCoverMissing.template();
    assert!(words.contains(REPORT_MAY_MISS), "{words}");
    assert!(
        want.to_string().contains("vike-trader trade position flatten binance/DEFAULT BTCUSDT"),
        "{want}"
    );
    assert!(!words.contains("cannot rest"), "{words}");
    assert!(!words.to_lowercase().contains("okx"), "okx lists its algo stops: {words}");
    assert_eq!(cleared(&c), 0);
    logs_assert(|log: &[&str]| match log.iter().filter(|l| l.contains(RAISED_LOG)).count() {
        1 => Ok(()),
        n => Err(format!("one WARN for the position over four passes, got {n}")),
    });
}

/// EXCURSION: a position that opens and is flat again inside one interval is never named: a bare
/// position must persist for two consecutive passes (the maker files place no stops).
#[test]
fn an_excursion_that_does_not_persist_two_passes_is_never_named() {
    let mut c = core_on(VENUE);
    for _ in 0..3 {
        run(&mut c, Vec::new(), vec![held(0.5)]);
        run(&mut c, Vec::new(), vec![held(0.0)]);
    }
    assert_eq!((raised(&c), cleared(&c)), (0, 0), "{:?}", c.hot.recent);

    named(&mut c, Vec::new(), vec![held(0.5)]);
    assert_eq!(raised(&c), 1, "two in a row is a position: {:?}", c.hot.recent);
}

/// CLEAR, then the edge re-arms: a stop the report lists ends it with one line, a pass that keeps
/// the stop says nothing, and losing the stop later is a new fire (after its own two passes).
#[test]
fn a_listed_stop_clears_it_and_losing_the_stop_names_it_again() {
    let mut c = core_on(VENUE);
    named(&mut c, Vec::new(), vec![held(0.5)]);
    assert_eq!((raised(&c), cleared(&c)), (1, 0));

    run(&mut c, vec![sell_stop("s1", 0.5)], vec![held(0.5)]);
    assert_eq!((raised(&c), cleared(&c)), (1, 1), "the stop appeared: one clear");

    run(&mut c, vec![sell_stop("s1", 0.5)], vec![held(0.5)]);
    assert_eq!((raised(&c), cleared(&c)), (1, 1), "still covered: silent");

    named(&mut c, Vec::new(), vec![held(0.5)]);
    assert_eq!((raised(&c), cleared(&c)), (2, 1), "the stop is gone: a new edge");
}

/// The clear is a WARN too: the shipped units log at `warn`, and a clear at INFO is invisible there.
#[traced_test]
#[test]
fn the_clear_is_logged_at_warn() {
    let mut c = core_on(VENUE);
    named(&mut c, Vec::new(), vec![held(0.5)]);
    run(&mut c, vec![sell_stop("s1", 0.5)], vec![held(0.5)]);
    assert_eq!(cleared(&c), 1);
    logs_assert(|log: &[&str]| {
        match log.iter().any(|l| l.contains(CLEARED_LOG) && l.contains("WARN")) {
            true => Ok(()),
            false => Err(format!("no WARN line carries the clear: {log:?}")),
        }
    });
}

/// STILL: a position that stays bare is restated once an hour on `reconcile_held`'s summary clock, not
/// per pass, and not before the hour is up.
#[test]
fn a_position_that_stays_bare_is_restated_once_an_hour() {
    let mut c = core_on(VENUE);
    named(&mut c, Vec::new(), vec![held(0.5)]);
    run(&mut c, Vec::new(), vec![held(0.5)]);
    assert_eq!(still(&c), 0, "not due yet");

    c.hot.engine.now_ms += HELD_SUMMARY_INTERVAL_MS;
    run(&mut c, Vec::new(), vec![held(0.5)]);
    assert_eq!(still(&c), 1, "{:?}", c.hot.recent);
    let NoteCoreRecon::StopCoverMissing { account, venue, bare: named, book, symbol } =
        missing_one(bare_gap(SYMBOL, NoteCoreReconHeld::Long, 0.5))
    else {
        unreachable!("a raise")
    };
    let want = NoteCoreRecon::StopCoverStill { account, venue, bare: named, book, symbol };
    assert_eq!(says(&c, &want), 1, "{:?}", c.hot.recent);
    let words = NoteCoreReconId::StopCoverStill.template();
    assert!(words.contains(REPORT_MAY_MISS), "{words}");

    run(&mut c, Vec::new(), vec![held(0.5)]);
    assert_eq!(still(&c), 1, "the clock restarted at the restatement");
    c.hot.engine.now_ms += HELD_SUMMARY_INTERVAL_MS;
    run(&mut c, Vec::new(), vec![held(0.5)]);
    assert_eq!((still(&c), raised(&c)), (2, 1), "{:?}", c.hot.recent);
}

/// ONE LINE per account per pass: five bare positions are one raise line naming the first three and
/// counting the rest, and one clear line when they are covered together.
#[test]
fn one_line_per_account_names_the_first_three_and_counts_the_rest() {
    let symbols = ["AAAUSDT", "BBBUSDT", "CCCUSDT", "DDDUSDT", "EEEUSDT"];
    let bare: Vec<_> =
        symbols.iter().map(|s| position(VENUE.word(), s, PositionSide::Both, 1.0)).collect();
    let mut c = core_on(VENUE);
    named(&mut c, Vec::new(), bare.clone());

    assert_eq!(raised(&c), 1, "{:?}", c.hot.recent);
    let long_one = |symbol| bare_gap(symbol, NoteCoreReconHeld::Long, 1.0);
    let (a, b, c3) = (long_one("AAAUSDT"), long_one("BBBUSDT"), long_one("CCCUSDT"));
    // only three are named: the note carries the first three and counts the rest
    let named = NoteCoreReconBare::More { count: 5, a, b, c: c3, more: 2 };
    let want = missing(default_account(), "binance/DEFAULT", named, "AAAUSDT");
    assert_eq!(says(&c, &want), 1, "{:?}", c.hot.recent);

    let stops = symbols.iter().map(|s| row_on(s, &format!("s-{s}"), -1, 1.0, OrderType::Stop));
    run(&mut c, stops.collect(), bare);
    assert_eq!(cleared(&c), 1, "{:?}", c.hot.recent);
    let want = NoteCoreRecon::StopCoverClearedMore {
        account: default_account(),
        venue: VENUE,
        count: 5,
        symbols: List::texts(["AAAUSDT", "BBBUSDT", "CCCUSDT"]),
        more: 2,
    };
    assert_eq!(says(&c, &want), 1, "{:?}", c.hot.recent);
}

/// An EMPTY position report is also what a venue sends for a closed position, but one alone must not
/// clear what was said (a transient empty report would flap): the second in a row does, and a report
/// with rows in between starts the count again.
#[test]
fn an_empty_report_clears_only_when_it_repeats() {
    let mut quiet = core_on(VENUE);
    run(&mut quiet, Vec::new(), Vec::new());
    assert_eq!((raised(&quiet), cleared(&quiet)), (0, 0));

    let mut c = core_on(VENUE);
    named(&mut c, Vec::new(), vec![held(0.5)]);
    run(&mut c, Vec::new(), Vec::new());
    assert_eq!(cleared(&c), 0, "one empty report judges nothing: {:?}", c.hot.recent);
    run(&mut c, Vec::new(), vec![held(0.5)]);
    run(&mut c, Vec::new(), Vec::new());
    assert_eq!((raised(&c), cleared(&c)), (1, 0), "the rows in between reset the count");
    run(&mut c, Vec::new(), Vec::new());
    assert_eq!((raised(&c), cleared(&c)), (1, 1), "two empty reports in a row read as flat");
}

/// ...and a bare position that has been seen once survives ONE empty report between two bare passes:
/// the third pass is its second consecutive bare one (the empty report judged nothing), so it is named.
#[test]
fn a_bare_position_survives_one_empty_report_between_two_bare_passes() {
    let mut c = core_on(VENUE);
    run(&mut c, Vec::new(), vec![held(0.5)]);
    run(&mut c, Vec::new(), Vec::new());
    assert_eq!(raised(&c), 0, "{:?}", c.hot.recent);
    run(&mut c, Vec::new(), vec![held(0.5)]);
    assert_eq!(raised(&c), 1, "named on its second bare pass: {:?}", c.hot.recent);
}

/// PARTIAL cover: a stop smaller than the position is named, with what is left; a second stop that
/// completes the sum clears it. A size prints plainly: `0.3 - 0.2` is `0.1`, not `0.09999999999999998`.
#[test]
fn a_smaller_stop_is_partial_cover_and_names_what_is_left() {
    let mut c = core_on(VENUE);
    named(&mut c, vec![sell_stop("s1", 0.2)], vec![held(0.3)]);

    assert_eq!(raised(&c), 1, "{:?}", c.hot.recent);
    let want = missing_one(partly(0.3, 0.2));
    assert_eq!(says(&c, &want), 1, "{:?}", c.hot.recent);
    let words = want.to_string();
    assert!(words.contains("BTCUSDT long 0.3 (a stop covers 0.2, 0.1 has none)"), "{words}");
    assert!(!words.contains("0.0999"), "{words}");

    run(&mut c, vec![sell_stop("s1", 0.2), sell_stop("s2", 0.1)], vec![held(0.3)]);
    assert_eq!(cleared(&c), 1, "the two stops sum to the position");
}

/// A TAKE-PROFIT is not cover: a stop of 0.5 beside a take-profit of 1.0 on a long of 1.0 is partial
/// cover, with 0.5 left.
#[test]
fn a_take_profit_beside_a_stop_is_partial_cover() {
    let mut c = core_on(VENUE);
    let take_profit = row("t1", -1, 1.0, OrderType::TakeProfit);
    named(&mut c, vec![sell_stop("s1", 0.5), take_profit], vec![held(1.0)]);

    assert_eq!(raised(&c), 1, "{:?}", c.hot.recent);
    assert_eq!(says(&c, &missing_one(partly(1.0, 0.5))), 1, "{:?}", c.hot.recent);
}

/// TOLERANCE: sizes are compared with the tolerance `Engine::local_view` hands `diff`
/// (absolute) plus a relative part, never with float equality. A stop short of the position by float
/// noise covers it, at 0.3 and at a hundred million; one short by a real amount does not.
#[test]
fn sizes_are_compared_with_the_local_views_tolerance_not_float_equality() {
    let mut c = core_on(VENUE);

    // 0.1 + 0.2 is 0.30000000000000004: one ulp above the 0.3 of the stop.
    let (size, stop) = (0.1 + 0.2, 0.3);
    assert!(size > stop, "PREMISE: exact equality would read this stop as short");
    named(&mut c, vec![sell_stop("s1", stop)], vec![held(size)]);
    assert_eq!(raised(&c), 0, "{:?}", c.hot.recent);

    // seven ulps at this size: beyond the absolute part, inside the relative one
    let big = 100_000_000.0;
    let big_stop = row_on("BIGUSDT", "s2", -1, big - 1e-7, OrderType::Stop);
    named(&mut c, vec![big_stop], vec![position(VENUE.word(), "BIGUSDT", PositionSide::Both, big)]);
    assert_eq!(raised(&c), 0, "{:?}", c.hot.recent);

    named(&mut c, vec![sell_stop("s3", 1.0 - 1e-6)], vec![held(1.0)]);
    assert_eq!(raised(&c), 1, "a stop short by a millionth is partial cover: {:?}", c.hot.recent);
}

/// A VENUE THAT CANNOT REST A STOP (no reduce-only flag, or no trigger kind in its caps) is named
/// once, in words that say so, never at every pass and never restated on the summary clock (its
/// position cannot carry a resting stop, so an hourly line would say nothing new); it carries the
/// venue-independent warning too. (Deribit was the roster's one venue with the reduce-only flag and NO
/// trigger kind until its native stops landed, so the "no trigger kind" half of the rule has no roster
/// exemplar now; the rows below declare no reduce-only flag, and the `can_rest` test is the same
/// expression either way.)
#[test]
fn a_venue_that_cannot_rest_a_stop_is_named_once_in_its_own_words() {
    // fxcm is here for its HEDGING account, which rests a trade-bound stop its row does not claim.
    for venue in [Venue::Oanda, Venue::Ig, Venue::Polymarket, Venue::Fxcm] {
        let mut c = core_on(venue);
        let positions = vec![position(venue.word(), SYMBOL, PositionSide::Both, 2.0)];
        for _ in 0..4 {
            run_for(&mut c, venue.word(), None, Vec::new(), positions.clone());
        }
        c.hot.engine.now_ms += HELD_SUMMARY_INTERVAL_MS;
        run_for(&mut c, venue.word(), None, Vec::new(), positions.clone());
        assert_eq!(still(&c), 0, "{venue}: never restated: {:?}", c.hot.recent);
        assert_eq!(raised(&c), 1, "{venue}: {:?}", c.hot.recent);
        let no_rest = said_note(&c, NoteCoreReconId::StopCoverMissingNoRest.word());
        assert_eq!(no_rest.len(), 1, "{venue}: {:?}", c.hot.recent);
        let words = NoteCoreReconId::StopCoverMissingNoRest.template();
        assert!(words.contains("capability row declares no reduce-only stop"), "{venue}: {words}");
        // The claim stays inside what the row says: it never says the venue CANNOT rest a stop.
        assert!(!words.contains("cannot rest"), "{venue}: {words}");
        assert!(words.contains(REPORT_MAY_MISS), "{venue}: {words}");
        assert!(!words.contains("place a reduce-only stop"), "{venue}: {words}");
    }
}

/// ...and what the core itself holds still covers a position there: an armed stop is cover on a venue
/// that cannot rest one, so the position is not named.
#[test]
fn an_armed_stop_covers_a_position_on_a_venue_that_cannot_rest_one() {
    let mut c = core_on(Venue::Oanda);
    let a1 = vike_order_sessions::test_support::key("a1");
    assert!(c.cold.emulated.with(&mut c.rare, |e| {
        e.order_emulation_arms
            .entry(vike_model::InstrumentKey::new(Venue::Oanda, SYMBOL))
            .or_default()
            .add_stop(a1, -1, 2.0, 90.0, None)
    }));
    let positions = vec![position("oanda", SYMBOL, PositionSide::Both, 2.0)];
    for _ in 0..2 {
        run_for(&mut c, "oanda", None, Vec::new(), positions.clone());
    }
    assert_eq!(raised(&c), 0, "{:?}", c.hot.recent);
}

/// DUST: a position below the instrument's lot step could not be closed, so it is not named; one
/// above it is. The lot read is the symbol's OWN: a position on another symbol is not judged on the
/// mount's lot.
#[test]
fn dust_below_the_lot_step_is_never_named() {
    let mut c = core_on(VENUE);
    c.engine_mut(0).gate.limits.lot_size = Some(0.001);

    named(&mut c, Vec::new(), vec![held(0.0004)]);
    assert_eq!(raised(&c), 0, "dust: {:?}", c.hot.recent);

    named(&mut c, Vec::new(), vec![held(0.002)]);
    assert_eq!(raised(&c), 1, "two lots are a position: {:?}", c.hot.recent);

    let eth = position(VENUE.word(), "ETHUSDT", PositionSide::Both, 0.0004);
    named(&mut c, Vec::new(), vec![held(0.002), eth]);
    assert_eq!(raised(&c), 2, "the mount's lot is not lent to ETHUSDT: {:?}", c.hot.recent);
}

/// A flat row (zero, noise under the tolerance, or NaN) is nothing to protect.
#[test]
fn a_flat_row_is_never_named() {
    let mut c = core_on(VENUE);
    for qty in [0.0, 1e-12, f64::NAN] {
        named(&mut c, Vec::new(), vec![held(qty)]);
    }
    assert_eq!(raised(&c), 0, "{:?}", c.hot.recent);
}

/// TOMBSTONE: a stopped account's engine is never named, though a pass reaches it; the same pass on
/// a running engine is. (The account stop also forgets what was said of it, below.)
#[test]
fn a_stopped_accounts_tombstone_is_never_named() {
    let mut live = core_on(VENUE);
    named(&mut live, Vec::new(), vec![held(0.5)]);
    assert_eq!(raised(&live), 1, "PREMISE: the same passes name a running engine");

    let mut tombstone = core_on(VENUE);
    tombstone.cold.retired_engines.with(&mut tombstone.rare, |r| r.push(0));
    named(&mut tombstone, Vec::new(), vec![held(0.5)]);
    assert_eq!(raised(&tombstone), 0, "{:?}", tombstone.hot.recent);
}

/// What the edge remembers is per ACCOUNT, an account stop forgets its own and no other's, and an
/// account that is not the default is told its own book in the suggested command.
#[test]
fn the_edge_is_per_account_and_an_account_stop_forgets_its_own() {
    let mut c = two_accounts();
    for _ in 0..3 {
        run_for(&mut c, VENUE.word(), Some(VENUE.word()), Vec::new(), vec![held(0.5)]);
        run_for(&mut c, VENUE.word(), Some(ALT_KEY), Vec::new(), vec![held(0.5)]);
    }
    assert_eq!(raised(&c), 2, "each account is told once: {:?}", c.hot.recent);
    let alt_account = vike_execution::testing::account_key(ALT_KEY);
    let one = NoteCoreReconBare::One { a: bare_gap(SYMBOL, NoteCoreReconHeld::Long, 0.5) };
    let alt = missing(alt_account, "binance/ALT", one, SYMBOL);
    assert_eq!(says(&c, &alt), 1, "{:?}", c.hot.recent);
    assert!(
        alt.to_string().contains("vike-trader trade position flatten binance/ALT BTCUSDT"),
        "{alt}"
    );

    c.apply_account_change(
        vike_execution::AccountChange::StopEngine {
            not_running: vike_execution::ArmingNotRunningView {
                account: vike_model::accounts::account_keys::AccountNamed::of(
                    VENUE.word(),
                    vike_model::accounts::account_keys::AccountLabel::parse("ALT").expect("label"),
                ),
                tier: None,
                reason: "account inactive".to_string(),
                block: Some(vike_model::ArmingBlock::AccountInactive),
                refusal_id: None,
            },
        },
        10,
    );
    assert!(
        !c.cold.reconcile_announce.naked.holds(vike_execution::testing::account_key(ALT_KEY)),
        "the stopped account is forgotten"
    );
    assert!(
        c.cold
            .reconcile_announce
            .naked
            .holds(vike_model::accounts::account_keys::AccountRef::sole_account_of(VENUE)),
        "the other account is not"
    );
}

/// ANOTHER ACCOUNT'S stops do not cover this one: a held exit and an armed stop that release or fire
/// onto the ALT engine leave the default account's position bare, and cover ALT's own.
#[test]
fn an_other_accounts_held_and_armed_stops_do_not_cover() {
    let mut c = two_accounts();
    // both books hold the long, so the held exit's account (not a flat local book) is what is judged
    set_local(&mut c, 0, SYMBOL, PositionSide::Both, 0.5);
    set_local(&mut c, 1, SYMBOL, PositionSide::Both, 0.5);
    let n = c.numbered("sl-alt");
    c.cold
        .held_orders
        .with(&mut c.rare, |s| s.insert(n, request("sl-alt", VENUE.word(), -1, 0.25)));
    c.set_row_of_name(&oid("sl-alt"), 1);
    let a_alt = vike_order_sessions::test_support::key("a-alt");
    assert!(c.cold.emulated.with(&mut c.rare, |e| {
        e.order_emulation_arms
            .entry(vike_model::InstrumentKey::new(VENUE, SYMBOL))
            .or_default()
            .add_stop(a_alt, -1, 0.25, 90.0, None)
    }));
    c.cold.emulated.with(&mut c.rare, |e| {
        e.cond_engine.insert(
            a_alt,
            OrderEmulationArmRoute {
                engine: 1,
                mount: None,
                reduce_only: false,
                covered: false,
                rearms: 0,
                id: None,
                named: None,
            },
        )
    });

    for _ in 0..2 {
        run_for(&mut c, VENUE.word(), Some(VENUE.word()), Vec::new(), vec![held(0.5)]);
    }
    assert_eq!(
        raised(&c),
        1,
        "ALT's stops are not the default account's cover: {:?}",
        c.hot.recent
    );
    let whole = missing_one(bare_gap(SYMBOL, NoteCoreReconHeld::Long, 0.5));
    assert_eq!(says(&c, &whole), 1, "no stop covers any of it: {:?}", c.hot.recent);

    for _ in 0..2 {
        run_for(&mut c, VENUE.word(), Some(ALT_KEY), Vec::new(), vec![held(0.5)]);
    }
    assert_eq!(raised(&c), 1, "the two together cover ALT's own position: {:?}", c.hot.recent);
}

/// A HELD exit of another VENUE with the same symbol is no cover for this one.
#[test]
fn a_held_exit_of_another_venue_does_not_cover() {
    let mut c = core_on(VENUE);
    set_local(&mut c, 0, SYMBOL, PositionSide::Both, 0.5); // so only the venue is what is judged
    let n = c.numbered("sl-other");
    c.cold.held_orders.with(&mut c.rare, |s| s.insert(n, request("sl-other", "bybit", -1, 0.5)));
    named(&mut c, Vec::new(), vec![held(0.5)]);
    assert_eq!(raised(&c), 1, "{:?}", c.hot.recent);
}

/// WHICH report rows cover: only a LIVE, OPPOSITE-side, same-symbol row that is a STOP kind with
/// quantity left. Each case is a fresh long of 0.5; `true` means the row alone covers it.
#[test]
fn only_a_live_opposite_side_stop_row_of_the_same_symbol_covers() {
    let with = |f: fn(&mut OrderStatusReport)| {
        let mut r = sell_stop("s1", 0.5);
        f(&mut r);
        r
    };
    let cases: Vec<(&str, OrderStatusReport, bool)> = vec![
        ("an opposite stop", sell_stop("s1", 0.5), true),
        ("a stop-limit", with(|r| r.order_type = OrderType::StopLimit), true),
        ("a take-profit trigger", with(|r| r.order_type = OrderType::TakeProfit), false),
        (
            "an unrecognized stop word",
            with(|r| r.order_type = OrderType::Unrecognized("trailing_stop_market".into())),
            true,
        ),
        (
            "an unrecognized take-profit word",
            with(|r| r.order_type = OrderType::Unrecognized("take_profit_limit".into())),
            false,
        ),
        (
            "an unrecognized take-profit trigger word",
            with(|r| r.order_type = OrderType::Unrecognized("take_profit_trigger".into())),
            false,
        ),
        (
            "an unrecognized word naming both (ctrader)",
            with(|r| r.order_type = OrderType::Unrecognized("stop_loss_take_profit".into())),
            true,
        ),
        (
            "an unrecognized word naming no trigger",
            with(|r| r.order_type = OrderType::Unrecognized("market_if_touched".into())),
            false,
        ),
        ("a same-side stop", with(|r| r.side = 1), false),
        ("another symbol's stop", with(|r| r.symbol = "ETHUSDT".into()), false),
        ("a plain limit", with(|r| r.order_type = OrderType::Limit), false),
        ("a canceled stop", with(|r| r.status = OrderStatus::Canceled), false),
        ("a stop with nothing left", with(|r| r.filled_qty = 0.5), false),
    ];
    for (what, report, covers) in cases {
        let mut c = core_on(VENUE);
        named(&mut c, vec![report], vec![held(0.5)]);
        assert_eq!(raised(&c) == 0, covers, "{what}: {:?}", said_recon(&c, &RAISED));
    }
}

/// DIRECTION: a short needs a BUY stop; a hedge-mode short leg likewise, and a long leg a SELL one.
#[test]
fn a_short_needs_a_buy_stop_and_a_long_a_sell_stop() {
    let short_one_way = held(-0.5);
    let short_leg = position(VENUE.word(), SYMBOL, PositionSide::Short, -0.5);
    let long_leg = position(VENUE.word(), SYMBOL, PositionSide::Long, 0.5);
    for (what, pos) in [("one-way short", short_one_way), ("hedge short leg", short_leg)] {
        let mut c = core_on(VENUE);
        named(&mut c, vec![sell_stop("s1", 0.5)], vec![pos.clone()]);
        assert_eq!(raised(&c), 1, "{what}: a SELL stop does not cover a short");
        run(&mut c, vec![row("b1", 1, 0.5, OrderType::Stop)], vec![pos]);
        assert_eq!(cleared(&c), 1, "{what}: a BUY stop does");
    }
    let mut c = core_on(VENUE);
    named(&mut c, vec![row("b1", 1, 0.5, OrderType::Stop)], vec![long_leg.clone()]);
    assert_eq!(raised(&c), 1, "a BUY stop does not cover a long leg");
    run(&mut c, vec![sell_stop("s1", 0.5)], vec![long_leg]);
    assert_eq!(cleared(&c), 1, "a SELL stop does");
}

/// The core's own books are cover. A live stop in the registry that the report does not list (a
/// conditional order the venue's parser does not type as a stop, placed this session) covers the
/// position.
#[test]
fn a_registry_stop_the_report_does_not_list_covers() {
    let mut c = core_on(VENUE);
    in_registry(&mut c, request("s-reg", VENUE.word(), -1, 0.5), OrderStatus::Accepted);
    named(&mut c, Vec::new(), vec![held(0.5)]);
    assert_eq!(raised(&c), 0, "{:?}", c.hot.recent);
}

/// A TAKE-PROFIT in the registry is not cover either (the registry is its own source, apart from the
/// report's).
#[test]
fn a_registry_take_profit_does_not_cover() {
    let mut c = core_on(VENUE);
    let mut take_profit = request("t-reg", VENUE.word(), -1, 0.5);
    take_profit.order_type = OrderType::TakeProfit;
    in_registry(&mut c, take_profit, OrderStatus::Accepted);
    named(&mut c, Vec::new(), vec![held(0.5)]);
    assert_eq!(raised(&c), 1, "{:?}", c.hot.recent);
}

/// ...by what is LEFT of it: a registry stop of 0.5 that is 0.2 filled covers 0.3.
#[test]
fn a_part_filled_registry_stop_covers_only_what_is_left() {
    let mut c = core_on(VENUE);
    in_registry(&mut c, request("s-reg", VENUE.word(), -1, 0.5), OrderStatus::PartiallyFilled)
        .filled_qty = 0.2;
    named(&mut c, Vec::new(), vec![held(0.5)]);

    assert_eq!(raised(&c), 1, "{:?}", c.hot.recent);
    assert_eq!(says(&c, &missing_one(partly(0.5, 0.5 - 0.2))), 1, "{:?}", c.hot.recent);
}

/// ...but one order is one order: a registry stop the report ALSO lists, by order client id or by venue order id,
/// is counted once, so a stop of half the position is partial cover, not full.
#[test]
fn a_stop_in_both_the_registry_and_the_report_counts_once() {
    for by_venue_id in [false, true] {
        let mut c = core_on(VENUE);
        in_registry(&mut c, request("s1", VENUE.word(), -1, 0.5), OrderStatus::Accepted)
            .venue_order_id = Some("v-s1".into());
        let mut listed = sell_stop("s1", 0.5);
        if by_venue_id {
            listed.order_client_id = None;
        }
        named(&mut c, vec![listed], vec![held(1.0)]);
        assert_eq!(raised(&c), 1, "by_venue_id={by_venue_id}: counted twice would cover it");
        assert_eq!(says(&c, &missing_one(partly(1.0, 0.5))), 1, "{:?}", c.hot.recent);
    }
}

/// An armed conditional (an emulated stop) fires onto this engine: cover; one on the wrong side
/// protects nothing.
#[test]
fn an_armed_stop_of_the_same_symbol_covers() {
    let mut c = core_on(VENUE);
    let a1 = vike_order_sessions::test_support::key("a1");
    assert!(c.cold.emulated.with(&mut c.rare, |e| {
        e.order_emulation_arms
            .entry(vike_model::InstrumentKey::new(VENUE, SYMBOL))
            .or_default()
            .add_stop(a1, -1, 0.5, 90.0, None)
    }));
    named(&mut c, Vec::new(), vec![held(0.5)]);
    assert_eq!(raised(&c), 0, "{:?}", c.hot.recent);

    let mut wrong = core_on(VENUE);
    let a1 = vike_order_sessions::test_support::key("a1");
    assert!(wrong.cold.emulated.with(&mut wrong.rare, |e| {
        e.order_emulation_arms
            .entry(vike_model::InstrumentKey::new(VENUE, SYMBOL))
            .or_default()
            .add_stop(a1, 1, 0.5, 110.0, None)
    }));
    named(&mut wrong, Vec::new(), vec![held(0.5)]);
    assert_eq!(raised(&wrong), 1, "{:?}", wrong.hot.recent);
}

/// A TRAILING arm is a stop too.
#[test]
fn a_trailing_arm_covers() {
    let mut c = core_on(VENUE);
    let t1 = vike_order_sessions::test_support::key("t1");
    assert!(c.cold.emulated.with(&mut c.rare, |e| {
        e.order_emulation_arms
            .entry(vike_model::InstrumentKey::new(VENUE, SYMBOL))
            .or_default()
            .add_trailing(t1, -1, 0.5, 5.0, 100.0, None)
    }));
    named(&mut c, Vec::new(), vec![held(0.5)]);
    assert_eq!(raised(&c), 0, "{:?}", c.hot.recent);
}

/// A held bracket exit (its entry has partly filled, so the engine's book holds the position) is cover
/// when it is the STOP leg, and not when it is the TAKE-PROFIT leg: the same book, the same size, only
/// the leg's kind differs.
#[test]
fn a_held_stop_leg_covers_and_a_held_take_profit_leg_does_not() {
    let mut c = core_on(VENUE);
    set_local(&mut c, 0, SYMBOL, PositionSide::Both, 0.5);
    let n = c.numbered("sl-held");
    c.cold
        .held_orders
        .with(&mut c.rare, |s| s.insert(n, request("sl-held", VENUE.word(), -1, 0.5)));
    named(&mut c, Vec::new(), vec![held(0.5)]);
    assert_eq!(raised(&c), 0, "{:?}", c.hot.recent);

    let mut take_profit = core_on(VENUE);
    set_local(&mut take_profit, 0, SYMBOL, PositionSide::Both, 0.5);
    let mut leg = request("tp-held", VENUE.word(), -1, 0.5);
    leg.order_type = OrderType::TakeProfit;
    let n = take_profit.numbered("tp-held");
    take_profit.cold.held_orders.with(&mut take_profit.rare, |s| s.insert(n, leg));
    named(&mut take_profit, Vec::new(), vec![held(0.5)]);
    assert_eq!(raised(&take_profit), 1, "{:?}", take_profit.hot.recent);
}

/// THE G1 CASE the warning exists to catch: a bracket's entry filled while the node was down. The
/// journal restored the held stop leg, but the reconcile path never calls `drive_contingency_on_fill`,
/// so the exit is never released, the engine's own book is FLAT and the venue shows an open position.
/// A held exit with a flat local position is the unreleased-bracket case: not cover, so it is named.
#[test]
fn a_held_exit_with_a_flat_local_position_is_not_cover() {
    let mut c = core_on(VENUE);
    let n = c.numbered("sl-held");
    c.cold
        .held_orders
        .with(&mut c.rare, |s| s.insert(n, request("sl-held", VENUE.word(), -1, 0.5)));
    assert_eq!(
        c.engine(0).position_size_of_key(SYMBOL.into(), PositionSide::Both),
        0.0,
        "PREMISE: flat book"
    );
    named(&mut c, Vec::new(), vec![held(0.5)]);

    assert_eq!(raised(&c), 1, "{:?}", c.hot.recent);
    let want = missing_one(bare_gap(SYMBOL, NoteCoreReconHeld::Long, 0.5));
    assert_eq!(says(&c, &want), 1, "{:?}", c.hot.recent);
}

/// ...and WRONG SIDE is not cover either: a held SELL exit closes a long, so against a local SHORT it
/// closes nothing (the venue still shows a long).
#[test]
fn a_held_exit_against_the_wrong_side_of_the_local_position_is_not_cover() {
    for (what, side, size) in [
        ("one-way short", PositionSide::Both, -0.5),
        ("hedge short leg", PositionSide::Short, -0.5),
    ] {
        let mut c = core_on(VENUE);
        set_local(&mut c, 0, SYMBOL, side, size);
        let n = c.numbered("sl-held");
        c.cold
            .held_orders
            .with(&mut c.rare, |s| s.insert(n, request("sl-held", VENUE.word(), -1, 0.5)));
        named(&mut c, Vec::new(), vec![held(0.5)]);
        assert_eq!(raised(&c), 1, "{what}: {:?}", c.hot.recent);
    }
}

/// A held exit IS cover against a local position it would close, on either side and in either mode: a
/// SELL exit against a one-way or hedge-mode long, a BUY exit against a one-way or hedge-mode short.
#[test]
fn a_held_exit_against_the_side_it_closes_is_cover() {
    let cases = [
        ("sell exit, one-way long", -1, PositionSide::Both, 0.5, held(0.5)),
        (
            "sell exit, hedge long leg",
            -1,
            PositionSide::Long,
            0.5,
            position(VENUE.word(), SYMBOL, PositionSide::Long, 0.5),
        ),
        ("buy exit, one-way short", 1, PositionSide::Both, -0.5, held(-0.5)),
        (
            "buy exit, hedge short leg",
            1,
            PositionSide::Short,
            -0.5,
            position(VENUE.word(), SYMBOL, PositionSide::Short, -0.5),
        ),
    ];
    for (what, exit_side, local_side, local_size, venue_row) in cases {
        let mut c = core_on(VENUE);
        set_local(&mut c, 0, SYMBOL, local_side, local_size);
        let n = c.numbered("sl-held");
        c.cold
            .held_orders
            .with(&mut c.rare, |s| s.insert(n, request("sl-held", VENUE.word(), exit_side, 0.5)));
        named(&mut c, Vec::new(), vec![venue_row]);
        assert_eq!(raised(&c), 0, "{what}: {:?}", c.hot.recent);
    }
}
