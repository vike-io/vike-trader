//! The rules [`vike_user_research::StudyOutcome`] enforces, tested apart from the pipeline because
//! they are properties of the CONTRACT rather than of the scan.
//!
//! The one that matters most is the artifact name: it becomes a FILE NAME in a run directory the
//! caller creates, so a study must not be able to name a path the writer then has to defend
//! against. Refusing at the point of RECORDING keeps that check in one place instead of in every
//! consumer that ever writes a run out.

use std::assert_matches;
use std::sync::Arc;
use vike_model::SeriesOrigin;
use vike_model::Venue;

use vike_data::{
    ChainRow, CohortRow, ExecFillRow, HistoryStore, HistoryStoreError, HistoryStoreMemory,
    TimestampRange,
};
use vike_fills::costs::{commission_schedule_of, costs_of};
use vike_marketdata::{OptionKind, PerpMetric};
use vike_model::params::Params;
use vike_model::{Commission, CommissionSchedule, Contract, Costs, Instrument};
use vike_user_research::{
    MAX_ARTIFACT_NAME, StudyContext, StudyError, StudyOutcome, costs_of_recipe, valid_artifact_name,
};

#[test]
fn metrics_keep_emission_order_and_refuse_a_duplicate() {
    let mut out = StudyOutcome::new();
    out.metric("sharpe", 5.454).unwrap();
    out.metric("n_trades", 812.0).unwrap();
    let names: Vec<&str> = out.metrics().iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["sharpe", "n_trades"], "emission order, not sorted");
    assert_eq!(out.metric_value("sharpe"), Some(5.454));
    assert!(out.metric_value("nope").is_none());

    let err = out.metric("sharpe", 1.0).expect_err("two rows called sharpe are ambiguous");
    assert_matches!(err, StudyError::Study(ref m) if m.contains("sharpe"), "{err}");
}

/// A non-finite metric is ACCEPTED. A Sharpe over a fold that never traded is `NaN`, and
/// `vike_analytics::signal_backtest::neg_sharpe_mini_backtest` deliberately scores a degenerate
/// slice `INFINITY`; rounding either to zero here would be the `unwrap_or(0.0)` that turns a gap
/// into an observation.
#[test]
fn a_non_finite_metric_is_recorded_rather_than_rounded() {
    let mut out = StudyOutcome::new();
    out.metric("sharpe", f64::NAN).unwrap();
    out.metric("objective", f64::INFINITY).unwrap();
    assert!(out.metric_value("sharpe").unwrap().is_nan());
    assert_eq!(out.metric_value("objective"), Some(f64::INFINITY));
}

#[test]
fn an_artifact_name_that_is_not_a_safe_file_name_is_refused() {
    assert!(valid_artifact_name("per_rule.tsv").is_ok());
    assert!(valid_artifact_name("model.txt").is_ok());
    assert!(valid_artifact_name("report-2.html").is_ok());

    for bad in [
        "",
        "..",
        ".hidden",
        "../../secrets.env",
        "sub/dir.tsv",
        r"sub\dir.tsv",
        "with space.tsv",
        "naïve.tsv",
    ] {
        assert!(valid_artifact_name(bad).is_err(), "{bad:?} must be refused");
    }
    let too_long = "a".repeat(MAX_ARTIFACT_NAME + 1);
    assert!(valid_artifact_name(&too_long).is_err());
    assert!(valid_artifact_name(&"a".repeat(MAX_ARTIFACT_NAME)).is_ok());
}

#[test]
fn recording_a_bad_or_duplicate_artifact_is_an_error_naming_it() {
    let mut out = StudyOutcome::new();
    out.artifact("per_rule.tsv", "a\tb\n").unwrap();
    assert_eq!(out.artifacts().len(), 1);

    let dup = out.artifact("per_rule.tsv", "x").expect_err("two files cannot share a name");
    assert_matches!(dup, StudyError::Study(ref m) if m.contains("per_rule.tsv"), "{dup}");

    let bad = out.artifact("../escape.tsv", "x").expect_err("a traversal must not be recordable");
    assert_matches!(bad, StudyError::Study(ref m) if m.contains("escape"), "{bad}");
    assert_eq!(out.artifacts().len(), 1, "a refused artifact is not half-recorded");
}

// ---------------------------------------------------------------------------------------------
// the costs a study charges: the backtest's one cost type
// ---------------------------------------------------------------------------------------------

fn recipe(text: &str) -> toml::Value {
    toml::from_str(text).expect("a recipe")
}

/// A recipe's cost keys mean what a strategy's params mean: the same text read as a recipe and as a backtest's
/// params gives the same `Costs`, so a study charges what the backtest charges. No cost key is no cost, whatever
/// else the recipe holds.
#[test]
fn a_recipe_states_its_costs_in_the_backtests_grammar() {
    let none = costs_of_recipe(&recipe("venue = \"v\"\nsymbols = [\"A\"]\n[learner]\nsteps = 8\n"))
        .expect("no cost key");
    let free = Costs {
        commission: Commission::None,
        commission_set: false,
        slippage: None,
        slippage_set: false,
    };
    assert_eq!(none, free);
    for text in [
        "commission = { percent = 0.05 }",
        "commission = { per_contract = 0.5 }",
        "commission = { per_order = 1 }",
        "commission = { probability_scaled = 0.02 }",
        "slippage = { percent = 0.03 }",
        "slippage = { ticks = 2, tick_size = 0.01 }",
        "commission = { percent = 0.05 }\nslippage = { percent = 0.03 }\ncash = 10000.0",
    ] {
        let params: Params = toml::from_str(text).expect("params");
        let backtest = costs_of(&params, None, None).expect("the backtest reads it");
        assert_eq!(costs_of_recipe(&recipe(text)).expect("the study reads it"), backtest, "{text}");
    }
}

/// A study asks its HOST for the venue table's schedule of its symbol's kept row (`StudyContext::kept_commission_schedule`
/// over the table `StudyContext::with_commission_table` hands in, which finds the row): no kept row, or a store that
/// serves no list, is none; a context with no table refuses a symbol asked over a kept list rather than charge it none;
/// and a recipe's `commission`, an explicit zero included, wins over the row by the one law
/// (`vike_fills::costs::commission_schedule_of`).
#[test]
fn a_study_asks_its_host_for_its_kept_rows_commission_and_a_recipe_commission_wins() {
    const ROW: CommissionSchedule =
        CommissionSchedule::PercentMakerTaker { maker_bps: 2.0, taker_bps: 5.0 };
    // The host's lookup is the catalog's (`crates/vike-study-runner/src/study_run.rs`'s `kept_row_commission_schedule`);
    // this one reads the wire name, enough to tell the context hands the host its rows and the name asked.
    fn table(rows: &[Instrument], venue: &str, symbol: &str) -> Option<CommissionSchedule> {
        rows.iter().any(|r| r.venue.word() == venue && r.raw_symbol == symbol).then_some(ROW)
    }
    let row = Instrument::new(Venue::Binance, "BTCUSDT", "BTC", "USDT", Contract::CryptoSpot);
    let context = |rows: Option<Vec<Instrument>>| {
        let store = HistoryStoreMemory::new();
        if let Some(rows) = rows {
            store.serve_kept_instruments(rows);
        }
        StudyContext::new(Arc::new(store), TimestampRange::of(0, 1), "unused".into())
    };
    let held = context(Some(vec![row.clone()])).with_commission_table(table);
    assert_eq!(held.kept_commission_schedule("binance", "BTCUSDT").unwrap(), Some(ROW));
    assert_eq!(held.kept_commission_schedule("binance", "ETHUSDT").unwrap(), None, "no row");
    assert_eq!(held.kept_commission_schedule("bybit", "BTCUSDT").unwrap(), None, "another venue");
    let unlisted = context(None).with_commission_table(table);
    assert_eq!(unlisted.kept_commission_schedule("binance", "BTCUSDT").unwrap(), None, "no list");
    let untabled = context(Some(vec![row])).kept_commission_schedule("binance", "BTCUSDT");
    assert_matches!(
        untabled,
        Err(HistoryStoreError::Unsupported(ref m)) if m.contains("reads no venue commission table")
    );
    assert_eq!(context(None).kept_commission_schedule("binance", "BTCUSDT").unwrap(), None);

    let kept = held.kept_commission_schedule("binance", "BTCUSDT").unwrap();
    let law = |text: &str| {
        commission_schedule_of(Some(&costs_of_recipe(&recipe(text)).expect("a recipe")), kept)
    };
    let percent =
        |bps: f64| CommissionSchedule::PercentMakerTaker { maker_bps: bps, taker_bps: bps };
    assert_eq!(law("venue = \"binance\""), Some(ROW), "no recipe commission: the row");
    assert_eq!(law("commission = { percent = 0.05 }"), Some(percent(5.0)), "the recipe's");
    assert_eq!(law("commission = { percent = 0 }"), Some(percent(0.0)), "an explicit zero");
}

/// A `[stated_slippage]` table is a stated slippage (`impact_fit`'s `stated_slippage.toml`, pasted): charged as
/// stated with no slippage key, and replaced whole by a `slippage` key, which names its kind. A bad cost key and a
/// retired spelling are refused naming the recipe's key.
#[test]
fn a_recipe_states_a_slippage_table_and_is_refused_in_its_own_words() {
    let impact = "[stated_slippage]\nmodel = \"market_impact\"\nbase = 0.0002\nwindow = 5\n";
    let stated = costs_of_recipe(&recipe(impact)).expect("a stated market impact");
    let table = stated.slippage.expect("the stated table");
    assert_eq!(
        (table.model, table.base, table.window),
        (vike_model::SlippageModel::MarketImpact, Some(0.0002), Some(5))
    );
    assert!(!stated.slippage_set);

    let replaced = costs_of_recipe(&recipe(&format!("slippage = {{ percent = 0.01 }}\n{impact}")))
        .expect("a set slippage replaces the stated one");
    let table = replaced.slippage.expect("the set table");
    assert_eq!((table.model, replaced.slippage_set), (vike_model::SlippageModel::Percent, true));
    let bare = costs_of_recipe(&recipe(&format!("slippage = 0.01\n{impact}")))
        .expect_err("a retired bare slippage");
    assert_matches!(
        bare,
        StudyError::Study(ref m) if m.contains("recipe.slippage = { percent = 0.01 }")
            && !m.contains("strategy.params"),
        "{bare}"
    );
    let negative = costs_of_recipe(&recipe("commission = { percent = -1 }"))
        .expect_err("a negative commission");
    assert_matches!(
        negative,
        StudyError::Study(ref m) if m.contains("recipe.commission.percent must be a number >= 0"),
        "{negative}"
    );
    let unit = costs_of_recipe(&recipe("commission = { per_lot = 1 }"))
        .expect_err("a kind no grammar names");
    assert_matches!(unit, StudyError::Study(ref m) if m.contains("recipe.commission = { per_lot }"), "{unit}");
    let not_a_table =
        costs_of_recipe(&recipe("[stated_slippage]\nmodel = \"percent\"\nspeed = 2\n"))
            .expect_err("an unknown key of a slippage table");
    assert_matches!(not_a_table, StudyError::Study(ref m) if m.contains("[stated_slippage]"), "{not_a_table}");
}

// ---------------------------------------------------------------------------------------------
// the cohort read verb
// ---------------------------------------------------------------------------------------------

const VENUE: SeriesOrigin = SeriesOrigin::venue(Venue::Hyperliquid);

fn cohort_row(
    ts_ms: i64,
    axis: &str,
    cohort: &str,
    grading: &str,
    long: f64,
    total: f64,
) -> CohortRow {
    CohortRow {
        ts: ts_ms,
        asset: "BTC".into(),
        axis: axis.into(),
        cohort: cohort.into(),
        grading: grading.into(),
        label_basis: "point_in_time".into(),
        long_usd: long,
        total_usd: total,
    }
}

/// A context over a store seeded with `rows` for `(hyperliquid, BTC)`.
fn context_over(rows: &[CohortRow]) -> StudyContext {
    let store = HistoryStoreMemory::new();
    store
        .append_cohort(VENUE, "BTC", rows, Some("seed"))
        .expect("HistoryStoreMemory accepts the batch");
    StudyContext::new(Arc::new(store), TimestampRange::all(), std::env::temp_dir())
}

/// The verb forwards `scan_cohort`: what the store holds comes back, and the RANGE is the store's
/// own filter rather than something this crate re-implements.
#[test]
fn the_cohort_verb_forwards_the_store_read_and_its_range() {
    let rows = vec![
        cohort_row(1_000, "size", "Whale", "realized", 60.0, 100.0),
        cohort_row(2_000, "size", "Whale", "realized", 70.0, 100.0),
        cohort_row(3_000, "size", "Whale", "realized", 80.0, 100.0),
    ];
    let ctx = context_over(&rows);

    assert_eq!(ctx.cohort(VENUE, "BTC", TimestampRange::all()).unwrap(), rows);
    let mid = ctx.cohort(VENUE, "BTC", TimestampRange::of(2_000, 2_000)).unwrap();
    assert_eq!(mid.len(), 1);
    assert_eq!(mid[0].ts, 2_000);

    // A series the store does not hold is EMPTY, not an error — the ordinary uncollected state.
    assert!(ctx.cohort(VENUE, "ETH", TimestampRange::all()).unwrap().is_empty());
    assert!(
        ctx.cohort(SeriesOrigin::venue(Venue::Binance), "BTC", TimestampRange::all())
            .unwrap()
            .is_empty()
    );
}

/// ⚠ THE PROPERTY A STUDY MUST HANDLE, gated rather than only documented: `(venue, asset)` does
/// not identify a series here. One scan returns every axis, label, grading and label basis, and
/// the three gradings produce SHAPE-IDENTICAL rows over the same hour for the same asset — so a
/// study that sums whatever comes back reports one number over two tapes.
///
/// This test is the reason the verb passes rows through undiminished instead of filtering: the
/// four discriminating dimensions are all present on the returned rows, which is what makes the
/// study's own filter writable. A verb that quietly picked one grading would make the wrong answer
/// unobservable.
#[test]
fn one_scan_returns_every_axis_and_grading_so_the_study_must_filter() {
    let rows = vec![
        cohort_row(1_000, "size", "Whale", "realized", 60.0, 100.0),
        cohort_row(1_000, "pnl", "Smart", "realized", 10.0, 40.0),
        cohort_row(1_000, "pnl", "Smart", "unrealized", 30.0, 40.0),
    ];
    let ctx = context_over(&rows);
    let got = ctx.cohort(VENUE, "BTC", TimestampRange::of(1_000, 1_000)).unwrap();
    assert_eq!(got.len(), 3, "one hour, one asset, three rows — the panel is LONG");

    // Every dimension the path cannot carry is on the row, so a study can select on it.
    let pnl_realized: Vec<&CohortRow> =
        got.iter().filter(|r| r.axis == "pnl" && r.grading == "realized").collect();
    assert_eq!(pnl_realized.len(), 1);
    assert_eq!(pnl_realized[0].long_usd, 10.0);

    // ...and the aliasing hazard is real on this exact data: summing the pnl axis without the
    // grading filter double-counts one hour's cohort.
    let unfiltered: f64 = got.iter().filter(|r| r.axis == "pnl").map(|r| r.total_usd).sum();
    assert_eq!(unfiltered, 80.0, "40 of open interest reported as 80 — this is the wrong answer");
    assert_eq!(pnl_realized.iter().map(|r| r.total_usd).sum::<f64>(), 40.0);
}

/// The short side stays DERIVED across the crossing: the store carries `total`, and
/// `CohortRow::short_usd` is the one subtraction — never a stored third number that could disagree.
#[test]
fn the_short_side_is_derived_from_the_row_the_verb_returned() {
    let ctx = context_over(&[cohort_row(1_000, "size", "Whale", "realized", 60.0, 100.0)]);
    let got = ctx.cohort(VENUE, "BTC", TimestampRange::all()).unwrap();
    assert_eq!(got[0].short_usd(), 40.0);
}

// ---------------------------------------------------------------------------------------------
// the perp-metrics read verb
// ---------------------------------------------------------------------------------------------

/// A context over a store seeded with perp market-context rows for `(hyperliquid, BTC)`.
fn perp_context_over(rows: &[PerpMetric]) -> StudyContext {
    let store = HistoryStoreMemory::new();
    store
        .append_perp_metrics(VENUE, "BTC", rows, Some("seed-perp"))
        .expect("HistoryStoreMemory accepts the batch");
    StudyContext::new(Arc::new(store), TimestampRange::all(), std::env::temp_dir())
}

/// The verb forwards `scan_perp_metrics`: what the store holds comes back, and the RANGE is the
/// store's own filter rather than something this crate re-implements.
#[test]
fn the_perp_metrics_verb_forwards_the_store_read_and_its_range() {
    let premium = |ts: i64, p: f64| PerpMetric { ts, premium: Some(p), ..PerpMetric::default() };
    let rows = vec![premium(1_000, 0.000_335), premium(2_000, -0.000_623), premium(3_000, 0.0)];
    let ctx = perp_context_over(&rows);

    assert_eq!(ctx.perp_metrics(VENUE, "BTC", TimestampRange::all()).unwrap(), rows);
    let mid = ctx.perp_metrics(VENUE, "BTC", TimestampRange::of(2_000, 2_000)).unwrap();
    assert_eq!(mid.len(), 1);
    assert_eq!(mid[0].ts, 2_000);
    assert!(mid[0].premium.is_some_and(|p| p < 0.0), "a NEGATIVE premium survives the round trip");

    // A series the store does not hold is EMPTY, not an error — the ordinary uncollected state.
    assert!(ctx.perp_metrics(VENUE, "ETH", TimestampRange::all()).unwrap().is_empty());
    assert!(
        ctx.perp_metrics(SeriesOrigin::venue(Venue::Binance), "BTC", TimestampRange::all())
            .unwrap()
            .is_empty()
    );
}

// ---------------------------------------------------------------------------------------------
// the option-chain read verbs
// ---------------------------------------------------------------------------------------------

/// One call of `BTCUSDT` at `strike`, known at `ts`, its mark `mark`.
fn chain_row(ts: i64, strike: f64, mark: f64) -> ChainRow {
    ChainRow {
        ts,
        underlying: "BTCUSDT".into(),
        instrument: format!("BTC-231027-{strike}-C"),
        expiry_ms: 10_000,
        strike,
        kind: OptionKind::Call,
        bid: None,
        ask: Some(mark + 1.0),
        mark: Some(mark),
        iv: Some(0.6),
        open_interest: Some(1.0),
        volume: Some(0.0),
        delta: Some(0.5),
        gamma: Some(0.0001),
        theta: Some(-10.0),
        vega: Some(5.0),
    }
}

/// A context over two hourly snapshots of two calls, the second snapshot missing one of them.
fn chain_context() -> StudyContext {
    let store = HistoryStoreMemory::new();
    let first = [chain_row(3_599, 30_000.0, 100.0), chain_row(3_599, 33_000.0, 10.0)];
    let second = [chain_row(7_199, 30_000.0, 120.0)];
    store
        .append_chain_snapshot(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            &first,
            Some("seed-1"),
        )
        .unwrap();
    store
        .append_chain_snapshot(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            &second,
            Some("seed-2"),
        )
        .unwrap();
    StudyContext::new(Arc::new(store), TimestampRange::all(), std::env::temp_dir())
}

/// `chain` forwards the store's range scan, ts-ascending, an absent bid still absent.
#[test]
fn the_chain_verb_forwards_the_store_read_and_its_range() {
    let ctx = chain_context();
    let all =
        ctx.chain(SeriesOrigin::venue(Venue::Binance), "BTCUSDT", TimestampRange::all()).unwrap();
    assert_eq!(all.iter().map(|r| r.ts).collect::<Vec<_>>(), vec![3_599, 3_599, 7_199]);
    assert_eq!(all[0].bid, None);
    assert_eq!(
        ctx.chain(SeriesOrigin::venue(Venue::Binance), "BTCUSDT", TimestampRange::of(4_000, 8_000))
            .unwrap()
            .len(),
        1
    );
    assert!(
        ctx.chain(SeriesOrigin::venue(Venue::Binance), "ETHUSDT", TimestampRange::all())
            .unwrap()
            .is_empty()
    );
}

/// `chain_as_of` is POINT-IN-TIME: before the first snapshot nothing is known, between the two each
/// option answers its first row, and after the second each answers its LAST row inside the lookback.
/// A row stamped after the decision time never answers.
#[test]
fn the_chain_as_of_verb_never_reads_a_row_known_after_its_time() {
    let ctx = chain_context();
    assert!(
        ctx.chain_as_of(SeriesOrigin::venue(Venue::Binance), "BTCUSDT", 3_598, 10_000)
            .unwrap()
            .is_empty()
    );
    let between =
        ctx.chain_as_of(SeriesOrigin::venue(Venue::Binance), "BTCUSDT", 7_198, 10_000).unwrap();
    assert_eq!(
        between.iter().map(|r| (r.strike, r.mark)).collect::<Vec<_>>(),
        vec![(30_000.0, Some(100.0)), (33_000.0, Some(10.0))]
    );
    let after =
        ctx.chain_as_of(SeriesOrigin::venue(Venue::Binance), "BTCUSDT", 7_199, 10_000).unwrap();
    assert_eq!(
        after.iter().map(|r| (r.strike, r.mark)).collect::<Vec<_>>(),
        vec![(30_000.0, Some(120.0)), (33_000.0, Some(10.0))]
    );
    let narrow =
        ctx.chain_as_of(SeriesOrigin::venue(Venue::Binance), "BTCUSDT", 7_199, 1_000).unwrap();
    assert_eq!(narrow.len(), 1, "the lookback drops an option not seen inside it");
}

const HOUR: i64 = 3_600_000;

/// One account fill of `trade_id` at `ts`, a commission of 1 USD stated with it.
fn account_fill(trade_id: &str, ts: i64) -> ExecFillRow {
    ExecFillRow {
        ts,
        trade_id: trade_id.into(),
        order_client_id: format!("c-{trade_id}"),
        venue: "ibkr".into(),
        symbol: "AAPL".into(),
        side: 1,
        qty: 10.0,
        px: 200.0,
        commission: 1.0,
        mark_price: None,
        liquidity_side: String::new(),
        commission_asset: "USD".into(),
        venue_order_id: None,
        account: None,
        position_side: None,
        corrects_trade_id: None,
        correction_seq: None,
        mount_id: None,
        received_ms: None,
        ownership: None,
        journal_sequence: None,
        journal_generation: None,
        quote_currency: None,
        account_per_quote: None,
    }
}

/// The venue's later statement of `fill`'s commission, `extra` over it, as the materializer writes it: stamped
/// at the FILL's time, received at `received_ms`.
fn commission_correction(fill: &ExecFillRow, extra: f64, received_ms: i64) -> ExecFillRow {
    let revision = vike_data::exec_log::CommissionCorrectionFields {
        corrects_trade_id: fill.trade_id.as_str().into(),
        order_client_id: &fill.order_client_id,
        venue: &fill.venue,
        symbol: &fill.symbol,
        ts: fill.ts,
        price: fill.px,
        commission: extra,
        commission_asset: "USD",
    };
    ExecFillRow::commission_correction_row(revision, 1, received_ms, None, None)
}

/// **A study never folds a commission its read's end did not know** (the lookahead review's finding 10): a fill
/// at 10:00 whose commission the venue revises at 18:00. The correction row is stamped at its FILL's
/// time, so the range alone handed it to a read ending at 12:00. A correction written before its row
/// carried a receipt time (`t2`'s) is never known early, and a read with no end knows every one.
#[test]
fn a_commission_correction_received_after_the_read_ends_is_not_folded() {
    let (revised, old) = (account_fill("t1", 10 * HOUR), account_fill("t2", 11 * HOUR));
    let rows = [
        revised.clone(),
        commission_correction(&revised, 0.5, 18 * HOUR),
        old.clone(),
        ExecFillRow { received_ms: None, ..commission_correction(&old, 0.25, 0) },
    ];
    let store = HistoryStoreMemory::new();
    store.append_exec_fills(SeriesOrigin::venue(Venue::Ibkr), "AAPL", &rows, Some("seed")).unwrap();
    let ctx = StudyContext::new(Arc::new(store), TimestampRange::all(), std::env::temp_dir());
    let fees = |range: TimestampRange| -> Vec<f64> {
        let rows = ctx.execution_fills(SeriesOrigin::venue(Venue::Ibkr), "AAPL", range).unwrap();
        ExecFillRow::fill_events(&rows).iter().map(|f| f.commission).collect()
    };
    let through = |end: i64| TimestampRange { start: None, end: Some(end) };
    assert_eq!(fees(through(12 * HOUR)), [1.0, 1.0], "the commissions stated with the fills");
    assert_eq!(
        fees(through(18 * HOUR)),
        [1.5, 1.0],
        "the revision, from the instant it was received"
    );
    assert_eq!(fees(through(19 * HOUR)), [1.5, 1.0], "an unknown receipt is never known");
    assert_eq!(
        fees(TimestampRange::all()),
        [1.5, 1.25],
        "a read with no end knows every correction"
    );
}

/// **A study reads one execution as ONE row** (until 2026-12-20 `execution_fills` handed out the raw rows). The store
/// keeps every copy it was handed: `t1` journaled twice by the stream (a refused repeat delivery is journaled too),
/// `t2` from before the stream beside its stream twin, `t3` from before the stream alone. The read keeps what
/// `ExecFillRow::superseded` keeps, the first stream row of each execution, as every other reader of the fills does.
#[test]
fn an_execution_the_store_holds_twice_reaches_a_study_once() {
    let stream = |fill: ExecFillRow, sequence: i64| ExecFillRow {
        ownership: Some(vike_data::exec_log::OWNERSHIP_OURS.into()),
        journal_generation: Some(1),
        journal_sequence: Some(sequence),
        ..fill
    };
    let (t1, t2, t3) = (
        account_fill("t1", 10 * HOUR),
        account_fill("t2", 11 * HOUR),
        account_fill("t3", 12 * HOUR),
    );
    let rows = [stream(t1.clone(), 50), stream(t1, 10), t2.clone(), stream(t2, 20), t3];
    let store = HistoryStoreMemory::new();
    store.append_exec_fills(SeriesOrigin::venue(Venue::Ibkr), "AAPL", &rows, Some("seed")).unwrap();
    let ctx = StudyContext::new(Arc::new(store), TimestampRange::all(), std::env::temp_dir());
    let read = ctx
        .execution_fills(SeriesOrigin::venue(Venue::Ibkr), "AAPL", TimestampRange::all())
        .unwrap();
    let kept: Vec<(&str, Option<i64>)> =
        read.iter().map(|r| (r.trade_id.as_str(), r.journal_sequence)).collect();
    assert_eq!(kept, [("t1", Some(10)), ("t2", Some(20)), ("t3", None)], "each execution once");
}

/// The host-side refusals print as ONE sentence: a string continuation, not an embedded newline and
/// a run of indentation (`NoSim` once carried a literal `\n` where `NoLearner` had a `\`).
#[test]
fn the_host_refusals_display_as_one_line() {
    for e in [StudyError::NoLearner("x".into()), StudyError::NoSim("x".into())] {
        let text = e.to_string();
        assert!(!text.contains('\n'), "{text:?}");
        assert!(!text.contains("  "), "{text:?}");
    }
}

/// A store read failure travels as itself, so a caller can tell a query fault from an I/O one
/// without parsing a sentence — and `?` works inside a study body because of the `From` impl.
#[test]
fn a_store_error_converts_and_keeps_its_source() {
    let e: StudyError = vike_data::HistoryStoreError::Io("disk went away".into()).into();
    assert_matches!(e, StudyError::Data(_));
    assert!(e.to_string().contains("disk went away"), "{e}");
    assert!(std::error::Error::source(&e).is_some(), "the HistoryStoreError stays reachable");
    assert!(std::error::Error::source(&StudyError::Study("x".into())).is_none());
}

/// **The known part of a study's report** (backtesthub protocol 10's unified typed report): a best point and top
/// points with one name list, catalog metrics by id, notes in the author's words. A point is refused where it would
/// make the report ambiguous (other params than the first point's, a param or a metric twice); a second best and a
/// catalog metric given again replace what they set. A non-finite number is recorded as itself.
#[test]
fn the_known_part_keeps_one_name_list_and_refuses_what_is_ambiguous() {
    use vike_analytics::metric_catalog::MetricId;
    use vike_user_research::StudyPoint;
    let point = |fast: i64, sharpe: f64| {
        StudyPoint::new().param("fast", fast).param("slow", 20_i64).metric(MetricId::Sharpe, sharpe)
    };
    let mut out = StudyOutcome::new();
    out.best(point(5, 1.5).score(1.5)).unwrap();
    out.top(point(5, 1.5)).unwrap();
    out.top(point(9, f64::NAN)).unwrap();
    out.catalog_metric(MetricId::TotalReturn, 0.031);
    out.catalog_metric(MetricId::MaxDrawdown, f64::INFINITY);
    out.note("two folds never traded");
    assert_eq!(out.best_point().and_then(StudyPoint::scored), Some(1.5));
    assert_eq!(out.top_points().len(), 2);
    assert!(out.top_points()[1].metrics()[0].1.is_nan(), "a NaN is recorded as itself");
    assert_eq!(out.catalog_metrics()[1], (MetricId::MaxDrawdown, f64::INFINITY));
    assert_eq!(out.notes(), ["two folds never traded"]);
    assert!(out.metrics().is_empty(), "the named numbers are apart");

    let refused = |e: StudyError, word: &str| {
        assert_matches!(e, StudyError::Study(ref m) if m.contains(word), "{e}");
    };
    refused(out.top(StudyPoint::new().param("slow", 20_i64)).unwrap_err(), "same params");
    refused(out.best(point(1, 0.0).param("fast", 2_i64)).unwrap_err(), "twice");
    refused(out.top(point(1, 0.0).metric(MetricId::Sharpe, 2.0)).unwrap_err(), "twice");
    assert_eq!(out.top_points().len(), 2, "a refused point is not recorded");
    assert_eq!(
        out.best_point().and_then(StudyPoint::scored),
        Some(1.5),
        "nor does it replace the best"
    );
    out.best(point(7, 2.0)).unwrap();
    assert_eq!(
        out.best_point().map(|p| p.params()[0].1.clone()),
        Some(7_i64.into()),
        "a second best replaces it"
    );
    out.catalog_metric(MetricId::TotalReturn, 0.05);
    assert_eq!(
        out.catalog_metrics()[0],
        (MetricId::TotalReturn, 0.05),
        "a catalog metric given again is replaced"
    );
    assert_eq!(out.catalog_metrics().len(), 2);
}
