//! The strategy's commission and slippage through a run (the owner's ruling of 2026-11-18, decision 0269's
//! addendum): two strategy PARAMETERS, each defaulting to what the strategy states; with neither, the commission
//! is each symbol's venue table by its KEPT row, else none (the owner's law of 2026-12-25), and the slippage none;
//! the run-level keys they replaced refused in words.

use std::sync::Arc;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::interval::TimeUnit;
use vike_model::SeriesOrigin;
use vike_model::Venue;

use vike_data::HistoryStoreMemory;
use vike_marketdata::Bar;
use vike_marketdata::test_support::{flat_bar_zero_volume, quote};
use vike_model::test_support::instruments::perp;
use vike_model::{
    CommissionSchedule, Contract, Instrument, InstrumentNaming, Margining, OrderBroker,
    OrderPlacement, ProfileEngineSlippage, SlippageModel, Strategy,
};
use vike_simulator::OrderBrokerSimulator;
use vike_store::HistoryStoreDataFusion;

use super::*;
use crate::run::strategy_builder::StrategyBuilder;
use vike_model::SymbolId;

/// A UTC midnight.
const S: i64 = 19_675 * 86_400_000;
const MINUTE: i64 = 60_000;

/// One contract in on the first bar and out on the third, stating `fee` and `slippage`.
struct RoundTrip {
    commission: Option<CommissionSchedule>,
    slippage: Option<ProfileEngineSlippage>,
}

impl Strategy<OrderBrokerSimulator> for RoundTrip {
    fn commission_stated(&self) -> Option<CommissionSchedule> {
        self.commission
    }
    fn stated_slippage(&self) -> Option<ProfileEngineSlippage> {
        self.slippage.clone()
    }
    fn on_bar(&mut self, broker: &mut OrderBrokerSimulator, bar: &Bar) {
        let side = match (bar.timestamp - S) / MINUTE {
            0 => 1,
            2 => -1,
            _ => return,
        };
        broker.place(SymbolId::OWN, "", side, 1.0, OrderPlacement::Market, false);
    }
}

fn store() -> Arc<HistoryStoreMemory> {
    store_of(&["BTCUSDT"])
}

/// A store of six flat one-minute bars at 100 of each of binance's `symbols`.
fn store_of(symbols: &[&str]) -> Arc<HistoryStoreMemory> {
    let s = HistoryStoreMemory::new();
    let bar = |i: i64| Bar {
        timestamp: S + i * MINUTE,
        open: 100.0,
        high: 100.0,
        low: 100.0,
        close: 100.0,
        volume: 1.0,
        symbol: None,
    };
    let bars: Vec<Bar> = (0..6).map(bar).collect();
    for symbol in symbols {
        s.append_bars(
            SeriesOrigin::venue(Venue::Binance),
            symbol,
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &bars,
            None,
        )
        .unwrap();
    }
    Arc::new(s)
}

/// The profile text of a six-minute run, the tables `engine` after its `[run]` and `[strategy.params]` holding
/// `params`.
fn profile_text(engine: &str, params: &str) -> String {
    profile_text_over(&["BTCUSDT"], engine, params)
}

/// [`profile_text`] over binance's `symbols`.
fn profile_text_over(symbols: &[&str], engine: &str, params: &str) -> String {
    let symbols = symbols.iter().map(|s| format!("{s:?}")).collect::<Vec<_>>().join(", ");
    format!(
        "[data]\nkind = \"bar\"\nvenue = \"binance\"\nsymbols = [{symbols}]\ninterval = \"1m\"\n\
         from = \"{S}\"\nto = \"{}\"\n[account]\ninitial_capital = 10000.0\n\n[run]\nattach_funding = false\n{engine}\n\n\
         [strategy]\nfile = \"other/round_trip.rs\"\n[strategy.params]\n{params}\n",
        S + 6 * MINUTE - 1
    )
}

/// A six-minute run of [`RoundTrip`] stating `fee` and `slippage`, its `[strategy.params]` holding `params`.
fn profile(
    params: &str,
    commission: Option<CommissionSchedule>,
    slippage: Option<ProfileEngineSlippage>,
) -> ProfileBacktest {
    profile_over(&["BTCUSDT"], params, commission, slippage)
}

/// [`profile`] over binance's `symbols`.
fn profile_over(
    symbols: &[&str],
    params: &str,
    commission: Option<CommissionSchedule>,
    slippage: Option<ProfileEngineSlippage>,
) -> ProfileBacktest {
    let toml = profile_text_over(symbols, "", params);
    let mut p = ProfileBacktest::from_toml_str(&toml)
        .unwrap_or_else(|e| panic!("{e}\n{toml}"))
        .with_stand_in(vike_strategy_lab::stand_in);
    p.strategy.as_mut().unwrap().builder = Some(StrategyBuilder::new(move |_| {
        Ok(Box::new(RoundTrip { commission, slippage: slippage.clone() }))
    }));
    p
}

fn run(p: &ProfileBacktest) -> TradingRecord {
    run_backtest(p, store()).expect("the round trip runs")
}

/// The stamp's words for what the run charged: `(fees, slippage)`.
fn charged(p: &ProfileBacktest) -> (String, String) {
    let stamp = crate::run::report::realism_stamp(p);
    let c = stamp.charged.expect("a stamp says what it charged");
    (c.commissions, c.slippage)
}

/// `per_contract(0.05)` as a rule states it (`vike_model::Commission::schedule`).
const PER_CONTRACT: CommissionSchedule =
    CommissionSchedule::PerShareWithFloor { per_share: 0.05, min: 0.0, max_percent: 0.0 };

/// Two ticks of 0.25, as a rule states them (`vike_model::Slippage::table`).
fn two_ticks() -> ProfileEngineSlippage {
    ProfileEngineSlippage {
        model: SlippageModel::Ticks,
        value: None,
        ticks: Some(2.0),
        tick: Some(0.25),
        base: None,
        exec_time: None,
        window: None,
        gamma: None,
        eta: None,
    }
}

/// **Nothing stated, nothing set, no kept list: no commission and no slippage**: the store serves no kept list, so
/// no row reaches the venue's table; the round trip at 100 in and 100 out ends where it began, and the stamp says
/// every fill was free.
#[test]
fn a_strategy_stating_no_costs_pays_none() {
    let p = profile("", None, None);
    let result = run(&p);
    assert_eq!(result.commissions_paid, 0.0, "no kept row, no table");
    assert_eq!(result.final_equity, 10_000.0);
    assert_eq!(charged(&p), ("none".to_string(), "none".to_string()));
    let stamp = crate::run::report::realism_stamp(&p);
    assert!(stamp.charged_nothing.is_some(), "every fill was free");
}

/// **What the strategy states is its params' default**: 0.05 a contract is 0.10 a round trip, two ticks of
/// 0.25 a fill are one point (100.50 in, 99.50 out), and the stamp says whose.
#[test]
fn a_stated_commission_and_slippage_are_charged() {
    let commission = profile("", Some(PER_CONTRACT), None);
    let paid = run(&commission).commissions_paid;
    assert!((paid - 0.10).abs() < 1e-12, "a round trip paid {paid}");
    assert_eq!(charged(&commission).0, "0.05 per contract (the strategy's own)");

    let slipped = profile("", None, Some(two_ticks()));
    assert_eq!(run(&slipped).final_equity, 9_999.0, "in at 100.50, out at 99.50");
    assert_eq!(charged(&slipped).1, "2 ticks of 0.25 a fill (the strategy's own)");
}

/// **A param the user sets wins**, naming its kind (the trading-names step 2: one kind key in a table): zero
/// is zero; `{ per_contract = 0.1 }` is 0.1 a contract; `{ ticks = 1 }` with no `tick_size` takes the stated
/// tick (one tick of 0.25); a percent is a percent (0.05% of a 100 fill is 0.05).
#[test]
fn a_cost_param_the_user_sets_wins_over_the_stated_one() {
    let zero = profile(
        "commission = { percent = 0 }\nslippage = { percent = 0 }",
        Some(PER_CONTRACT),
        Some(two_ticks()),
    );
    let free = run(&zero);
    assert_eq!((free.commissions_paid, free.final_equity), (0.0, 10_000.0), "zero wins");

    let amount = profile(
        "commission = { per_contract = 0.1 }\nslippage = { ticks = 1 }",
        Some(PER_CONTRACT),
        Some(two_ticks()),
    );
    let paid = run(&amount);
    assert!(
        (paid.commissions_paid - 0.20).abs() < 1e-12,
        "0.1 a contract: {}",
        paid.commissions_paid
    );
    assert!((paid.final_equity + paid.commissions_paid - 9_999.5).abs() < 1e-9, "one tick a fill");
    assert_eq!(
        charged(&amount),
        (
            "0.1 per contract (strategy.params)".to_string(),
            "1 ticks of 0.25 a fill (strategy.params)".to_string()
        )
    );

    let percent =
        profile("commission = { percent = 0.05 }\nslippage = { percent = 0.5 }", None, None);
    let paid = run(&percent);
    assert!(
        (paid.commissions_paid - 0.10).abs() < 1e-9,
        "0.05% of 100.5 and of 99.5: {}",
        paid.commissions_paid
    );
    assert!(
        (paid.final_equity + paid.commissions_paid - 9_999.0).abs() < 1e-9,
        "0.5% of 100 a fill"
    );
}

/// A cost param the run cannot read is refused in words naming it, and a retired spelling (a bare amount,
/// `commission_unit`, `slippage_unit`, `slippage_tick`) with its new form written out, the unit it named kept.
#[test]
fn a_cost_param_of_the_wrong_kind_is_refused() {
    for (params, words) in [
        (
            "commission = { percent = -1 }",
            "strategy.params.commission.percent must be a number >= 0",
        ),
        ("commission = { bps = 1 }", "strategy.params.commission = { bps } names no one kind"),
        ("slippage = { ticks = 2 }", "needs tick_size, the price of one tick"),
        ("slippage = \"two\"", "strategy.params.slippage is a table of one kind"),
        (
            "commission = 0.05",
            "strategy.params.commission = 0.05 is no longer read: write strategy.params.commission = \
             { percent = 0.05 }",
        ),
        (
            "commission = 0.5\ncommission_unit = \"per_contract\"",
            "write strategy.params.commission = { per_contract = 0.5 }",
        ),
        (
            "slippage = 2\nslippage_unit = \"ticks\"\nslippage_tick = 0.25",
            "write strategy.params.slippage = { ticks = 2, tick_size = 0.25 }",
        ),
    ] {
        let err = run_backtest(&profile(params, None, None), store())
            .expect_err("a bad cost param is refused")
            .to_string();
        assert!(err.contains(words), "{params}: {err}");
    }
}

/// Every cost sentence offers the model's unit words (`CommissionUnit::WORDS`, `SlippageUnit::WORDS`),
/// in order. Each sentence says what every unit word MEANS beside it, so it cannot be rendered from the
/// roster without rewording: this holds the words to the roster instead.
#[test]
fn every_cost_sentence_names_the_models_unit_words() {
    fn names_in_order(text: &str, words: &[String]) -> bool {
        let mut at = 0;
        words.iter().all(|w| match text[at..].find(w.as_str()) {
            Some(i) => {
                at += i + w.len();
                true
            }
            None => false,
        })
    }
    let commission: Vec<&str> = vike_model::CommissionUnit::WORDS.iter().map(|(w, _)| *w).collect();
    let slippage: Vec<&str> = vike_model::SlippageUnit::WORDS.iter().map(|(w, _)| *w).collect();
    let bare = |words: &[&str]| words.iter().map(|w| (*w).to_string()).collect::<Vec<_>>();
    let refusal = |params: &str| {
        run_backtest(&profile(params, None, None), store()).expect_err("refused").to_string()
    };
    for (text, words) in [
        (crate::run::costs::COMMISSION_NOW.to_string(), bare(&commission)),
        (crate::run::costs::SLIPPAGE_NOW.to_string(), bare(&slippage)),
        (refusal("commission = { bps = 1 }"), bare(&commission)),
        (refusal("slippage = { pips = 1 }"), bare(&slippage)),
    ] {
        assert!(names_in_order(&text, &words), "{words:?} not named in order: {text}");
    }
}

/// **A sweep over a cost param is no one cost**: a grid over `commission.percent`, with no base commission and a
/// strategy stating none, is stamped `varies by point (axis: commission)` in the key and in words, and
/// never `charged_nothing`; the slippage it does not sweep keeps its own word.
#[test]
fn a_sweep_over_commission_is_not_stamped_free() {
    let p = profile("\n[paramscan]\ncommission.percent = [0, 0.05, 0.1]", None, None);
    let stamp = crate::run::report::realism_stamp(&p);
    let varies = "varies by point (axis: commission)";
    assert_eq!(stamp.get("strategy.params.commission"), Some(varies));
    assert_eq!(charged(&p), (varies.to_string(), "none".to_string()));
    assert!(stamp.charged_nothing.is_none(), "a swept commission is never free: {stamp:?}");
}

/// **The run-level cost keys are refused in words naming the param** (the owner's ruling of 2026-11-18:
/// one path, no alias, nothing mapped).
#[test]
fn the_run_level_cost_keys_are_refused_naming_the_param() {
    for engine in [
        "fee_rate = 0.001",
        "fee = { kind = \"free\" }",
        "[engine.fee]\nkind = \"venue\"\nvenue = \"binance\"",
        "slippage = 0.0005",
        "[engine.slippage]\nmodel = \"ticks\"\nticks = 1.0\ntick = 0.25",
        "[engine.impact]\nmodel = \"almgren\"",
    ] {
        // The retired keys were `[engine]`'s: a bare one is written under that table.
        let table = if engine.starts_with('[') {
            engine.to_string()
        } else {
            format!("[engine]\n{engine}")
        };
        let err = ProfileBacktest::from_toml_str(&profile_text(&table, ""))
            .expect_err("a run-level cost key is refused")
            .to_string();
        let names = if engine.contains("slippage") || engine.contains("impact") {
            "slippage is a strategy parameter now"
        } else {
            "commission is a strategy parameter now"
        };
        assert!(err.contains(names) && err.contains("--set strategy.params."), "{engine}: {err}");
    }
}

/// binance's spot pair and its perpetual of one coin, each named as the datahub's write stores a kept row (decision
/// 0290): the venue's table prices the spot pair at its spot row and the perpetual at its futures row.
fn binance_rows() -> Vec<Instrument> {
    let row = |symbol: &str, contract: Contract| Instrument {
        naming: Some(InstrumentNaming::User(symbol.to_string())),
        ..Instrument::new(Venue::Binance, symbol, "BTC", "USDT", contract)
    };
    vec![row("BTCUSDT", Contract::CryptoSpot), row("BTCUSDT.P", perp(Margining::Linear, "USDT"))]
}

/// The table's schedule for binance's row of `symbol` (`vike_venues::commission_schedule_for_row`).
fn table_row(symbol: &str) -> CommissionSchedule {
    let rows = binance_rows();
    let row = rows.iter().find(|r| r.raw_symbol == symbol).expect("a binance row");
    vike_venues::commission_schedule_for_row(row)
}

/// What `schedule` charges a market (taker) fill of one contract at 100.
fn taker_at_100(schedule: CommissionSchedule) -> f64 {
    100.0 * schedule.maker_taker_rates().1
}

/// The bar run of `p` over binance's `symbols`, its store serving `rows` as the datahub's kept lists (`None`: a store
/// that serves none), its rows read as a door reads them, through the run's OWN store
/// (`ProfileBacktest::read_kept_rows`); with the engine params the run is built with.
fn run_kept(
    mut p: ProfileBacktest,
    symbols: &[&str],
    rows: Option<Vec<Instrument>>,
) -> (TradingRecord, StrategyEngineConfig) {
    let memory = store_of(symbols);
    if let Some(rows) = rows {
        memory.serve_kept_instruments(rows);
    }
    p.read_kept_rows(memory.as_ref()).expect("the kept rows read");
    let store: Arc<dyn HistoryStore + Send + Sync> = memory;
    let costs = crate::run::costs::run_costs(&p).expect("the run's costs");
    let params = bar_engine_params(&p, &store, &Arc::default(), &costs).expect("the engine params");
    (run_backtest(&p, store).expect("the run"), params)
}

/// **T3: a run that states no commission pays the venue's table by its symbol's KEPT row** (the owner's law of
/// 2026-12-25): the perpetual's round trip pays its futures row's taker rate on each fill, handed the engine as that
/// slot's `fee_schedules` entry; a stated zero is a statement (nothing listed, nothing paid); and over a store that
/// serves no kept list the run is today's, free. The row comes through the run's own store read: this process holds
/// no kept list of its own, so a lookup of the process's list (`vike_catalog::kept_row_of`, which a backtesthub and
/// its sandboxed child never install) would charge nothing here and fail this test.
#[test]
fn a_run_stating_no_commission_pays_its_kept_rows_table() {
    assert!(vike_catalog::kept_list("binance").is_none(), "no process-wide list in this test");
    let perp_row = table_row("BTCUSDT.P");
    let symbols = ["BTCUSDT.P"];
    let (charged, params) =
        run_kept(profile_over(&symbols, "", None, None), &symbols, Some(binance_rows()));
    assert_eq!(params.fee_schedules, [("BTCUSDT.P".to_string(), perp_row)]);
    assert_eq!(params.commission_schedule, None, "the table is never the run's own schedule");
    let want = 2.0 * taker_at_100(perp_row);
    assert!(want > 0.0, "the perpetual's row charges");
    let paid = charged.commissions_paid;
    assert!((paid - want).abs() < 1e-12, "paid {paid}, want {want}");
    assert!(
        (charged.final_equity - (10_000.0 - want)).abs() < 1e-9,
        "the commission is the round trip's only cost: {}",
        charged.final_equity
    );

    let zero = profile_over(&symbols, "commission = { percent = 0 }", None, None);
    let (free, params) = run_kept(zero, &symbols, Some(binance_rows()));
    assert!(params.fee_schedules.is_empty(), "a stated zero reads no row");
    assert_eq!((free.commissions_paid, free.final_equity), (0.0, 10_000.0));

    let (unlisted, params) = run_kept(profile_over(&symbols, "", None, None), &symbols, None);
    assert!(params.fee_schedules.is_empty(), "no list served, no row");
    assert_eq!((unlisted.commissions_paid, unlisted.final_equity), (0.0, 10_000.0), "today's run");
    assert!(
        !unlisted.data_warnings.iter().any(|w| w.words.contains("commission table")),
        "a store that serves no list warns nothing: {:?}",
        unlisted.data_warnings
    );
}

/// **T4: the tick arm charges the same table rows** as the bar arm: a buy of 10 perpetual contracts at the quote of
/// 100 pays the row's taker rate, a stated zero pays nothing, and a run with no row pays nothing.
#[test]
fn the_tick_arm_charges_the_kept_rows_table_too() {
    let symbol = "BTCUSDT.P";
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());
    let venue = SeriesOrigin::venue(Venue::Binance);
    let bars: Vec<_> = (0..12).map(|i| flat_bar_zero_volume(i * 1000, 100.0)).collect();
    let day = BarInterval::Time { count: 1, unit: TimeUnit::Day };
    store.append_bars(venue, symbol, day, &bars, None).unwrap();
    let quotes: Vec<_> = (0..12).map(|i| quote(i * 1000, 100.0, 100.0)).collect();
    store.append_quotes(venue, symbol, &quotes, None).unwrap();
    let store: Arc<dyn HistoryStore + Send + Sync> = store;
    let paid = |params: &str, rows: Option<Vec<Instrument>>| {
        let text = format!(
            "[data]\nvenue = \"binance\"\nsymbols = [\"{symbol}\"]\nkind = \"tick\"\ninterval = \"1d\"\n\
             from = \"0\"\nto = \"100000\"\n[account]\ninitial_capital = 1000000.0\n\n[strategy]\n\
             file = \"trend/buy_hold.rs\"\n[strategy.params]\nsize = {{ order_units = 10.0 }}\n\
             symbol = \"{symbol}\"\n{params}\n"
        );
        let mut p = ProfileBacktest::from_toml_str(&text)
            .unwrap_or_else(|e| panic!("{e}\n{text}"))
            .with_stand_in(vike_strategy_lab::stand_in);
        p.hold_kept_rows(Ok(rows), Ok(None)).expect("the rows held");
        run_backtest(&p, Arc::clone(&store)).expect("the tick run").commissions_paid
    };
    let want = 10.0 * taker_at_100(table_row(symbol));
    let charged = paid("", Some(binance_rows()));
    assert!(want > 0.0 && (charged - want).abs() < 1e-12, "paid {charged}, want {want}");
    assert_eq!(paid("commission = { percent = 0 }", Some(binance_rows())), 0.0, "a stated zero");
    assert_eq!(paid("", None), 0.0, "no list served, no row");
}

/// One contract of EVERY symbol of the run in on the first minute and out on the third, once a minute however many
/// symbols' bars the minute brings ([`RoundTrip`] trades the mount's own symbol, the first, alone).
struct RoundTripEach {
    last: i64,
}

impl Strategy<OrderBrokerSimulator> for RoundTripEach {
    fn on_bar(&mut self, broker: &mut OrderBrokerSimulator, bar: &Bar) {
        if std::mem::replace(&mut self.last, bar.timestamp) == bar.timestamp {
            return;
        }
        let side = match (bar.timestamp - S) / MINUTE {
            0 => 1,
            2 => -1,
            _ => return,
        };
        for id in OrderBroker::symbols(broker) {
            broker.place(id, "", side, 1.0, OrderPlacement::Market, false);
        }
    }
}

/// **T6: two symbols, each its own row**: binance's spot pair beside its perpetual in one run pay the spot row and the
/// futures row, each slot its own `fee_schedules` entry, and the realism stamp names both, the venue's table as
/// their owner.
#[test]
fn a_spot_pair_beside_its_perpetual_pays_each_its_own_row() {
    let (spot_row, perp_row) = (table_row("BTCUSDT"), table_row("BTCUSDT.P"));
    assert_ne!(spot_row, perp_row, "the two rows differ, so the test tells them apart");
    let symbols = ["BTCUSDT", "BTCUSDT.P"];
    let mut p = profile_over(&symbols, "", None, None);
    p.strategy.as_mut().unwrap().builder =
        Some(StrategyBuilder::new(|_| Ok(Box::new(RoundTripEach { last: i64::MIN }))));
    let (result, params) = run_kept(p.clone(), &symbols, Some(binance_rows()));
    assert_eq!(
        params.fee_schedules,
        [("BTCUSDT".to_string(), spot_row), ("BTCUSDT.P".to_string(), perp_row)]
    );
    let want = 2.0 * (taker_at_100(spot_row) + taker_at_100(perp_row));
    let paid = result.commissions_paid;
    assert!((paid - want).abs() < 1e-12, "paid {paid}, want {want}");

    let mut held = p;
    let memory = store_of(&symbols);
    memory.serve_kept_instruments(binance_rows());
    held.read_kept_rows(memory.as_ref()).expect("the kept rows read");
    let stamp = crate::run::report::realism_stamp(&held);
    let words = stamp.get("strategy.params.commission").expect("the commission key").to_string();
    assert!(
        words.starts_with("BTCUSDT: taker ") && words.contains("; BTCUSDT.P: taker "),
        "{words}"
    );
    assert_eq!(charged(&held).0, format!("{words} (the venue's table)"));
    assert!(stamp.charged_nothing.is_none(), "{stamp:?}");
}
