//! `refuse_unbuilt`: a plain profile runs on the core, and each knob the core does not carry is refused by its key,
//! alone: every row of `CORE_UNBUILT`, and every `[exchange]` key the paper book does not honour.

use std::sync::Arc;

use vike_core::LiveBroker;
use vike_model::params::Params;
use vike_model::{InBarRules, Strategy};

use super::*;
use crate::run::profile::{ProfileMount, ProfileStrategy};

const BASE: &str = r#"
[data]
venue = "user"
symbols = ["TESTUSDT"]
kind = "bar"
interval = "1h"
from = "0"
to = "100000"

[account]
initial_capital = 1000.0
margin_mode = "Cross"

[run]
events = "core"

[strategy]
file = "trend/buy_hold.rs"
"#;

fn base() -> (StrategyEngineConfig, ProfileBacktest) {
    (StrategyEngineConfig::default(), ProfileBacktest::from_toml_str(BASE).expect("BASE loads"))
}

const CORE: EventsEngine = EventsEngine::Core;

fn refused(row: CoreUnbuilt) -> Result<(), HarnessError> {
    Err(HarnessError::from(row.refusal(CORE)))
}

/// A row refused by the key alone.
const fn key(key: &'static str) -> CoreUnbuilt {
    CoreUnbuilt::Key(key)
}

/// Each row whose key also states what the core carries is refused by its own reason, the profile key it reads a
/// param: the dotted path a user wrote, never words in its place; and each says the word the run asked for.
#[test]
fn a_row_with_its_own_reason_names_the_profile_key() {
    let s = |key: &str| key.to_string();
    for word in [CORE, EventsEngine::Both] {
        assert_eq!(
            CoreUnbuilt::Conversion.refusal(word),
            RefusalBacktestProfile::RunEventsCoreConversion { word, key: s("account.conversion") }
        );
        assert_eq!(
            CoreUnbuilt::SpotLaw.refusal(word),
            RefusalBacktestProfile::RunEventsCoreSpotLaw { word, key: s("account.margin_mode") }
        );
        assert_eq!(
            CoreUnbuilt::OptionCommission.refusal(word),
            RefusalBacktestProfile::RunEventsCoreOptionCommission { word }
        );
        assert_eq!(
            CoreUnbuilt::CoinMargined.refusal(word),
            RefusalBacktestProfile::RunEventsCoreCoinMargined { word, key: s("data.symbols") }
        );
        assert_eq!(
            key("data.interval").refusal(word),
            RefusalBacktestProfile::RunEventsCoreKey { word, key: s("data.interval") }
        );
    }
}

/// States `row`'s knob on `c` or `p`, and nothing else. A row with no arm here panics, so a row added to
/// `CORE_UNBUILT` without a way to state it fails this test.
fn state(row: CoreUnbuilt, c: &mut StrategyEngineConfig, p: &mut ProfileBacktest) {
    let mount = |max_leverage, max_loss| ProfileMount {
        symbols: vec!["TESTUSDT".into()],
        max_leverage,
        max_loss,
        strategy: ProfileStrategy::new("trend/buy_hold.rs", Params::new()),
    };
    match row {
        // pairs of two intervals (one pair, or several of one interval, run on the core: the core's account judges every
        // rate by one window)
        CoreUnbuilt::Conversion => {
            let pair = |quote: &str, pair: &str, interval_ms, symbol: &str| {
                vike_execution::ConversionSeries {
                    quote_currency: vike_model::currency_asset(quote).expect("a currency code"),
                    pair: pair.into(),
                    leg: vike_model::AccountPerQuoteLeg::AccountIsBase,
                    interval_ms,
                    bars: Arc::default(),
                    symbols: vec![symbol.into()],
                    par_where_missing: false,
                }
            };
            c.conversions.push(pair("JPY", "dukascopy:USDJPY:1h", 3_600_000, "TESTJPY"));
            c.conversions.push(pair("CHF", "dukascopy:USDCHF:1d", 86_400_000, "TESTCHF"));
        }
        CoreUnbuilt::SpotLaw => c.cash_symbols.push("TESTUSDT".into()),
        CoreUnbuilt::OptionCommission => {
            c.commission_underlyings.push(("OPT".into(), "TESTUSDT".into()))
        }
        CoreUnbuilt::CoinMargined => c.coin_volume.push("TESTUSDT".into()),
        CoreUnbuilt::Key("account.account_currency") => c.account_currency = Some("EUR".into()),
        CoreUnbuilt::Key("account.multiplier") => c.multiplier = 2.0,
        CoreUnbuilt::Key("account.multipliers") => c.multipliers.push(("TESTUSDT".into(), 2.0)),
        CoreUnbuilt::Key("account.settlement_period_ms") => {
            c.settlement_period_ms = Some(86_400_000);
        }
        CoreUnbuilt::Key("data.venue") => p.data.venue = Some("nowhere".into()),
        CoreUnbuilt::Key("data.series") => p.data.series.push(
            toml::from_str("venue = \"binance\"\nsymbol = \"BTCUSDT\"").expect("a series row"),
        ),
        CoreUnbuilt::Key("data.interval") => p.data.interval = "60t".into(),
        CoreUnbuilt::Key("risk.venue_style_liquidation") => c.venue_style_liquidation = true,
        CoreUnbuilt::Key("risk.margin_call") => {
            let call = "cover = 4.0\nmargin_long = 0.2\nmargin_short = 0.25\nstep = 0.001";
            c.shortfall_cover = Some(toml::from_str(call).expect("a margin call"));
        }
        CoreUnbuilt::Key("risk.mount_leverage_max") => p.risk.mount_leverage_max = Some(2.0),
        CoreUnbuilt::Key("mounts.max_leverage") => p.mounts.push(mount(Some(2.0), None)),
        CoreUnbuilt::Key("mounts.max_loss") => p.mounts.push(mount(None, Some(100.0))),
        CoreUnbuilt::Key("run.clamp_to_leverage") => c.clamp_to_leverage = true,
        CoreUnbuilt::Key("run.timeframes") => c.timeframes.push("4h".into()),
        CoreUnbuilt::Key("strategy.inputs") => c.inputs.series.push(vike_simulator::InputSeries {
            name: "binance:ETHUSDT:1h".into(),
            interval_ms: 3_600_000,
            bars: Vec::new(),
            perp_metrics: Vec::new(),
            of_symbol: None,
        }),
        CoreUnbuilt::Key("trading_status") => p.trading_status.push(
            toml::from_str("at = \"1970-01-01T00\"\nstate = \"halted\"\ncause = \"Operator\"")
                .expect("a status row"),
        ),
        CoreUnbuilt::Key("not_active_policy") => {
            p.not_active_policy = Some(vike_model::NotActivePolicy::Pause);
        }
        CoreUnbuilt::Key("report.whole_entry_commission") => p.report.whole_entry_commission = true,
        CoreUnbuilt::Key(other) => panic!("no way to state {other}: give its row an arm here"),
    }
}

#[test]
fn a_plain_profile_states_no_unbuilt_knob() {
    let (c, p) = base();
    assert_eq!(refuse_unbuilt(&c, &p, CORE), Ok(()));
}

/// A conversion pair runs on the core (decision 0243 phase 3: its rates admitted inside the core's loop); only pairs
/// of two intervals are the row's, which its account cannot judge by one window.
#[test]
fn conversion_pairs_of_one_interval_run_on_the_core() {
    let (mut c, mut p) = base();
    state(CoreUnbuilt::Conversion, &mut c, &mut p);
    assert_eq!(refuse_unbuilt(&c, &p, CORE), refused(CoreUnbuilt::Conversion), "two intervals");
    c.conversions.pop();
    assert_eq!(refuse_unbuilt(&c, &p, CORE), Ok(()), "one pair");
}

/// The three open-position limits (RISK-10) are the core's gate lane (`drive` writes them into its `RiskLimits`), so a
/// profile stating them runs on the core: no row refuses them, and the run ends.
#[test]
fn a_core_run_carries_the_open_position_limits() {
    let (mut c, p) = base();
    (c.max_open_positions, c.max_open_long, c.max_open_short) = (2, 1, 1);
    assert_eq!(refuse_unbuilt(&c, &p, CORE), Ok(()));
    let text = case_text(&Case {
        tables: "[risk]\nopen_positions_max = 2\nopen_long_max = 1\nopen_short_max = 1",
        ..Case::default()
    });
    let profile = ProfileBacktest::from_toml_str(&text).expect("the profile loads");
    let profile = profile.with_stand_in_core(buy_hold_on_core);
    let run = crate::run::run_backtest(&profile, case_store());
    assert!(run.is_ok(), "{:?}", run.err());
}

/// Historical funding is the core's (`drive` files each slot's schedule, `vike_core::history::CoreStepper::funding`), so
/// a profile attaching it runs on the core: no row refuses the key or a loaded schedule, and the run ends.
#[test]
fn a_core_run_carries_attached_funding() {
    let (c, mut p) = base();
    p.run.attach_funding = Some(true);
    assert_eq!(refuse_unbuilt(&c, &p, CORE), Ok(()));
    let text = case_text(&Case { run: "attach_funding = true", ..Case::default() });
    let profile = ProfileBacktest::from_toml_str(&text).expect("the profile loads");
    let profile = profile.with_stand_in_core(buy_hold_on_core);
    let run = crate::run::run_backtest(&profile, case_store());
    assert!(run.is_ok(), "{:?}", run.err());
}

/// The warmup floor rides each mount's strategy (`mounts_of` raises each mount's warmup to it,
/// `crates/vike-backtest/src/run/core_route/warmup_floor.rs`'s `StrategyWarmupFloor`), so a profile stating
/// `data.warmup` runs on the core: no row refuses it, and the run ends.
#[test]
fn a_core_run_carries_the_warmup_floor() {
    let (mut c, p) = base();
    c.warmup = Some(20);
    assert_eq!(refuse_unbuilt(&c, &p, CORE), Ok(()));
    let text = case_text(&Case { data: "warmup = \"4h\"", ..Case::default() });
    let profile = ProfileBacktest::from_toml_str(&text).expect("the profile loads");
    let profile = profile.with_stand_in_core(buy_hold_on_core);
    let run = crate::run::run_backtest(&profile, case_store());
    assert!(run.is_ok(), "{:?}", run.err());
}

/// The margin call `risk.maint_margin` arms is the core's own watchdog (`drive` hands it `CoreConfig::margin_call`), so
/// a profile stating it, with its buffer, runs on the core; the backtest's two own modes stay refused by their keys.
#[test]
fn a_core_run_carries_the_maint_margin_call() {
    let (mut c, p) = base();
    (c.maint_margin, c.liquidation_buffer) = (0.05, 0.2);
    assert_eq!(refuse_unbuilt(&c, &p, CORE), Ok(()));
    let text = case_text(&Case {
        tables: "[risk]\nmaint_margin = 0.05\nliquidation_buffer = 0.2",
        ..Case::default()
    });
    let profile = ProfileBacktest::from_toml_str(&text).expect("the profile loads");
    let profile = profile.with_stand_in_core(buy_hold_on_core);
    let run = crate::run::run_backtest(&profile, case_store());
    assert!(run.is_ok(), "{:?}", run.err());
}

/// Each by its key, under the word the profile wrote.
#[test]
fn every_unbuilt_knob_is_refused_by_its_key() {
    for &(row, _) in CORE_UNBUILT {
        let (mut c, mut p) = base();
        state(row, &mut c, &mut p);
        for word in [CORE, EventsEngine::Both] {
            let refusal = Err(HarnessError::from(row.refusal(word)));
            assert_eq!(refuse_unbuilt(&c, &p, word), refusal, "{row:?} alone, under {word}");
        }
    }
}

/// Every `[exchange]` key the paper book does not honour is refused by its dotted path; every `[exchange.in_bar]`
/// rule runs on the core.
#[test]
fn every_exchange_key_the_paper_book_does_not_honour_is_refused_by_its_path() {
    type Set = Box<dyn Fn(&mut ProfileBacktest)>;
    let cases: Vec<(&'static str, Set)> = vec![
        ("exchange.snap_to_properties", Box::new(|p| p.exchange.snap_to_properties = true)),
        ("exchange.cash_gate", Box::new(|p| p.exchange.cash_gate = true)),
        ("exchange.session_gate", Box::new(|p| p.exchange.session_gate = true)),
        ("exchange.queue_min_hold_ms", Box::new(|p| p.exchange.queue_min_hold_ms = Some(1))),
        (
            "exchange.emulator_release_stops",
            Box::new(|p| p.exchange.emulator_release_stops = !p.exchange.emulator_release_stops),
        ),
    ];
    for (path, set) in cases {
        let (c, mut p) = base();
        set(&mut p);
        assert_eq!(refuse_unbuilt(&c, &p, CORE), refused(key(path)), "{path} alone");
    }
    let (c, mut p) = base();
    p.exchange.in_bar = Some(InBarRules {
        path_walk: true,
        fill_at_close: true,
        price_order: true,
        ties_in_placement_order: true,
        queue_order: true,
        committed_stops: true,
        trail_from_fill: true,
        reduce_only_at_fill: true,
    });
    assert_eq!(p.exchange.in_bar.map(|r| r.stated_keys().len()), Some(8), "every rule");
    let run = refuse_unbuilt(&c, &p, CORE);
    assert_eq!(run, Ok(()), "every in-bar rule runs on the core");
}

// ---- the keys a profile writes ----

/// 2020-01-01T00:00Z: the profile runs' first bar.
const START: i64 = 1_577_836_800_000;
const HOUR: i64 = 3_600_000;

/// Where a case writes its lines in [`case_text`].
#[derive(Default)]
struct Case {
    venue: &'static str,
    symbol: &'static str,
    data: &'static str,
    account: &'static str,
    run: &'static str,
    tables: &'static str,
}

/// A profile on the core over 48 hourly bars of `case.symbol`, with the case's lines (an account `Cross` unless the
/// case says otherwise).
fn case_text(case: &Case) -> String {
    let venue = if case.venue.is_empty() { "user" } else { case.venue };
    let symbol = if case.symbol.is_empty() { "TESTUSDT" } else { case.symbol };
    let mode = if case.account.contains("margin_mode") { "" } else { "margin_mode = \"Cross\"" };
    format!(
        "[data]\nvenue = \"{venue}\"\nsymbols = [\"{symbol}\"]\nkind = \"bar\"\ninterval = \"1h\"\nfrom = \"{START}\"\n\
         to = \"{to}\"\n{data}\n[account]\ninitial_capital = 1000.0\n{mode}\n{account}\n[run]\nevents = \"core\"\n\
         {run}\n[strategy]\nfile = \"trend/buy_hold.rs\"\n[strategy.params]\nsize = {{ order_units = 1.0 }}\n\
         symbol = \"{symbol}\"\n{tables}\n",
        // the window's last instant inside the last bar, which a conversion pair must cover
        to = START + 48 * HOUR - 1,
        data = case.data,
        account = case.account,
        run = case.run,
        tables = case.tables,
    )
}

/// Hourly bars of every symbol the cases read, on its venue, from a day before the window (a conversion pair is
/// read from its bar before the window) to its end.
fn case_store() -> Arc<dyn vike_data::HistoryStore + Send + Sync> {
    use vike_data::HistoryStore;
    use vike_model::{SeriesOrigin, Venue};
    let store = vike_data::HistoryStoreMemory::new();
    let hourly = vike_marketdata::interval::BarInterval::Time {
        count: 1,
        unit: vike_marketdata::interval::TimeUnit::Hour,
    };
    let bars: Vec<vike_marketdata::Bar> = (-24..48)
        .map(|i| vike_marketdata::test_support::flat_bar_unit_volume(START + i * HOUR, 100.0))
        .collect();
    let series = [
        (Venue::User, "TESTUSDT"),
        (Venue::User, "TESTEUR"),
        (Venue::User, "TESTJPY"),
        (Venue::User, "USDJPY"),
        (Venue::Bybit, "BTCUSD.P"),
    ];
    // the yen pair trebles halfway through the window: past the core account's cap on one step
    // (`vike_execution::MAX_QUOTE_RATE_STEP`), a rate its engine refuses
    let jumped: Vec<vike_marketdata::Bar> = bars
        .iter()
        .map(|b| {
            if b.timestamp >= START + 24 * HOUR {
                vike_marketdata::test_support::flat_bar_unit_volume(b.timestamp, 300.0)
            } else {
                b.clone()
            }
        })
        .collect();
    for (venue, symbol) in series {
        let origin = SeriesOrigin::venue(venue);
        let bars = if symbol == "USDJPY" { &jumped } else { &bars };
        store.append_bars(origin, symbol, hourly, bars, None).expect("the double stores bars");
    }
    Arc::new(store)
}

/// The cases' file (`trend/buy_hold.rs`) built for the core, the one build a run on the core makes: it builds no
/// strategy for the simulator.
fn buy_hold_on_core(
    _file: &str,
    params: &Params,
) -> Result<Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>, String> {
    Ok(Box::new(vike_strategy_lab::takers::buy_hold::BuyHold::from_params(params)))
}

/// Each row of `CORE_UNBUILT` a profile can state through `crate::run::run_backtest`, stated alone: the refusal
/// names the key that profile wrote (with its own reason where the key also states what the core carries:
/// [`CoreUnbuilt::Conversion`], [`CoreUnbuilt::SpotLaw`], [`CoreUnbuilt::CoinMargined`]). A conversion pair runs on
/// the core, so its case is the same refusal from the run's end: a pair whose rate trebles in one step, which the core's
/// engine refuses (`vike_core::history::CoreStepper::quote_rate_refusals`). The rows left to
/// `every_unbuilt_knob_is_refused_by_its_key` alone: [`CoreUnbuilt::OptionCommission`] (stated by an option strategy file's
/// own commission, no profile key), `strategy.inputs` (a strategy that declares an input), and the rows that read the
/// profile alone, which that test states on the profile itself.
#[test]
fn a_profile_stating_one_unbuilt_row_is_refused_by_the_key_it_wrote() {
    let cases = [
        (
            key("account.account_currency"),
            Case { symbol: "TESTEUR", account: "account_currency = \"EUR\"", ..Case::default() },
        ),
        (
            CoreUnbuilt::Conversion,
            Case {
                symbol: "TESTJPY",
                account: "conversion = { JPY = \"user:USDJPY:1h\" }",
                ..Case::default()
            },
        ),
        (CoreUnbuilt::SpotLaw, Case { account: "margin_mode = \"Cash\"", ..Case::default() }),
        (key("account.multiplier"), Case { account: "multiplier = 2.0", ..Case::default() }),
        (
            key("account.multipliers"),
            Case { account: "multipliers = { TESTUSDT = 2.0 }", ..Case::default() },
        ),
        (
            key("account.settlement_period_ms"),
            Case { account: "settlement_period_ms = 86400000", ..Case::default() },
        ),
        // bybit's inverse perpetual, coin-margined by its name where the run holds no row of it
        (CoreUnbuilt::CoinMargined, Case { venue: "bybit", symbol: "BTCUSD.P", ..Case::default() }),
        (
            key("risk.venue_style_liquidation"),
            Case { tables: "[risk]\nvenue_style_liquidation = true", ..Case::default() },
        ),
        (
            key("risk.margin_call"),
            Case {
                tables: "[risk.margin_call]\ncover = 4.0\nmargin_long = 0.2\nmargin_short = 0.25\nstep = 0.001",
                ..Case::default()
            },
        ),
        (
            key("run.clamp_to_leverage"),
            Case {
                run: "clamp_to_leverage = true",
                tables: "[risk]\nleverage_max = 2.0",
                ..Case::default()
            },
        ),
        (key("run.timeframes"), Case { run: "timeframes = [\"4h\"]", ..Case::default() }),
    ];
    // every case run before the verdict, so one run names each case that answers otherwise
    let mut wrong: Vec<String> = Vec::new();
    for (row, case) in cases {
        let text = case_text(&case);
        let answer = ProfileBacktest::from_toml_str(&text).and_then(|profile| {
            let profile = profile.with_stand_in_core(buy_hold_on_core);
            crate::run::run_backtest(&profile, case_store()).map(|_| ())
        });
        if answer != refused(row) {
            wrong.push(format!("{row:?} alone answers {answer:?}\n{text}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}
