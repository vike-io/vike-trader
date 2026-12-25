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
        fn stated_fee(&self) -> Option<FeeSchedule> {
            Some(FeeSchedule::PerShareWithFloor { per_share: 0.05, min: 0.0, max_percent: 0.0 })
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

/// **No venue table, at the boundary** (the owner's ruling of 2026-11-18): a run naming no commission over a strategy
/// stating none pays none, and the stamp says so in words rather than leaving a reader to conclude that trading is
/// free.
#[test]
fn a_run_naming_no_commission_is_stamped_none_in_words() {
    let stamp = to_wire_cost_model(&buy_hold("binance", "BTCUSDT.P"), [], FillMix::default(), None);
    assert_eq!((stamp.source.as_str(), stamp.variant.as_str()), ("none", "none"));
    assert_eq!((stamp.maker_rate, stamp.taker_rate, stamp.lane.as_deref()), (0.0, 0.0, None));
    assert!(stamp.reason.as_deref().is_some_and(|r| r.contains("no venue table")), "{stamp:?}");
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
