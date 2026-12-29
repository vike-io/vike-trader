//! `refuse_unbuilt`: a plain profile runs on the kernel, and each thing the kernel does not carry is refused by its
//! key, alone: one test a row of `VECTOR_UNBUILT`, every `[exchange]` key, and the doors it has no run at.

use vike_model::params::Params;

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
engine = "vector"

[strategy]
file = "trend/buy_hold.rs"
"#;

fn base() -> ProfileBacktest {
    ProfileBacktest::from_toml_str(BASE).expect("BASE loads")
}

/// The doors a vector run has: a single run, a sweep's point, a walk-forward's window.
const DOORS: [EventsDoor; 3] = [EventsDoor::Bars, EventsDoor::Sweep, EventsDoor::WalkForward];

/// `profile`'s strategy file read with `header` as its TOML header (a `.rs` file states it in its module doc), after
/// the `[strategy]` table every header opens with unless `header` states that table itself.
fn read_header(profile: &mut ProfileBacktest, header: &str) {
    let opening =
        if header.starts_with("[strategy]") { "" } else { "[strategy]\nruns_on = \"paper\"\n" };
    let lines: String =
        opening.lines().chain(header.lines()).map(|line| format!("//! {line}\n")).collect();
    let text = format!("//! A test file.\n//!\n//! ```toml\n{lines}//! ```\n");
    let strategy = profile.strategy.as_mut().expect("BASE names a strategy");
    strategy.accept_text(text).expect("the header reads");
}

/// States `row`'s knob on `p`, and nothing else. A row with no arm here panics, so a row added to `VECTOR_UNBUILT`
/// without a way to state it fails its test.
fn state(row: VectorUnbuilt, p: &mut ProfileBacktest) {
    let series = "venue = \"binance\"\nsymbol = \"BTCUSDT\"";
    match row {
        VectorUnbuilt::Door(_) => p.data.kind = ReplayKind::Tick,
        VectorUnbuilt::SpotLaw => p.account.margin_mode = Some(vike_model::MarginMode::Cash),
        VectorUnbuilt::Size => {
            read_header(p, "[params.size]\ntype = \"size\"\ndefault = { percent_risk = 1 }");
        }
        VectorUnbuilt::Conversion => panic!("stated by the run's loads, never by a profile alone"),
        VectorUnbuilt::Key("mounts") => p.mounts.push(ProfileMount {
            symbols: vec!["TESTUSDT".into()],
            max_leverage: None,
            max_loss: None,
            strategy: ProfileStrategy::new("trend/buy_hold.rs", Params::new()),
        }),
        VectorUnbuilt::Key("trading_status") => p.trading_status.push(
            toml::from_str("at = \"1970-01-01T00\"\nstate = \"halted\"\ncause = \"Operator\"")
                .expect("a status row"),
        ),
        VectorUnbuilt::Key("not_active_policy") => {
            p.not_active_policy = Some(vike_model::NotActivePolicy::Pause);
        }
        VectorUnbuilt::Key("inputs") => {
            p.inputs.insert("eth".into(), "binance:ETHUSDT:1h".into());
        }
        VectorUnbuilt::Key("data.symbols") => p.data.symbols.push("OTHERUSDT".into()),
        VectorUnbuilt::Key("data.series") => {
            p.data.series.push(toml::from_str(series).expect("a series row"));
        }
        VectorUnbuilt::Key("data.interval") => p.data.interval = "60t".into(),
        VectorUnbuilt::Key("data.warmup") => p.data.warmup = Some("20".into()),
        VectorUnbuilt::Key("data.detail_interval") => p.data.detail_interval = Some("1m".into()),
        VectorUnbuilt::Key("data.reference") => {
            p.data.reference.push(toml::from_str(series).expect("a reference row"));
        }
        VectorUnbuilt::Key("data.mark") => {
            p.data.mark.push(toml::from_str(series).expect("a mark row"));
        }
        VectorUnbuilt::Key("data.feed_status") => p.data.feed_status = true,
        VectorUnbuilt::Key("data.universe") => p.data.universe = Some("strict".into()),
        VectorUnbuilt::Key("data.options") => {
            let options = "venue = \"deribit\"\nchain = \"BTC\"\nunderlying = \"TESTUSDT\"\n\
                           legs = [\"BTC-5JAN24-48000-C\"]";
            p.data.options = Some(toml::from_str(options).expect("an options table"));
        }
        VectorUnbuilt::Key("account.multipliers") => {
            p.account.multipliers.insert("TESTUSDT".into(), 2.0);
        }
        VectorUnbuilt::Key("account.settlement_period_ms") => {
            p.account.settlement_period_ms = Some(86_400_000);
        }
        VectorUnbuilt::Key("run.events") => p.run.events = Some("simulator".into()),
        VectorUnbuilt::Key("run.decide") => p.run.decide = Some("simultaneous".into()),
        VectorUnbuilt::Key("run.timeframes") => p.run.timeframes.push("4h".into()),
        VectorUnbuilt::Key("run.feed_latency") => p.run.feed_latency = true,
        VectorUnbuilt::Key("run.seed_bar_interval_ms") => p.run.seed_bar_interval_ms = Some(60_000),
        VectorUnbuilt::Key("run.clamp_to_leverage") => p.run.clamp_to_leverage = true,
        VectorUnbuilt::Key("run.sizer") => {
            p.run.sizer = Some(toml::from_str("kind = \"pass_through\"").expect("a sizer"));
        }
        VectorUnbuilt::Key("report.whole_entry_commission") => {
            p.report.whole_entry_commission = true
        }
        VectorUnbuilt::Key("report.risk_free_rate") => p.report.risk_free_rate = Some(0.02),
        VectorUnbuilt::Key("report.equity_sample_every") => p.report.equity_sample_every = Some(10),
        VectorUnbuilt::Key("the strategy file's [strategy] fill = \"close\"") => {
            read_header(p, "[strategy]\nruns_on = \"paper\"\nfill = \"close\"");
        }
        VectorUnbuilt::Key("the strategy file's [run] options") => {
            read_header(p, "[run]\nbound_exits = true");
        }
        VectorUnbuilt::Key("risk.order_value_min") => p.risk.order_value_min = Some(10.0),
        VectorUnbuilt::Key("risk.order_units_min") => p.risk.order_units_min = Some(0.001),
        VectorUnbuilt::Key("risk.order_value_max") => p.risk.order_value_max = Some(1e6),
        VectorUnbuilt::Key("risk.position_value_max") => p.risk.position_value_max = Some(1e6),
        VectorUnbuilt::Key("risk.orders_per_window_max") => p.risk.orders_per_window_max = Some(10),
        VectorUnbuilt::Key("risk.orders_window_ms") => p.risk.orders_window_ms = Some(1_000),
        VectorUnbuilt::Key("risk.leverage_max") => p.risk.leverage_max = Some(3.0),
        VectorUnbuilt::Key("risk.block_reduce_only_overshoot") => {
            p.risk.block_reduce_only_overshoot = Some(true);
        }
        VectorUnbuilt::Key("risk.equity_reserve_percent") => {
            p.risk.equity_reserve_percent = Some(5.0);
        }
        VectorUnbuilt::Key("risk.open_risk_percent_max") => {
            p.risk.open_risk_percent_max = Some(5.0)
        }
        VectorUnbuilt::Key("risk.drawdown_size_cut") => p.risk.drawdown_size_cut = Some(0.5),
        VectorUnbuilt::Key("risk.drawdown_size_percent_min") => {
            p.risk.drawdown_size_percent_min = Some(10.0);
        }
        VectorUnbuilt::Key("risk.venue_style_liquidation") => p.risk.venue_style_liquidation = true,
        VectorUnbuilt::Key("risk.margin_call") => {
            let call = "cover = 4.0\nmargin_long = 0.2\nmargin_short = 0.25\nstep = 0.001";
            p.risk.margin_call = Some(toml::from_str(call).expect("a margin call"));
        }
        VectorUnbuilt::Key("risk.open_positions_max") => p.risk.open_positions_max = 1,
        VectorUnbuilt::Key("risk.open_long_max") => p.risk.open_long_max = 1,
        VectorUnbuilt::Key("risk.open_short_max") => p.risk.open_short_max = 1,
        VectorUnbuilt::Key("risk.mount_leverage_max") => p.risk.mount_leverage_max = Some(2.0),
        VectorUnbuilt::Key(other) => panic!("no way to state {other}: give its row an arm here"),
    }
}

/// `row`'s knob, stated alone on the plain profile, is refused by `row` at every door a vector run has.
fn assert_refused(row: VectorUnbuilt) {
    let mut p = base();
    state(row, &mut p);
    for door in DOORS {
        let refusal = Err(HarnessError::from(row.refusal(&p)));
        assert_eq!(refuse_unbuilt(&p, door), refusal, "{row:?} alone, at the {door} door");
    }
}

/// One test a row: `name: row;`. [`TESTED`] is the rows that have one, held to the table below.
macro_rules! refused_by_its_row {
    ($($name:ident: $row:expr;)+) => {
        $(
            #[test]
            fn $name() {
                assert_refused($row);
            }
        )+
        const TESTED: &[VectorUnbuilt] = &[$($row),+];
    };
}

const fn key(key: &'static str) -> VectorUnbuilt {
    VectorUnbuilt::Key(key)
}

refused_by_its_row! {
    a_tick_profile_is_refused_by_the_door: VectorUnbuilt::Door(EventsDoor::Ticks);
    mounts_are_refused: key("mounts");
    trading_status_is_refused: key("trading_status");
    not_active_policy_is_refused: key("not_active_policy");
    inputs_are_refused: key("inputs");
    a_second_symbol_is_refused: key("data.symbols");
    a_series_of_another_venue_is_refused: key("data.series");
    an_interval_that_is_no_length_of_time_is_refused: key("data.interval");
    data_warmup_is_refused: key("data.warmup");
    data_detail_interval_is_refused: key("data.detail_interval");
    data_reference_is_refused: key("data.reference");
    data_mark_is_refused: key("data.mark");
    data_feed_status_is_refused: key("data.feed_status");
    data_universe_is_refused: key("data.universe");
    data_options_are_refused: key("data.options");
    the_spot_law_is_refused: VectorUnbuilt::SpotLaw;
    account_multipliers_are_refused: key("account.multipliers");
    account_settlement_period_is_refused: key("account.settlement_period_ms");
    run_events_beside_vector_is_refused: key("run.events");
    run_decide_simultaneous_is_refused: key("run.decide");
    run_timeframes_are_refused: key("run.timeframes");
    run_feed_latency_is_refused: key("run.feed_latency");
    run_seed_bar_interval_is_refused: key("run.seed_bar_interval_ms");
    run_clamp_to_leverage_is_refused: key("run.clamp_to_leverage");
    run_sizer_is_refused: key("run.sizer");
    report_whole_entry_commission_is_refused: key("report.whole_entry_commission");
    report_risk_free_rate_is_refused: key("report.risk_free_rate");
    report_equity_sample_every_is_refused: key("report.equity_sample_every");
    a_size_from_a_stop_is_refused: VectorUnbuilt::Size;
    a_file_that_fills_at_the_close_is_refused: key("the strategy file's [strategy] fill = \"close\"");
    a_file_with_event_run_options_is_refused: key("the strategy file's [run] options");
    risk_order_value_min_is_refused: key("risk.order_value_min");
    risk_order_units_min_is_refused: key("risk.order_units_min");
    risk_order_value_max_is_refused: key("risk.order_value_max");
    risk_position_value_max_is_refused: key("risk.position_value_max");
    risk_orders_per_window_max_is_refused: key("risk.orders_per_window_max");
    risk_orders_window_ms_is_refused: key("risk.orders_window_ms");
    risk_leverage_max_is_refused: key("risk.leverage_max");
    risk_block_reduce_only_overshoot_is_refused: key("risk.block_reduce_only_overshoot");
    risk_equity_reserve_percent_is_refused: key("risk.equity_reserve_percent");
    risk_open_risk_percent_max_is_refused: key("risk.open_risk_percent_max");
    risk_drawdown_size_cut_is_refused: key("risk.drawdown_size_cut");
    risk_drawdown_size_percent_min_is_refused: key("risk.drawdown_size_percent_min");
    risk_venue_style_liquidation_is_refused: key("risk.venue_style_liquidation");
    risk_margin_call_is_refused: key("risk.margin_call");
    risk_open_positions_max_is_refused: key("risk.open_positions_max");
    risk_open_long_max_is_refused: key("risk.open_long_max");
    risk_open_short_max_is_refused: key("risk.open_short_max");
    risk_mount_leverage_max_is_refused: key("risk.mount_leverage_max");
}

/// A row added to the table without a test of its own fails here, by name.
#[test]
fn every_row_of_the_table_has_its_test() {
    let untested: Vec<VectorUnbuilt> =
        VECTOR_UNBUILT.iter().map(|(row, _)| *row).filter(|row| !TESTED.contains(row)).collect();
    assert!(untested.is_empty(), "rows of VECTOR_UNBUILT with no test: {untested:?}");
    assert_eq!(TESTED.len(), VECTOR_UNBUILT.len(), "a test names a row the table does not hold");
}

#[test]
fn a_plain_profile_states_nothing_the_kernel_does_not_carry() {
    for door in DOORS {
        assert_eq!(refuse_unbuilt(&base(), door), Ok(()));
    }
}

/// What the kernel carries is stated freely: the account's money and its conversion, the multiplier, funding, the
/// liquidation keys, the lot, the benchmark, and the keys that mean nothing to it (a tick it prices nothing on).
#[test]
fn what_the_kernel_carries_is_not_refused() {
    let mut p = base();
    p.name = Some("a vector run".into());
    p.account.multiplier = 2.0;
    p.account.account_currency = Some("USD".into());
    p.account.conversion.insert("JPY".into(), "user:USDJPY:1h".into());
    p.run.attach_funding = Some(true);
    p.run.decide = Some("sequential".into());
    p.risk.maint_margin = 0.05;
    p.risk.liquidation_buffer = 0.1;
    p.risk.lot_size = Some(0.001);
    p.risk.tick_size = Some(0.1);
    p.report.benchmark = Some("TESTUSDT".into());
    p.report.closed_trades_statistics = false;
    for door in DOORS {
        assert_eq!(refuse_unbuilt(&p, door), Ok(()), "at the {door} door");
    }
}

/// Ticks and a permutation test have no vector run: refused by the door's name, whatever else the profile states.
#[test]
fn a_door_the_kernel_has_no_run_at_is_refused_by_its_name() {
    for door in [EventsDoor::Ticks, EventsDoor::Permutation] {
        let refused = refuse_unbuilt(&base(), door).unwrap_err();
        let HarnessError::Validation(refusal) = &refused else {
            panic!("a refusal of the profile, got {refused:?}");
        };
        assert_eq!(refusal.id().word(), "profile.run.engine.vector_door");
        assert_eq!(
            refusal.to_string(),
            format!(
                "run.engine = \"vector\" has no run at the {door} door: it runs one symbol over bars, as a \
                 single run, a sweep or a walk-forward. Run it with run.engine = \"events\" (absent = events)"
            )
        );
    }
}

/// The kernel has one fill, the next bar's open, and no law of `[exchange]`: every key the section states is refused
/// by its dotted path (`vike_model::ProfileExchange::stated_keys`, exhaustive over the section).
#[test]
fn every_exchange_key_is_refused_by_its_path() {
    type Set = fn(&mut ProfileBacktest);
    let cases: [(&str, Set); 4] = [
        ("exchange.snap_to_properties", |p| p.exchange.snap_to_properties = true),
        ("exchange.cash_gate", |p| p.exchange.cash_gate = true),
        ("exchange.session_gate", |p| p.exchange.session_gate = true),
        ("exchange.queue_min_hold_ms", |p| p.exchange.queue_min_hold_ms = Some(1)),
    ];
    for (path, set) in cases {
        let mut p = base();
        set(&mut p);
        let refusal = RefusalBacktestProfile::RunEngineVectorKey { key: path.to_string() };
        assert_eq!(refuse_unbuilt(&p, EventsDoor::Bars), Err(refusal.into()), "{path}");
    }
}

/// The spot law is refused the way a run on the core refuses it, never run long-only: `"Cash"` written, and the key
/// absent over a spot pair; a perpetual with the key absent, and any pair under `"Cross"`, run.
#[test]
fn a_spot_pair_runs_only_under_cross() {
    let on_binance = |symbol: &str, mode| {
        let mut p = base();
        p.data.venue = Some("binance".into());
        p.data.symbols = vec![symbol.into()];
        p.account.margin_mode = mode;
        refuse_unbuilt(&p, EventsDoor::Bars)
    };
    let spot_law =
        RefusalBacktestProfile::RunEngineVectorSpotLaw { key: "account.margin_mode".to_string() };
    assert_eq!(
        on_binance("BTCUSDT", None),
        Err(spot_law.clone().into()),
        "a spot pair, key absent"
    );
    assert_eq!(on_binance("BTCUSDT.P", Some(vike_model::MarginMode::Cash)), Err(spot_law.into()));
    assert_eq!(on_binance("BTCUSDT", Some(vike_model::MarginMode::Cross)), Ok(()));
    assert_eq!(on_binance("BTCUSDT.P", None), Ok(()), "a perpetual is on margin by its name");
}

/// The three sizes the kernel carries run, the run's own and the header's default alike; a size from a stop or an ATR
/// is refused in its own words.
#[test]
fn the_three_sizes_run_and_a_size_from_a_stop_or_an_atr_is_refused_in_its_words() {
    for carried in ["percent_of_equity = 10", "order_value = 1000", "order_units = 1"] {
        let mut p = base();
        read_header(&mut p, &format!("[params.size]\ntype = \"size\"\ndefault = {{ {carried} }}"));
        assert_eq!(refuse_unbuilt(&p, EventsDoor::Bars), Ok(()), "{carried}");
    }
    let refused = |size: &str| {
        let mut p = base();
        read_header(&mut p, &format!("[params.size]\ntype = \"size\"\ndefault = {size}"));
        let refused = refuse_unbuilt(&p, EventsDoor::Bars).unwrap_err();
        let HarnessError::Validation(refusal) = &refused else {
            panic!("a refusal of the profile, got {refused:?}");
        };
        assert_eq!(refusal.id().word(), "profile.run.engine.vector_size");
        refusal.to_string()
    };
    let words = |size: &str| {
        format!(
            "run.engine = \"vector\" does not carry the size {size}: it is worked out from a stop or an ATR, and \
             a vector run has neither. State percent_of_equity, order_value or order_units, or run it with \
             run.engine = \"events\" (absent = events)"
        )
    };
    assert_eq!(refused("{ percent_risk = 1 }"), words("{ percent_risk = 1 }"));
    assert_eq!(
        refused("{ percent_risk_atr = 1, atr = 14 }"),
        words("{ percent_risk_atr = 1, atr = 14 }")
    );
}

/// The file header's `[run]` options are its event form's: each one stated is refused, and a header that states the
/// table with every switch off runs.
#[test]
fn each_header_run_option_is_refused_and_a_table_of_defaults_runs() {
    let row = key("the strategy file's [run] options");
    for stated in
        ["bound_exits = true", "stacked_closes = true", "fills_a_day = 2", "touch_at_market = true"]
    {
        let mut p = base();
        read_header(&mut p, &format!("[run]\n{stated}"));
        let refusal = Err(HarnessError::from(row.refusal(&p)));
        assert_eq!(refuse_unbuilt(&p, EventsDoor::Bars), refusal, "{stated}");
    }
    let mut p = base();
    read_header(&mut p, "[run]\nbound_exits = false");
    assert_eq!(refuse_unbuilt(&p, EventsDoor::Bars), Ok(()));
}
