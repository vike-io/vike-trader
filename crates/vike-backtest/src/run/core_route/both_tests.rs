//! [`compare`] keeps the FIRST difference with both values and where it is, of every kind it compares; names an entry
//! one engine lacks as lacking on that side; counts every equity point that differs; and refuses a record it cannot
//! read rather than compare it as zero.

use vike_analytics::TradingRecordSimulator;
use vike_errors::KeptError;
use vike_model::Trade;
use vike_trade_ledger::TradeClosedMetrics;

use super::*;

const HOUR: i64 = 3_600_000;

fn fill(timestamp: i64, size: f64) -> Fill {
    Fill {
        side: 1,
        size,
        price: 100.0,
        commission: 0.1,
        timestamp,
        is_maker: false,
        symbol: vike_marketdata::Symbol::new("BTCUSDT"),
        mode: Default::default(),
        order_strategy_id: None,
        rebalance_strategy_id: None,
    }
}

/// A record of `curve`, one point an hour from 0, its final equity the last point, with an empty closed-trade block.
fn record(curve: &[f64]) -> TradingRecord {
    TradingRecord {
        equity_curve: curve.to_vec(),
        equity_timestamp: (0..curve.len() as i64).map(|i| i * HOUR).collect(),
        final_equity: curve.last().copied().unwrap_or(0.0),
        closed_trades: Some(TradeClosedMetrics::default()),
        ..TradingRecord::default()
    }
}

/// `simulator` against `core`, no fills on either side, the core's denials as many as it keeps.
fn parity(simulator: &TradingRecord, core: &TradingRecord) -> EventsParity {
    let TradingRecordSource::Backtest(counts) = &core.source else { panic!("a backtest's record") };
    compare(simulator, Some(&[]), core, &[], counts.dropped.len() as u64, None).expect("both read")
}

fn first(simulator: &TradingRecord, core: &TradingRecord) -> Option<EventsDifference> {
    parity(simulator, core).first
}

fn number(value: f64) -> NoteBacktestEventsValue {
    NoteBacktestEventsValue::Number { value }
}

fn entry(symbol: &str, timestamp: i64) -> NoteBacktestEventsPlace {
    NoteBacktestEventsPlace::Entry { symbol: symbol.to_string(), timestamp }
}

fn difference(
    what: EventsCompared,
    at: usize,
    place: NoteBacktestEventsPlace,
    simulator: NoteBacktestEventsValue,
    core: NoteBacktestEventsValue,
) -> Option<EventsDifference> {
    Some(EventsDifference { what, at, place, simulator, core })
}

/// `simulator`'s fills against `core`'s, the records alike.
fn fills_parity(simulator: &[Fill], core: &[Fill]) -> EventsParity {
    let same = record(&[1.0]);
    compare(&same, Some(simulator), &same, core, 0, None).expect("both read")
}

#[test]
fn the_first_difference_is_kept_with_both_values() {
    let simulator = [fill(1_000, 1.0), fill(2_000, 1.0)];
    let core = [fill(1_000, 1.0), fill(2_000, 3.0)];
    let at = entry("BTCUSDT", 2_000);
    assert_eq!(
        fills_parity(&simulator, &core).first,
        difference(EventsCompared::FillSize, 1, at, number(1.0), number(3.0))
    );
    assert_eq!(fills_parity(&simulator, &simulator).first, None);
}

#[test]
fn an_entry_one_engine_lacks_is_lacking_on_that_side() {
    let (one, two) = (fill(1_000, 1.0), fill(2_000, 1.0));
    let found = fills_parity(std::slice::from_ref(&one), &[one.clone(), two]);
    let (at, lacking) = (entry("BTCUSDT", 2_000), NoteBacktestEventsValue::Lacking);
    assert_eq!(
        found.first,
        difference(EventsCompared::FillTimestamp, 1, at, lacking, number(2_000.0))
    );
    assert_eq!(found.fills, (1, 2));
}

fn row(qty: f64, exit_price: f64) -> TradeClosedEntry {
    TradeClosedEntry {
        symbol: "BTCUSDT".to_string(),
        side: 1,
        entry_timestamp: HOUR,
        exit_timestamp: 2 * HOUR,
        entry_price: 100.0,
        exit_price,
        qty,
        net: qty * (exit_price - 100.0),
        ..TradeClosedEntry::default()
    }
}

fn with_rows(rows: Vec<TradeClosedEntry>) -> TradingRecord {
    let mut record = record(&[1.0]);
    record.closed_trades =
        Some(TradeClosedMetrics { trades: rows, ..TradeClosedMetrics::default() });
    record
}

/// A closed row is named by its symbol and entry, and the one value of it that differs.
#[test]
fn a_closed_row_names_its_entry_and_the_kind_that_differs() {
    let (simulator, core) = (with_rows(vec![row(1.0, 110.0)]), with_rows(vec![row(1.0, 111.0)]));
    let at = entry("BTCUSDT", HOUR);
    assert_eq!(
        first(&simulator, &core),
        difference(EventsCompared::ClosedExitPrice, 0, at, number(110.0), number(111.0))
    );
}

/// Two partial closes of one entry, equal on their times, each engine listing them in its own order: one order is
/// compared, so they agree.
#[test]
fn rows_equal_on_their_times_are_compared_in_one_order() {
    let (half, rest) = (row(0.5, 110.0), row(1.5, 112.0));
    let simulator = with_rows(vec![half.clone(), rest.clone()]);
    let core = with_rows(vec![rest, half]);
    assert_eq!(first(&simulator, &core), None);
}

/// A curve one point longer is its length first; every point that differs is counted, the one past the shorter
/// curve's end among them.
#[test]
fn the_curve_names_the_step_and_counts_every_point_that_differs() {
    let (simulator, core) = (record(&[1.0, 2.0, 3.0]), record(&[1.0, 2.5, 3.0, 4.0]));
    let found = parity(&simulator, &core);
    let run = NoteBacktestEventsPlace::Run;
    assert_eq!(
        found.first,
        difference(EventsCompared::CurveLength, 0, run, number(3.0), number(4.0))
    );
    assert_eq!((found.points, found.curve_points_differing), ((3, 4), 2));
    let core = record(&[1.0, 2.5, 3.0]);
    let step = NoteBacktestEventsPlace::Point { timestamp: HOUR };
    assert_eq!(
        first(&simulator, &core),
        difference(EventsCompared::CurvePoint, 1, step, number(2.0), number(2.5))
    );
    let mut late = record(&[1.0, 2.0, 3.0]);
    late.equity_timestamp[2] += 1;
    let step = NoteBacktestEventsPlace::Point { timestamp: 2 * HOUR };
    let stamps = (number((2 * HOUR) as f64), number((2 * HOUR + 1) as f64));
    assert_eq!(
        first(&simulator, &late),
        difference(EventsCompared::CurveTimestamp, 2, step, stamps.0, stamps.1)
    );
}

/// The run's money figures are read to the last bit: one ulp apart is a difference, named.
#[test]
fn the_final_equity_commissions_and_funding_differ_to_the_last_bit() {
    let up = f64::from_bits(1.0_f64.to_bits() + 1);
    let want = |what| difference(what, 0, NoteBacktestEventsPlace::Run, number(1.0), number(up));
    let (simulator, mut core) = (record(&[1.0]), record(&[1.0]));
    core.final_equity = up;
    assert_eq!(first(&simulator, &core), want(EventsCompared::FinalEquity));
    let (mut simulator, mut core) = (record(&[1.0]), record(&[1.0]));
    (simulator.commissions_paid, core.commissions_paid) = (1.0, up);
    assert_eq!(first(&simulator, &core), want(EventsCompared::CommissionsPaid));
    (core.commissions_paid, simulator.funding_paid, core.funding_paid) = (1.0, 1.0, up);
    assert_eq!(first(&simulator, &core), want(EventsCompared::FundingPaid));
    core.funding_paid = 1.0;
    assert_eq!(first(&simulator, &core), None);
}

fn trade(symbol: &str, pnl: f64) -> Trade {
    Trade {
        entry_price: 100.0,
        exit_price: 100.0 + pnl,
        size: 1.0,
        pnl,
        commissions: 0.0,
        entry_timestamp: 0,
        exit_timestamp: HOUR,
        symbol: symbol.to_string(),
        mae: 0.0,
        mfe: 0.0,
        is_long: true,
    }
}

fn with_trades(trades: Vec<Trade>, slots: &[(&str, f64)]) -> TradingRecord {
    let mut record = record(&[1.0]);
    record.n_trades = trades.len();
    record.trades = trades;
    record.per_symbol_pnl = slots.iter().map(|(slot, pnl)| (slot.to_string(), *pnl)).collect();
    record
}

/// Each symbol's round trips are summed exactly, so the order a record lists them in does not count; a sum that
/// differs, and a slot's P&L (one record lacks too), are each named by their symbol and kind.
#[test]
fn each_symbol_s_pnl_is_named_by_its_symbol_and_kind() {
    let simulator =
        with_trades(vec![trade("BTCUSDT", 0.1), trade("BTCUSDT", 0.2), trade("ETHUSDT", 1.0)], &[]);
    let listed =
        with_trades(vec![trade("BTCUSDT", 0.2), trade("ETHUSDT", 1.0), trade("BTCUSDT", 0.1)], &[]);
    assert_eq!(first(&simulator, &listed), None);
    let core =
        with_trades(vec![trade("BTCUSDT", 0.2), trade("ETHUSDT", 1.5), trade("BTCUSDT", 0.1)], &[]);
    let eth = NoteBacktestEventsPlace::Symbol { symbol: "ETHUSDT".to_string() };
    assert_eq!(
        first(&simulator, &core),
        difference(EventsCompared::SymbolRoundTripsPnl, 1, eth, number(1.0), number(1.5))
    );
    let (simulator, core) =
        (with_trades(vec![], &[("BTCUSDT", 1.0)]), with_trades(vec![], &[("BTCUSDT", 2.0)]));
    let btc = NoteBacktestEventsPlace::Symbol { symbol: "BTCUSDT".to_string() };
    assert_eq!(
        first(&simulator, &core),
        difference(EventsCompared::SymbolSlotPnl, 0, btc.clone(), number(1.0), number(2.0))
    );
    let no_slot = with_trades(vec![], &[]);
    let lacking = NoteBacktestEventsValue::Lacking;
    assert_eq!(
        first(&simulator, &no_slot),
        difference(EventsCompared::SymbolSlotPnl, 0, btc, number(1.0), lacking)
    );
    let one_more = with_trades(vec![trade("BTCUSDT", 0.0)], &[("BTCUSDT", 1.0)]);
    let found = first(&simulator, &one_more).expect("they differ");
    assert_eq!(found.what, EventsCompared::RoundTrips);
}

#[test]
fn the_strategy_s_failures_are_counted_on_both_sides() {
    let (mut simulator, core) = (record(&[1.0]), record(&[1.0]));
    simulator.strategy_failures.count = 2;
    let run = NoteBacktestEventsPlace::Run;
    assert_eq!(
        first(&simulator, &core),
        difference(EventsCompared::StrategyFailures, 0, run, number(2.0), number(0.0))
    );
}

/// `dropped` (each its time and refusal) on BTCUSDT.
fn with_drops(dropped: &[(i64, &KeptError)]) -> TradingRecord {
    let mut record = record(&[1.0]);
    record.source = TradingRecordSource::Backtest(TradingRecordSimulator {
        dropped: dropped
            .iter()
            .map(|(_, reason)| OrderDrop {
                symbol: "BTCUSDT".to_string(),
                reason: (*reason).clone(),
                size: 1.0,
                weight: f64::NAN,
            })
            .collect(),
        dropped_at: dropped.iter().map(|(at, _)| *at).collect(),
        ..TradingRecordSimulator::default()
    });
    record
}

/// The count of drops first, every one the core denied; then each drop the core kept against the simulator's equal
/// one: a refusal that differs is named at the core's place by both refusals. Past the core's denial cap (it kept the
/// newest two of three, from time 2) the simulator's drop it holds no equal of at or before that time is counted
/// alone.
#[test]
fn the_denials_and_each_kept_drop_are_compared() {
    let a = KeptError::from(NoteBacktestEventsValue::Lacking.error_code());
    let b = KeptError::from(NoteBacktestEventsPlace::Run.error_code());
    let simulator = with_drops(&[(1, &a), (2, &a), (3, &a)]);
    let kept = with_drops(&[(2, &a), (3, &a)]);
    let denied =
        |core: &TradingRecord, total| compare(&simulator, Some(&[]), core, &[], total, Some(2));
    assert_eq!(denied(&kept, 3).expect("read").first, None, "the newest two, of three");
    let run = NoteBacktestEventsPlace::Run;
    assert_eq!(
        denied(&kept, 4).expect("read").first,
        difference(EventsCompared::Denials, 0, run, number(3.0), number(4.0))
    );
    let other = with_drops(&[(2, &a), (3, &b)]);
    let refusal = |reason: &KeptError| NoteBacktestEventsValue::Refusal { number: reason.id().0 };
    assert_eq!(
        denied(&other, 3).expect("read").first,
        difference(EventsCompared::DropReason, 1, entry("BTCUSDT", 3), refusal(&a), refusal(&b))
    );
    let all = |core: &TradingRecord| compare(&simulator, Some(&[]), core, &[], 3, None);
    let whole = with_drops(&[(1, &a), (2, &a), (3, &b)]);
    assert_eq!(
        all(&whole).expect("read").first,
        difference(EventsCompared::DropReason, 2, entry("BTCUSDT", 3), refusal(&a), refusal(&b)),
        "a core that kept every denial is walked whole"
    );
}

/// A core past its denial cap lacks its oldest denials and holds its rejections, one among them: each drop it kept
/// meets its equal on the other side, never the one at its place in a list one side holds less of. A rejection kept
/// among the cut denials is compared as one after them is, its refusal named when the engines refuse it each by its
/// own id.
#[test]
fn past_the_denial_cap_each_drop_meets_its_own() {
    let (denial, ours, theirs) = (
        KeptError::from(NoteBacktestEventsValue::Lacking.error_code()),
        KeptError::from(NoteBacktestEventsPlace::Run.error_code()),
        KeptError::from(NoteBacktestEventsUncompared::Kinds.error_code()),
    );
    let d = &denial;
    let refusal = |reason: &KeptError| NoteBacktestEventsValue::Refusal { number: reason.id().0 };
    // five denials and a rejection at 2, the core keeping the newest two denials (4 and 5)
    let simulator = with_drops(&[(1, d), (2, &ours), (3, d), (4, d), (5, d)]);
    let core = with_drops(&[(2, &ours), (4, d), (5, d)]);
    let parity = compare(&simulator, Some(&[]), &core, &[], 5, Some(4)).expect("read");
    assert_eq!(parity.first, None, "the kept rejection among the cut denials meets its own");
    let core = with_drops(&[(2, &theirs), (4, d), (5, d)]);
    assert_eq!(
        compare(&simulator, Some(&[]), &core, &[], 5, Some(4)).expect("read").first,
        difference(
            EventsCompared::DropReason,
            0,
            entry("BTCUSDT", 2),
            refusal(&ours),
            refusal(&theirs)
        ),
        "a kept rejection before the oldest kept denial is compared"
    );
    // a rejection after the cut, which each engine refuses by its own id
    let simulator = with_drops(&[(1, d), (2, d), (3, d), (4, &ours), (5, d)]);
    let core = with_drops(&[(3, d), (4, &theirs), (5, d)]);
    assert_eq!(
        compare(&simulator, Some(&[]), &core, &[], 5, Some(3)).expect("read").first,
        difference(
            EventsCompared::DropReason,
            1,
            entry("BTCUSDT", 4),
            refusal(&ours),
            refusal(&theirs)
        ),
        "the rejection meets the rejection"
    );
}

/// Both lists cut, each at its own time: denials at 10, 20, …, 60 kept from 30, rejections at 15, 35, 45, 55 and 75
/// kept from 45, so a simulator's drop at or before 45 the core holds no equal of may be one it cut (a rejection at
/// 35, a denial at 10 or 20). Every drop the core kept is compared, those before 45 too: a refusal that differs on
/// the oldest kept denial or on the oldest kept rejection is named, never agreed.
#[test]
fn both_lists_cut_apart_compare_every_drop_the_core_kept() {
    let (d, r, other) = (
        KeptError::from(NoteBacktestEventsValue::Lacking.error_code()),
        KeptError::from(NoteBacktestEventsPlace::Run.error_code()),
        KeptError::from(NoteBacktestEventsUncompared::Kinds.error_code()),
    );
    let refusal = |reason: &KeptError| NoteBacktestEventsValue::Refusal { number: reason.id().0 };
    let simulator = with_drops(&[
        (10, &d),
        (15, &r),
        (20, &d),
        (30, &d),
        (35, &r),
        (40, &d),
        (45, &r),
        (50, &d),
        (55, &r),
        (60, &d),
        (75, &r),
    ]);
    let kept = |at30: &KeptError, at45: &KeptError| {
        with_drops(&[(30, at30), (40, &d), (45, at45), (50, &d), (55, &r), (60, &d), (75, &r)])
    };
    let first = |core: &TradingRecord| {
        compare(&simulator, Some(&[]), core, &[], 11, Some(45)).expect("read").first
    };
    assert_eq!(first(&kept(&d, &r)), None, "what the core cut is counted alone");
    assert_eq!(
        first(&kept(&other, &r)),
        difference(
            EventsCompared::DropReason,
            0,
            entry("BTCUSDT", 30),
            refusal(&d),
            refusal(&other)
        ),
        "the oldest kept denial, before the later list's cut"
    );
    assert_eq!(
        first(&kept(&d, &other)),
        difference(
            EventsCompared::DropReason,
            2,
            entry("BTCUSDT", 45),
            refusal(&r),
            refusal(&other)
        ),
        "the oldest kept rejection, at the cut itself"
    );
}

/// One instant's drops pair by their refusal, whatever order each engine listed them in.
#[test]
fn drops_of_one_instant_pair_by_their_refusal() {
    let (a, b) = (
        KeptError::from(NoteBacktestEventsValue::Lacking.error_code()),
        KeptError::from(NoteBacktestEventsPlace::Run.error_code()),
    );
    let simulator = with_drops(&[(1, &a), (1, &b)]);
    let core = with_drops(&[(1, &b), (1, &a)]);
    assert_eq!(compare(&simulator, Some(&[]), &core, &[], 2, None).expect("read").first, None);
}

/// A drop one side holds and the other has nothing at its time and symbol of, the counts alike: the simulator's made
/// after the cut, which the core cannot have cut, is named at the place it would take in the core's list; the core's
/// kept one is named where it is. Each is lacking on the other side.
#[test]
fn a_lone_drop_with_nothing_at_its_place_is_named_lacking() {
    let d = KeptError::from(NoteBacktestEventsValue::Lacking.error_code());
    let lacking = NoteBacktestEventsValue::Lacking;
    // the core kept its newest of three (at 2) and cut two: the simulator's at 5 it lacks
    let simulator = with_drops(&[(1, &d), (2, &d), (5, &d)]);
    let core = with_drops(&[(2, &d)]);
    assert_eq!(
        compare(&simulator, Some(&[]), &core, &[], 3, Some(2)).expect("read").first,
        difference(
            EventsCompared::DropTimestamp,
            1,
            entry("BTCUSDT", 5),
            number(5.0),
            lacking.clone()
        ),
        "the simulator's drop past the cut"
    );
    // the core kept its newest of two (at 3), which the simulator never made
    let simulator = with_drops(&[(1, &d), (2, &d)]);
    let core = with_drops(&[(3, &d)]);
    assert_eq!(
        compare(&simulator, Some(&[]), &core, &[], 2, Some(3)).expect("read").first,
        difference(EventsCompared::DropTimestamp, 0, entry("BTCUSDT", 3), lacking, number(3.0)),
        "the core's kept drop the simulator has nothing at"
    );
}

/// Several of the simulator's drops at one time and symbol that the core holds no equal of, the core's kept one
/// there unequal too: the verdict is a difference, and the simulator's refusal named against the core's is the first
/// of them by its id (which order each stood for neither record says). One the core holds is matched, never named.
#[test]
fn several_lone_drops_at_one_place_name_the_first_by_its_refusal() {
    let (x, y, z) = (
        KeptError::from(NoteBacktestEventsValue::Lacking.error_code()),
        KeptError::from(NoteBacktestEventsPlace::Run.error_code()),
        KeptError::from(NoteBacktestEventsUncompared::Kinds.error_code()),
    );
    let refusal = |reason: &KeptError| NoteBacktestEventsValue::Refusal { number: reason.id().0 };
    let simulator = with_drops(&[(4, &y), (4, &x)]);
    let first = |core: &TradingRecord| {
        compare(&simulator, Some(&[]), core, &[], 2, Some(4)).expect("read").first
    };
    let named = if x.id() < y.id() { &x } else { &y };
    assert_eq!(
        first(&with_drops(&[(4, &z)])),
        difference(EventsCompared::DropReason, 0, entry("BTCUSDT", 4), refusal(named), refusal(&z))
    );
    assert_eq!(
        first(&with_drops(&[(4, &x)])),
        None,
        "the one it holds is matched, the other it cut"
    );
    assert_eq!(first(&with_drops(&[(4, &y)])), None, "whichever it holds");
}

/// No fill mirror, no backtest counters, or times that do not align with what they stamp: refused, never zero.
#[test]
fn a_record_with_nothing_to_read_is_refused() {
    let unread = |what| -> Result<Option<EventsDifference>, HarnessError> {
        Err(HarnessError::from(RefusalBacktestProfile::RunEventsBothUnread { what }))
    };
    let same = record(&[1.0]);
    let compared = |simulator: &TradingRecord, fills: Option<&[Fill]>| {
        compare(simulator, fills, &same, &[], 0, None).map(|parity| parity.first)
    };
    assert_eq!(compared(&same, None), unread(EventsUnread::FillMirror));
    let walk = TradingRecord {
        source: TradingRecordSource::WalkforwardStep { window: (0, 1), params: None },
        ..record(&[1.0])
    };
    assert_eq!(compared(&walk, Some(&[])), unread(EventsUnread::BacktestCounters));
    let mut unstamped = record(&[1.0]);
    unstamped.equity_timestamp.clear();
    assert_eq!(compared(&unstamped, Some(&[])), unread(EventsUnread::EquityPointTimes));
    let mut drops = with_drops(&[(1, &KeptError::from(NoteBacktestEventsPlace::Run.error_code()))]);
    if let TradingRecordSource::Backtest(counts) = &mut drops.source {
        counts.dropped_at.clear();
    }
    assert_eq!(compared(&drops, Some(&[])), unread(EventsUnread::DroppedOrderTimes));
}

/// A run whose records hold no closed-trade block says so in its counts, and compares no row.
#[test]
fn no_closed_trade_block_is_said_in_the_counts() {
    let (mut simulator, mut core) = (record(&[1.0, 2.0]), record(&[1.0, 2.0]));
    (simulator.closed_trades, core.closed_trades) = (None, None);
    let found = parity(&simulator, &core);
    assert_eq!(found.first, None);
    assert_eq!(
        found.counts(),
        NoteBacktestEventsCounts::CountedNoBlock {
            fills_simulator: 0,
            fills_core: 0,
            points_simulator: 2,
            points_core: 2,
            curve_points_differing: 0,
        }
    );
}
