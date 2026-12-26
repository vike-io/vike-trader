//! The cost stamp at the boundary, over the profile a Studio run sends (`vike_studio_core::studio_profile`'s
//! text, read by the server's parser and made ready by `StrategyFiles::prepare_profile`, as `RunBacktest` does).

use super::*;
use crate::studio_run::StrategyFiles;
use vike_model::params::{ParamValue, Params};
use vike_studio_core::DataSlice;
use vike_studio_core::studio_profile::{
    StudioProfileRun, StudioProfileStrategy, slice_profile_text,
};

/// The profile a Studio run of `file` at `params` over a bar slice of `venue`'s `symbol` sends, its file made ready
/// by `files`.
fn profile_of(
    venue: &str,
    symbol: &str,
    file: &str,
    params: &Params,
    files: &StrategyFiles,
) -> ProfileBacktest {
    let slice = DataSlice::bars(venue, symbol, "1m", vike_data::TimestampRange::all());
    let strategy = StudioProfileStrategy { file, sdk: None, params };
    let text = slice_profile_text(&slice, None, false, strategy, StudioProfileRun::Single)
        .expect("a profile");
    let mut profile =
        ProfileBacktest::from_toml_str(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
    files.prepare_profile(&mut profile).expect("its file made ready");
    profile
}

/// A `buy_hold` over binance `symbol` with no params, the stand-in's file.
fn buy_hold(venue: &str, symbol: &str) -> ProfileBacktest {
    let files = StrategyFiles::stand_in(vike_strategy_lab::stand_in);
    profile_of(venue, symbol, "trend/buy_hold.rs", &Params::new(), &files)
}

/// A stand-in file stating 0.05 a contract, as `vike_model::Commission::per_contract(0.05)` does.
fn stating_a_commission(
    _file: &str,
    _params: &vike_model::params::Params,
) -> Result<Box<dyn vike_model::Strategy<vike_simulator::OrderBrokerSimulator> + Send>, String> {
    struct Stating;
    impl vike_model::Strategy<vike_simulator::OrderBrokerSimulator> for Stating {
        fn commission_stated(&self) -> Option<CommissionSchedule> {
            Some(CommissionSchedule::PerShareWithFloor {
                per_share: 0.05,
                min: 0.0,
                max_percent: 0.0,
            })
        }
    }
    Ok(Box::new(Stating))
}

/// **A strategy's stated commission, at the boundary** (decision 0269): a Studio run naming no commission over a file stating
/// 0.05 a contract is charged that, and the stamp says so.
#[test]
fn a_run_over_a_rule_stating_a_commission_is_stamped_with_the_strategys() {
    let files = StrategyFiles::stand_in(stating_a_commission);
    let profile =
        profile_of("binance", "BTCUSDT", "other/stating_a_commission.rs", &Params::new(), &files);
    let stamp = to_wire_cost_model(&profile, [], FillMix::default(), None);
    assert_eq!((stamp.source.as_str(), stamp.lane), ("strategy", None));
    assert_eq!(stamp.variant, "PerShareWithFloor");
}

/// **No kept list, no table, at the boundary** (the owner's law of 2026-12-25): a run naming no commission over a
/// strategy stating none, over a store that serves no kept list, pays none, and the stamp says so and why in words
/// rather than leaving a reader to conclude that trading is free.
#[test]
fn a_run_naming_no_commission_is_stamped_none_in_words() {
    let stamp = to_wire_cost_model(&buy_hold("binance", "BTCUSDT.P"), [], FillMix::default(), None);
    assert_eq!((stamp.source.as_str(), stamp.variant.as_str()), ("none", "none"));
    assert_eq!((stamp.maker_rate, stamp.taker_rate, stamp.lane.as_deref()), (0.0, 0.0, None));
    let why = "serves no kept instrument list";
    assert!(stamp.reason.as_deref().is_some_and(|r| r.contains(why)), "{stamp:?}");
}

/// binance's spot pair and its perpetual of one coin, each named as the datahub's write stores a kept row.
fn binance_rows() -> Vec<vike_model::Instrument> {
    use vike_model::{Contract, ContractPerp, Instrument, InstrumentNaming, Margining, Venue};
    let perp = Contract::Perp(ContractPerp {
        margining: Margining::Linear,
        settle: vike_model::Asset::from_word("USDT").expect("an asset code"),
        value_currency: None,
        funding_interval_ms: None,
        settling_ms: None,
    });
    let row = |symbol: &str, contract: Contract| Instrument {
        naming: Some(InstrumentNaming::User(symbol.to_string())),
        ..Instrument::new(Venue::Binance, symbol, "BTC", "USDT", contract)
    };
    vec![row("BTCUSDT", Contract::CryptoSpot), row("BTCUSDT.P", perp)]
}

/// `profile` over `symbols`, holding [`binance_rows`] as the kept lists its door read
/// (`ProfileBacktest::hold_kept_rows`).
fn holding_rows(mut profile: ProfileBacktest, symbols: &[&str]) -> ProfileBacktest {
    profile.data.symbols = symbols.iter().map(|s| (*s).to_string()).collect();
    profile.hold_kept_rows(Ok(Some(binance_rows())), Ok(None)).expect("the rows held");
    profile
}

/// **T7: the venue's table, at the boundary** (the owner's law of 2026-12-25): a run naming no commission over a
/// strategy stating none, holding its symbol's kept row, is stamped `derived` at that row's rates, its reason saying
/// so; two symbols charged two rows read `varies by symbol` at zero rates, each named in the reason; and a zero
/// `commission` row is the override, the table not read.
#[test]
fn a_run_naming_no_commission_is_stamped_with_its_kept_rows_table() {
    let rows = binance_rows();
    let (spot, perp) = (&rows[0], &rows[1]);
    let perp = vike_venues::commission_schedule_for_row(perp);
    let derived = holding_rows(buy_hold("binance", "BTCUSDT.P"), &["BTCUSDT.P"]);
    let stamp = to_wire_cost_model(&derived, [], FillMix::default(), None);
    assert_eq!((stamp.source.as_str(), stamp.variant.as_str()), ("derived", "PercentMakerTaker"));
    assert_eq!((stamp.maker_rate, stamp.taker_rate), perp.maker_taker_rates());
    assert!(perp.maker_taker_rates().1 > 0.0, "the perpetual's row charges");
    let said = "paid the venue's commission table by its symbol's kept row";
    assert!(stamp.reason.as_deref().is_some_and(|r| r.contains(said)), "{stamp:?}");

    assert_ne!(vike_venues::commission_schedule_for_row(spot), perp, "two rows");
    let both = holding_rows(buy_hold("binance", "BTCUSDT"), &["BTCUSDT", "BTCUSDT.P"]);
    let stamp = to_wire_cost_model(&both, [], FillMix::default(), None);
    assert_eq!((stamp.source.as_str(), stamp.variant.as_str()), ("derived", "varies by symbol"));
    assert_eq!((stamp.maker_rate, stamp.taker_rate), (0.0, 0.0));
    let reason = stamp.reason.clone().unwrap_or_default();
    assert!(
        reason.contains("BTCUSDT: taker ") && reason.contains("; BTCUSDT.P: taker "),
        "{reason}"
    );

    let mut params = Params::new();
    vike_model::set_axis(&mut params, "commission.percent", ParamValue::Float(0.0));
    let files = StrategyFiles::stand_in(vike_strategy_lab::stand_in);
    let zero = profile_of("binance", "BTCUSDT.P", "trend/buy_hold.rs", &params, &files);
    let stamp =
        to_wire_cost_model(&holding_rows(zero, &["BTCUSDT.P"]), [], FillMix::default(), None);
    assert_eq!((stamp.source.as_str(), stamp.maker_rate, stamp.taker_rate), ("override", 0.0, 0.0));
}

/// **The Studio stamp says what the table could not charge in true words**: of a run naming no commission, two
/// symbols where the table charged one (its kept row) and not the other (no row) read `varies by symbol` at zero
/// rates, as the realism stamp names each, never the one row's rates; and a run whose one symbol is an option, its
/// row charged by the table on its underlying (which a backtest does not apply yet), says that, never that the table
/// charges none of its symbols.
#[test]
fn a_part_charged_run_varies_by_symbol_and_an_unapplied_option_row_is_named() {
    use vike_marketdata::OptionKind;
    use vike_model::{
        Contract, ContractOption, ContractOptionExerciseStyle, Instrument, InstrumentNaming,
        Margining, Venue,
    };
    let mut part = buy_hold("binance", "BTCUSDT.P");
    part.data.symbols = vec!["BTCUSDT.P".to_string(), "ETHUSDT.P".to_string()];
    let series: Vec<(String, String)> =
        part.data.resolved_series().into_iter().map(|s| (s.venue, s.symbol)).collect();
    part.kept = vike_backtest::run::KeptRows::of(&binance_rows(), &series);
    let stamp = to_wire_cost_model(&part, [], FillMix::default(), None);
    assert_eq!((stamp.source.as_str(), stamp.variant.as_str()), ("derived", "varies by symbol"));
    assert_eq!((stamp.maker_rate, stamp.taker_rate), (0.0, 0.0), "{stamp:?}");

    let name = "BTC_USDC-27MAR26-90000-C";
    let option = Contract::Option(ContractOption {
        right: OptionKind::Call,
        strike: 90_000.0,
        expiry_ms: 0,
        style: ContractOptionExerciseStyle::Unknown,
        margining: Margining::Linear,
        settle: vike_model::Asset::from_word("USDC").expect("an asset code"),
        value_currency: None,
        underlying: None,
    });
    let row = Instrument {
        naming: Some(InstrumentNaming::User(name.to_string())),
        ..Instrument::new(Venue::Deribit, name, "BTC", "USDC", option)
    };
    let mut lone = buy_hold("deribit", name);
    lone.kept =
        vike_backtest::run::KeptRows::of(&[row], &[("deribit".to_string(), name.to_string())]);
    let stamp = to_wire_cost_model(&lone, [], FillMix::default(), None);
    assert_eq!(stamp.source, "none", "{stamp:?}");
    let reason = stamp.reason.unwrap_or_default();
    let said = format!(
        "no commission param was set and the strategy states none, and the venue's commission table charges \
         {name} on deribit on the underlying, which a backtest does not apply yet: every fill paid no commission"
    );
    assert_eq!(reason, said);
}

/// **The params panel's `commission` row is the run's commission**: it rides in the strategy's params, the stamp calls
/// it an override, and its rate is the one the engine charged.
#[test]
fn a_commission_row_is_the_override() {
    let mut params = Params::new();
    vike_model::set_axis(&mut params, "commission.percent", ParamValue::Float(0.1));
    let files = StrategyFiles::stand_in(vike_strategy_lab::stand_in);
    let profile = profile_of("binance", "BTCUSDT", "trend/buy_hold.rs", &params, &files);
    let stamp = to_wire_cost_model(&profile, [], FillMix::default(), None);
    assert_eq!((stamp.source.as_str(), stamp.variant.as_str()), ("override", "PercentMakerTaker"));
    assert_eq!((stamp.maker_rate, stamp.taker_rate, stamp.reason), (0.001, 0.001, None));
}

/// **A search over `commission.percent` is no one cost**: its points each paid their own, so the stamp calls the commission an
/// override that varies by point, names the axis and carries the commissions the points paid, and never reads as free. A
/// grid over another param keeps the base's word.
#[test]
fn a_sweep_over_commission_is_stamped_as_varying_never_free() {
    let profile = buy_hold("binance", "BTCUSDT");
    let mix = FillMix { commissions_paid: 1.5, ..FillMix::default() };
    let stamp = to_wire_cost_model(&profile, ["commission.percent", "size"], mix, Some("sharpe"));
    assert_eq!((stamp.source.as_str(), stamp.variant.as_str()), ("override", "varies by point"));
    let axis = "(axis: commission.percent)";
    assert!(stamp.reason.as_deref().is_some_and(|r| r.contains(axis)), "{stamp:?}");
    assert_eq!((stamp.commissions_paid, stamp.maker_rate, stamp.taker_rate), (1.5, 0.0, 0.0));
    let unswept = to_wire_cost_model(&profile, ["size"], FillMix::default(), None);
    assert_eq!(unswept.source, "none", "{unswept:?}");
}

/// The residuals ride the stamp itself rather than living only in the record — a statement that said only what IS
/// modelled would invite a reader to infer that nothing else exists.
#[test]
fn every_stamp_carries_the_declared_residuals() {
    let stamp =
        to_wire_cost_model(&buy_hold("okx", "BTCUSDT"), [], FillMix::default(), Some("sharpe"));
    assert_eq!(stamp.not_modelled.len(), NOT_MODELLED.len());
    assert_eq!(stamp.rank_metric.as_deref(), Some("sharpe"));
}
