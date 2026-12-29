//! The spec's rows 1 to 7 and 10 to 13: one profile on the kernel and on the core, and what the two must agree on,
//! bit for bit. Each row says what is EQUAL; a row that is not says what differs and why.

use vike_backtest::run::data_notes::NoteBacktestEvents;
use vike_backtest_vectorized::refusals::NoteBacktestVectorized;
use vike_execution::DENIED_ORDERS_KEPT;

use super::*;

/// The rows' plan over sixty bars: a long round trip (in at the open of bar 3, out at bar 8), a short one (12 to 17),
/// and a long (20) reversed into a short with no close between (24), closed at bar 29.
const PLAN: &str = "..L....C...S....C..L...S....C";

/// `[strategy.params]` for [`PLAN`] at `size` (a size table's one entry), then `more` lines.
pub(super) fn params(size: &str, more: &str) -> String {
    format!("plan = \"{PLAN}\"\nsize = {{ {size} }}\n{more}")
}

/// [`PLAN`]'s four round trips as each record must show them: which side, and the bars each was filled at.
fn assert_the_plans_trades(tag: &str, record: &TradingRecord) {
    let at = |bar: i64| START + bar * HOUR;
    let trades: Vec<(bool, i64, i64)> =
        record.trades.iter().map(|t| (t.is_long, t.entry_timestamp, t.exit_timestamp)).collect();
    let plan = [
        (true, at(3), at(8)),
        (false, at(12), at(17)),
        (true, at(20), at(24)),
        (false, at(24), at(29)),
    ];
    assert_eq!(trades, plan, "{tag}: each signal fills at the next bar's open");
}

/// **Row 1**, `order_units = 1` and no commission. EQUAL: the number of trades, and each trade's bars, side,
/// quantity, prices, PnL and commission; the equity after every bar and the final equity (row 13); and no order
/// dropped by either.
#[test]
fn row_1_order_units_are_the_same_trades() {
    let params = params("order_units = 1.0", "");
    let (vector, core) = both(&Case { params: &params, ..CASE });
    assert_the_plans_trades("row 1", &vector);
    assert!(vector.trades.iter().all(|t| t.size == 1.0 && t.commissions == 0.0), "one unit, free");
    assert_trades_alike("row 1", &vector, &core);
    assert_equity_alike("row 1", &vector, &core);
    // a plain profile, no `[risk]` key: neither denies, rejects or drops an order
    assert_eq!((drops(&vector), drops(&core)), (vec![], vec![]), "no order dropped on either");
}

/// **Row 2**, `percent_of_equity = 10`. EQUAL: each trade's quantity, bit for bit: one law
/// (`vike_model::TradeSize::units`) fed the deciding bar's close and the equity after it on both. The first entry is
/// decided flat, so its quantity is the law's own arithmetic on the capital, written out here.
#[test]
fn row_2_percent_of_equity_sizes_each_trade_to_the_same_quantity() {
    let params = params("percent_of_equity = 10.0", "");
    let (vector, core) = both(&Case { params: &params, ..CASE });
    assert_the_plans_trades("row 2", &vector);
    let close = lcg_bars(3, SEED)[2].close;
    let law = (10.0_f64 / 100.0) * CASH / close;
    assert_eq!(
        vector.trades[0].size.to_bits(),
        law.to_bits(),
        "a tenth of the capital at bar 2's close"
    );
    assert_trades_alike("row 2", &vector, &core);
    assert_equity_alike("row 2", &vector, &core);
}

/// **Row 3**, `order_value = 1000`. EQUAL: each trade's quantity, bit for bit: the money over the deciding bar's
/// close.
#[test]
fn row_3_order_value_sizes_each_trade_to_the_same_quantity() {
    let params = params("order_value = 1000.0", "");
    let (vector, core) = both(&Case { params: &params, ..CASE });
    assert_the_plans_trades("row 3", &vector);
    let close = lcg_bars(3, SEED)[2].close;
    assert_eq!(
        vector.trades[0].size.to_bits(),
        (1000.0 / close).to_bits(),
        "1000 at bar 2's close"
    );
    assert_trades_alike("row 3", &vector, &core);
    assert_equity_alike("row 3", &vector, &core);
}

/// **Row 4**, a long reversed into a short with no close between. EQUAL: ONE order of the new units plus the
/// position on both, which the records show as the long's exit and the short's entry in one fill: one bar, one price.
#[test]
fn row_4_a_reversal_is_one_order_of_the_units_and_the_position() {
    for size in ["order_units = 1.0", "percent_of_equity = 10.0"] {
        let params = params(size, "");
        let (vector, core) = both(&Case { params: &params, ..CASE });
        let (long, short) = (&vector.trades[2], &vector.trades[3]);
        assert!(long.is_long && !short.is_long, "{size}: the long, then the short");
        assert_eq!(long.exit_timestamp, short.entry_timestamp, "{size}: one fill closes and opens");
        assert_eq!(long.exit_price.to_bits(), short.entry_price.to_bits(), "{size}: at one price");
        assert_trades_alike(size, &vector, &core);
    }
}

/// **Row 5**, a long signalled again while long. EQUAL: no order on either (`entries_max` 1): one round trip of the
/// one unit, entered at the first signal.
#[test]
fn row_5_the_side_already_held_sends_no_order() {
    let params = "plan = \"..L..L..L....C\"\nsize = { order_units = 1.0 }\n";
    let (vector, core) = both(&Case { params, ..CASE });
    let trades: Vec<(i64, i64, f64)> =
        vector.trades.iter().map(|t| (t.entry_timestamp, t.exit_timestamp, t.size)).collect();
    assert_eq!(trades, [(START + 3 * HOUR, START + 14 * HOUR, 1.0)], "one unit, never three");
    assert_trades_alike("row 5", &vector, &core);
    assert_equity_alike("row 5", &vector, &core);
}

/// binance's perpetual as the datahub keeps its row (decision 0290's name): what the venue's commission table prices.
pub(super) fn binance_perp(profile: &mut ProfileBacktest) {
    use vike_model::test_support::instruments::perp;
    let symbol = "BTCUSDT.P";
    let contract = perp(vike_model::Margining::Linear, "USDT");
    let row = vike_model::Instrument {
        naming: Some(vike_model::InstrumentNaming::User(symbol.to_string())),
        ..vike_model::Instrument::new(Venue::Binance, symbol, "BTC", "USDT", contract)
    };
    profile.hold_kept_rows(Ok(Some(vec![row])), Ok(None)).expect("the row is held");
}

/// **Row 6**, the commission by its ONE order: the profile's; else the file's; else the venue's table by the symbol's
/// kept row; and a stated zero, which is a statement and beats the table. EQUAL: each trade's commission, bit for
/// bit (with its quantity, which a `percent_of_equity` size takes the FILE's commission out of), and the equity.
#[test]
fn row_6_the_commission_of_every_trade_is_the_same_by_each_of_its_sources() {
    let perp = Case { venue: "binance", symbol: "BTCUSDT.P", ..CASE };
    let held: fn(&mut ProfileBacktest) = binance_perp;
    let none: fn(&mut ProfileBacktest) = |_| {};
    let cases = [
        (
            "the profile's",
            CASE,
            "order_units = 1.0",
            "commission = { percent = 0.05 }\n",
            none,
            true,
        ),
        // a percent that does not survive the schedule's basis points and back (0.052 · 100 / 100)
        ("the file's", CASE, "percent_of_equity = 10.0", "file_commission = 0.052\n", none, true),
        ("the venue table's", perp, "order_units = 1.0", "", held, true),
        ("a stated zero", perp, "order_units = 1.0", "commission = { percent = 0 }\n", held, false),
    ];
    for (tag, case, size, more, prepare, charged) in cases {
        let params = params(size, more);
        let (vector, core) = both_with(&Case { params: &params, ..case }, prepare);
        assert_the_plans_trades(tag, &vector);
        assert!(
            vector.trades.iter().all(|t| (t.commissions > 0.0) == charged),
            "{tag}: every trade is charged, or none: {:?}",
            vector.trades.iter().map(|t| t.commissions).collect::<Vec<_>>()
        );
        assert_trades_alike(tag, &vector, &core);
        assert_equity_alike(tag, &vector, &core);
    }
}

/// **Row 7**, a slippage in percent of the price. EQUAL: each trade's prices, bit for bit, each against the trader.
#[test]
fn row_7_a_percent_slippage_moves_every_price_the_same() {
    let params = params("order_units = 1.0", "slippage = { percent = 0.05 }\n");
    let (vector, core) = both(&Case { params: &params, ..CASE });
    assert_the_plans_trades("row 7", &vector);
    let open = lcg_bars(4, SEED)[3].open;
    assert!(vector.trades[0].entry_price > open, "a buy fills above bar 3's open");
    assert_trades_alike("row 7", &vector, &core);
    assert_equity_alike("row 7", &vector, &core);
}

/// **Row 10**, a signal on the last bar. EQUAL: the order that no bar is left to fill is recorded dropped by both
/// (`NoBarLeftToFill`), the same symbol, the same instant (the last bar's close, the core's clock at the stop) and
/// the same size (the reversal's whole size: one unit and the position), and every trade before it. MAY DIFFER:
/// nothing (the row's weight is `NaN` on both and is not compared: `NaN` is no number to compare).
#[test]
fn row_10_a_signal_on_the_last_bar_is_recorded_dropped_by_both() {
    // a reversal a bar: every bar sends an order, the last one too
    let params = "plan = \"LS\"\nrepeat = true\nsize = { order_units = 1.0 }\n";
    let (vector, core) = both(&Case { params, ..CASE });
    assert_trades_alike("row 10", &vector, &core);
    let stop = core.equity_timestamp.last().expect("the run stepped") + HOUR;
    let no_bar_left = vike_model::RefusalBacktestOrderId::NoBarLeftToFill.number().0;
    assert_eq!(
        drops(&core),
        [(CASE.symbol.to_string(), stop, no_bar_left, 2.0_f64.to_bits())],
        "the core: the last bar's reversal, one unit and the position, dropped"
    );
    assert_eq!(drops(&vector), drops(&core), "and the kernel lists the same row");
}

/// The number of the refusal an entry sized under one lot is refused with on the events (the tactics layer's).
fn below_lot() -> u64 {
    let below_lot = vike_tactics::refusals::RefusalTacticsOrder::SizeBelowLot {
        name: String::new(),
        size: String::new(),
        price: 0.0,
    };
    vike_errors::KeptError::from(below_lot.error_code()).id().0
}

/// The core's row of an entry refused for its size at the close of `bar`, as [`drops`] reads it: the tactics layer's
/// refusal, and no size (the core's denial keeps none: `NaN`, by its bits).
fn refused_below_lot(bar: usize) -> (String, i64, u64, u64) {
    (CASE.symbol.to_string(), START + (bar as i64 + 1) * HOUR, below_lot(), f64::NAN.to_bits())
}

/// `record`'s dropped orders, each row WHOLE and in the record's order: the instant it was judged at, its symbol,
/// its refusal (the id and its words' figures, a number by its bits) and the bits of its size and of its weight.
fn drop_rows(record: &TradingRecord) -> Vec<(i64, String, vike_errors::KeptError, u64, u64)> {
    let TradingRecordSource::Backtest(counts) = &record.source else {
        panic!("not a backtest's record: {:?}", record.source)
    };
    assert_eq!(counts.dropped.len(), counts.dropped_at.len(), "an instant a row");
    let rows = counts.dropped_at.iter().zip(&counts.dropped);
    rows.map(|(&at, d)| {
        (at, d.symbol.to_string(), d.reason.clone(), d.size.to_bits(), d.weight.to_bits())
    })
    .collect()
}

/// **Row 11**, a size under one lot. EQUAL: no order on either (the law gives no units, `[risk] lot_size` its step
/// on both), so no trade and the same flat curve, and a size of several lots is floored to the same whole number of
/// them; and the record's dropped orders, row for row and bit for bit: the core lists each entry the law refused
/// (the tactics layer's `size_below_lot`, one a signal that would open, at its bar's close, no size and no weight
/// kept), and the kernel, which sends none either, lists the same rows: the same refusal with the same name, size
/// and price in its words, the same instant, the same order.
#[test]
fn row_11_a_size_under_one_lot_sends_no_order() {
    let params = params("order_value = 1000.0", "");
    let under = Case { params: &params, tables: "[risk]\nlot_size = 1.0\n", ..CASE };
    let (vector, core) = both(&under);
    assert_eq!((vector.n_trades, core.n_trades), (0, 0), "a thirtieth of a unit is no lot");
    assert_eq!(
        drops(&core),
        [2, 11, 19, 23].map(refused_below_lot),
        "the core: each of the plan's four entries, refused for its size at its bar's close"
    );
    assert_eq!(drop_rows(&vector), drop_rows(&core), "and the kernel lists the same rows, whole");
    assert!(vector.equity_curve.iter().all(|e| *e == CASH), "nothing traded");
    assert_equity_alike("row 11", &vector, &core);

    let (vector, core) = both(&Case { tables: "[risk]\nlot_size = 0.01\n", ..under });
    assert_the_plans_trades("row 11, three lots", &vector);
    assert!(vector.trades.iter().all(|t| t.size == 0.03), "0.0333 floored to three lots of 0.01");
    assert_trades_alike("row 11, three lots", &vector, &core);
    assert_equity_alike("row 11, three lots", &vector, &core);
}

/// A long of one lot, then `second` (a plan's letter) signalled at a higher close, where the same money buys under
/// one lot, then a close. What both records must show: no order for `second`, so the long STANDS and the later close
/// alone ends it, every trade and equity point the same; and the one dropped order, the entry the law refused, the
/// core's row and the kernel's the same row, whole.
fn assert_a_signal_under_one_lot_leaves_the_long_standing(tag: &str, second: char) {
    // a long at one close and `second` signalled at a higher one, the lot step between the two quantities 1000 buys:
    // one lot at the long's close, under one at the later one
    let bars = lcg_bars(CASE.bars + 1, SEED);
    let (long, short) = (2..30)
        .flat_map(|long| (long + 3..long + 10).map(move |short| (long, short)))
        .find(|&(long, short)| bars[short].close > bars[long].close * 1.002)
        .expect("a close above an earlier one");
    let close = short + 4;
    let step = 1000.0 / ((bars[long].close + bars[short].close) / 2.0);
    let plan: String = (0..=close)
        .map(|bar| match bar {
            bar if bar == long => 'L',
            bar if bar == short => second,
            bar if bar == close => 'C',
            _ => '.',
        })
        .collect();
    let params = format!("plan = \"{plan}\"\nsize = {{ order_value = 1000.0 }}\n");
    let tables = format!("[risk]\nlot_size = {step:?}\n");
    let (vector, core) = both(&Case { params: &params, tables: &tables, ..CASE });

    let at = |bar: usize| START + bar as i64 * HOUR;
    let trades: Vec<(bool, i64, i64)> =
        vector.trades.iter().map(|t| (t.is_long, t.entry_timestamp, t.exit_timestamp)).collect();
    assert_eq!(
        trades,
        [(true, at(long + 1), at(close + 1))],
        "{tag}: the long of bar {long} stands through `{second}` signalled at bar {short}, to the close"
    );
    assert_trades_alike(tag, &vector, &core);
    assert_equity_alike(tag, &vector, &core);
    assert_eq!(
        drops(&core),
        [refused_below_lot(short)],
        "{tag}: the core: `{second}`, refused for its size at its bar's close"
    );
    assert_eq!(drop_rows(&vector), drop_rows(&core), "{tag}: the kernel lists the same row, whole");
}

/// **Row 11**, a REVERSAL whose new size is under one lot (the spec left it unrun). EQUAL: no order on either, so the
/// position STANDS (it is not closed), the later close alone ends it, and every trade and equity point is the same;
/// and, as in the row above, the one dropped order: the core lists the refused short, and the kernel the same row.
#[test]
fn row_11_a_reversal_under_one_lot_leaves_the_position_standing() {
    assert_a_signal_under_one_lot_leaves_the_long_standing("row 11, a reversal", 'S');
}

/// **Row 11**, the side ALREADY HELD signalled again at a size under one lot. EQUAL: no order on either, as row 5's
/// (a long of a lot or more signalled while long is no order and no row); but the core asks the sizing law before it
/// looks at the side held (`vike_tactics::Tactics::send_entry`), so it lists the refused long, and the kernel the
/// same row.
#[test]
fn row_11_the_side_already_held_under_one_lot_is_listed_as_the_core_lists_it() {
    assert_a_signal_under_one_lot_leaves_the_long_standing("row 11, the side held", 'L');
}

/// **Row 11** on the LAST bar. EQUAL: the one dropped order, the entry refused for its size (`size_below_lot`) at
/// the last bar's close: no order was sent, so the run's end finds none live and neither lists row 10's
/// `NoBarLeftToFill`.
#[test]
fn row_11_an_entry_under_one_lot_on_the_last_bar_is_listed_for_its_size() {
    let params =
        format!("plan = \"{}L\"\nsize = {{ order_value = 1000.0 }}\n", ".".repeat(CASE.bars));
    let (vector, core) =
        both(&Case { params: &params, tables: "[risk]\nlot_size = 1.0\n", ..CASE });
    assert_eq!(core.equity_timestamp.len(), CASE.bars + 1, "bar {} is the run's last", CASE.bars);
    assert_eq!(
        drops(&core),
        [refused_below_lot(CASE.bars)],
        "the core: the long, refused for its size at the last bar's close"
    );
    assert_eq!(drop_rows(&vector), drop_rows(&core), "and the kernel lists the same row, whole");
}

/// **Row 11**, more entries refused than the core keeps. EQUAL: the record's dropped orders, row for row and bit for
/// bit: the core lists its newest denials alone (`vike_execution::DENIED_ORDERS_KEPT` of them, the ONE number both
/// read; the oldest rolled off), the last bar's the newest, and the kernel the same rows; and each record says the
/// cut in a line of its data warnings, with the same two figures: how many it keeps and how many it denied.
#[test]
fn row_11_more_refused_entries_than_the_core_keeps_are_the_same_newest_rows() {
    // a long signalled every bar, each under one lot: every bar refuses one, the last too
    let params = "plan = \"L\"\nrepeat = true\nsize = { order_value = 1000.0 }\n";
    let (vector, core) = both(&Case { params, tables: "[risk]\nlot_size = 1.0\n", ..CASE });
    let (kept, total) = (DENIED_ORDERS_KEPT, CASE.bars + 1);
    assert!(total > kept, "the run refuses more entries than the core keeps");
    assert_eq!(core.equity_timestamp.len(), total, "a bar a refused entry");
    let newest: Vec<_> = (total - kept..total).map(refused_below_lot).collect();
    assert_eq!(drops(&core), newest, "the core: its newest denials, the last bar's the last");
    let total = total as u64;
    let says =
        |record: &TradingRecord, said: String| record.data_warnings.iter().any(|w| w.words == said);
    let core_says = NoteBacktestEvents::CoreDenialsTruncated { kept, total }.to_string();
    assert!(says(&core, core_says), "the core says its cut: {:?}", core.data_warnings);
    let kernel_says = NoteBacktestVectorized::DenialsTruncated { kept, total }.to_string();
    assert_eq!(
        (drop_rows(&vector), says(&vector, kernel_says)),
        (drop_rows(&core), true),
        "the kernel keeps the same rows, whole, and says the same cut: {:?}",
        vector.data_warnings
    );
}

/// **Row 12**, `[report] benchmark`. EQUAL: both records carry the benchmark, the same symbol's, the same numbers.
#[test]
fn row_12_the_benchmark_is_the_same_curve() {
    let params = params("order_units = 1.0", "");
    let case = Case { params: &params, tables: "[report]\nbenchmark = \"TESTUSDT\"\n", ..CASE };
    let (vector, core) = both(&case);
    let curve = |record: &TradingRecord| {
        let (of, curve) = record.benchmark_curve.clone().expect("the record carries the benchmark");
        (of, curve.iter().map(|point| point.to_bits()).collect::<Vec<_>>())
    };
    assert_eq!(curve(&vector).0, "TESTUSDT");
    assert_eq!(curve(&vector).1.len(), vector.equity_curve.len(), "a point an equity point");
    assert_eq!(curve(&vector), curve(&core));
}

/// What a route's REPORT carries of `record`'s closed-trade block, `case` run on `route`: the run's report stamped as
/// every door stamps it (`vike_backtest::run::report::stamp_run_report`), its list kept by the profile's one rule.
fn reported_block(case: &Case, route: Route, record: &TradingRecord) -> Option<serde_json::Value> {
    let profile = profile(&case.text(route));
    let periods = vike_backtest::run::report::periods_per_year(&profile);
    let report = vike_analytics::results::TradingResults::from_record(None, record, periods);
    let report = vike_backtest::run::report::stamp_run_report(&profile, record, report);
    report.closed_trades.map(|block| serde_json::to_value(block).expect("a block serializes"))
}

/// **The closed-trade block** (`report.closed_trades_statistics`, on by default), over [`PLAN`]'s four round trips, a reversal
/// among them, each charged a commission, so each row carries its share of two. EQUAL: the core's block, by bits:
/// the kernel's fills booked by the core route's own fold, every row, every statistic, the account's figures and the
/// buy-and-hold line. And each report keeps its trade LIST by the one rule (decision 0078's amendment of 2026-12-28):
/// with `[report] closed_trades_list = true` both list one row a round trip, the same rows; without it neither lists
/// one and both count them; with `closed_trades_statistics = false` neither has a block.
#[test]
fn row_14_the_closed_trade_block_is_the_cores_and_its_list_is_kept_by_the_one_rule() {
    for size in ["order_units = 1.0", "percent_of_equity = 10.0"] {
        let params = params(size, "commission = { percent = 0.05 }\n");
        for (tables, listed) in [("", false), ("[report]\nclosed_trades_list = true\n", true)] {
            let tag = format!("{size}, {tables:?}");
            let case = Case { params: &params, tables, ..CASE };
            let (vector, core) = both(&case);
            assert_the_plans_trades(&tag, &vector);
            assert_trades_alike(&tag, &vector, &core);
            let block =
                |record: &TradingRecord| record.closed_trades.as_ref().map(|b| b.trades.len());
            assert_eq!(block(&core), Some(4), "{tag}: the core's block, a row a round trip");
            assert_eq!(block(&vector), Some(4), "{tag}: the kernel's record carries the block");
            let bits = |record: &TradingRecord| {
                serde_json::to_value(&record.closed_trades).expect("serializes")
            };
            assert_eq!(bits(&vector), bits(&core), "{tag}: the kernel's block, then the core's");

            let (vector, core) = (
                reported_block(&case, Route::Vector, &vector),
                reported_block(&case, Route::Core, &core),
            );
            assert_eq!(vector, core, "{tag}: each report carries the same block");
            let block = vector.unwrap_or_else(|| panic!("{tag}: the report carries the block"));
            let rows = block["trades"].as_array().map(Vec::len);
            let count = block.get("trades_of").and_then(serde_json::Value::as_u64);
            if listed {
                assert_eq!((rows, count), (Some(4), None), "{tag}: the list, whole");
            } else {
                assert_eq!((rows, count), (Some(0), Some(4)), "{tag}: no list, every row counted");
            }
        }
    }
    let params = params("order_units = 1.0", "");
    let case =
        Case { params: &params, tables: "[report]\nclosed_trades_statistics = false\n", ..CASE };
    let (vector, core) = both(&case);
    assert!(
        core.closed_trades.is_none() && vector.closed_trades.is_none(),
        "not asked for: no block"
    );
}

/// **A vector run's closed-trade block, pinned to the bit**: [`PLAN`] repeated over 2,000 hours at 10% of equity, a
/// commission charged, the block's `Debug` (every f64 to the bit) hashed and held to the digest its base printed
/// before the block was built once, and still the core's, by bits. A digest that moves is a number of the report that
/// moved, never a pin to re-bless.
#[test]
fn a_vector_runs_closed_trade_block_is_its_bases_to_the_bit() {
    let params = format!(
        "{}repeat = true\n",
        params("percent_of_equity = 10.0", "commission = { percent = 0.05 }\n")
    );
    let case = Case { params: &params, bars: 2_000, ..CASE };
    let (vector, core) = both(&case);
    let block = |record: &TradingRecord| format!("{:?}", record.closed_trades);
    assert_eq!(block(&vector), block(&core), "the kernel's block is the core's");
    let rows = vector.closed_trades.as_ref().map_or(0, |b| b.trades.len());
    assert!(rows > 200, "the plan repeats: {rows} rows");
    let digest = vike_utility::fnv::fnv1a64_hex(block(&vector).as_bytes());
    // the base's (`62901dd611`, the block's code as on `8e65e2a95f`)
    assert_eq!(digest, "122954d0ec2b3cea", "the vector block's digest");
}
