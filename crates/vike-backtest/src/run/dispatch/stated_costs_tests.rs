//! The strategy's commission and slippage through a run (the owner's ruling of 2026-11-18, decision 0269's
//! addendum): two strategy PARAMETERS, each defaulting to what the strategy states, else none; no venue table;
//! the run-level keys they replaced refused in words.

use std::sync::Arc;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::interval::TimeUnit;
use vike_model::SeriesOrigin;
use vike_model::Venue;

use vike_data::HistoryStoreMemory;
use vike_marketdata::Bar;
use vike_model::{
    FeeSchedule, OrderBroker, OrderPlacement, ProfileEngineSlippage, SlippageModel, Strategy,
};
use vike_simulator::OrderBrokerSimulator;

use super::*;
use crate::run::strategy_builder::StrategyBuilder;
use vike_model::SymbolId;

/// A UTC midnight.
const S: i64 = 19_675 * 86_400_000;
const MINUTE: i64 = 60_000;

/// One contract in on the first bar and out on the third, stating `fee` and `slippage`.
struct RoundTrip {
    commission: Option<FeeSchedule>,
    slippage: Option<ProfileEngineSlippage>,
}

impl Strategy<OrderBrokerSimulator> for RoundTrip {
    fn stated_fee(&self) -> Option<FeeSchedule> {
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
    s.append_bars(
        SeriesOrigin::venue(Venue::Binance),
        "BTCUSDT",
        BarInterval::Time { count: 1, unit: TimeUnit::Minute },
        &bars,
        None,
    )
    .unwrap();
    Arc::new(s)
}

/// The profile text of a six-minute run, the tables `engine` after its `[run]` and `[strategy.params]` holding
/// `params`.
fn profile_text(engine: &str, params: &str) -> String {
    format!(
        "[data]\nkind = \"bar\"\nvenue = \"binance\"\nsymbols = [\"BTCUSDT\"]\ninterval = \"1m\"\n\
         from = \"{S}\"\nto = \"{}\"\n[account]\ninitial_capital = 10000.0\n\n[run]\nattach_funding = false\n{engine}\n\n\
         [strategy]\nfile = \"other/round_trip.rs\"\n[strategy.params]\n{params}\n",
        S + 6 * MINUTE - 1
    )
}

/// A six-minute run of [`RoundTrip`] stating `fee` and `slippage`, its `[strategy.params]` holding `params`.
fn profile(
    params: &str,
    commission: Option<FeeSchedule>,
    slippage: Option<ProfileEngineSlippage>,
) -> ProfileBacktest {
    let toml = profile_text("", params);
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
const PER_CONTRACT: FeeSchedule =
    FeeSchedule::PerShareWithFloor { per_share: 0.05, min: 0.0, max_percent: 0.0 };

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

/// **Nothing stated, nothing set: no commission and no slippage**, and no venue table: the round trip at
/// 100 in and 100 out ends where it began, and the stamp says every fill was free.
#[test]
fn a_strategy_stating_no_costs_pays_none() {
    let p = profile("", None, None);
    let result = run(&p);
    assert_eq!(result.commissions_paid, 0.0, "no venue table");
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
