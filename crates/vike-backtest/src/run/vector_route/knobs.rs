//! **What a vector run does not carry, refused by its profile key** (the vector door's spec of 2026-12-27, section 3):
//! every key of a profile is carried by the kernel, refused here by its name, or means nothing to a vector run, and no
//! profile runs on the kernel with a knob it states and the kernel drops.
//!
//! [`refuse_unbuilt`] is the first line of every door under `[run] engine = "vector"`, before anything is built or
//! read, and it reads the PROFILE alone: the door (`RefusalBacktestProfile::RunEngineVectorDoor`: no ticks, no
//! permutation test), then every `[exchange]` key the profile states (`vike_model::ProfileExchange::stated_keys`,
//! exhaustive: the kernel has one fill, the next bar's open, and no law of that section), then each row of
//! [`VECTOR_UNBUILT`] in order by its [`VectorUnbuilt`]. What only the run's loads can say (conversion pairs of two
//! intervals, a coin-margined symbol, an input the strategy reads) is refused by `super::run` after them, by the
//! same [`VectorUnbuilt`].
//!
//! What the kernel carries, so no row names it: `[data]`'s one symbol over bars and its loads (`source`, `file`,
//! `require_coverage`, `max_gap`, `on_gap`, `explain`), `account.initial_capital`, `account.account_currency`,
//! `account.conversion`, `account.margin_mode = "Cross"`, `account.multiplier`, `run.attach_funding`,
//! `report.benchmark`, `risk.maint_margin`, `risk.liquidation_buffer`, `risk.lot_size`, the strategy's params,
//! its commission, its slippage and its size of three kinds, `report.closed_trades_statistics` (the block folded from
//! the kernel's fills by the core route's fold, `super::record`; a search's point runs without it, `super::run`'s
//! `block`) and `report.closed_trades_list`, read after any run by its report
//! (`crate::run::report::stamp_run_report`). What means nothing to it: `name`, `risk.tick_size` and
//! `run.attach_dated_ticks` (it prices no order and reads no tick) and the file header's `quotes_maker` (it rests no
//! order). A row leaves when its knob reaches the kernel.

use vike_model::run_request::decide::DecideMode;
use vike_model::run_request::replay::ReplayKind;
use vike_strategy::file::StrategyFileHeaderRun;

use crate::HarnessError;
use crate::run::profile::{EventsDoor, ProfileBacktest};
use crate::run::refusals::RefusalBacktestProfile;

/// Whether a profile states a row's knob.
pub(crate) type VectorKnobStated = fn(&ProfileBacktest) -> bool;

/// How a row of [`VECTOR_UNBUILT`] is refused (the module doc): by the profile key that states its knob, or by the
/// refusal that says which use of its key the kernel lacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VectorUnbuilt {
    /// The key alone says it ([`RefusalBacktestProfile::RunEngineVectorKey`]).
    Key(&'static str),
    /// A door the kernel has no run for.
    Door(EventsDoor),
    /// `account.margin_mode`: the spot law (`"Cash"` written, or the key absent over a spot pair; `"Cross"` runs),
    /// refused as a run on the core refuses it, never run long-only.
    SpotLaw,
    /// `account.conversion`: conversion pairs of different intervals (an account judges every rate by ONE window).
    Conversion,
    /// The strategy's size of a kind worked out from a stop or an ATR.
    Size,
}

impl VectorUnbuilt {
    /// The refusal of `profile`, which states this row's knob.
    pub(crate) fn refusal(self, profile: &ProfileBacktest) -> RefusalBacktestProfile {
        match self {
            VectorUnbuilt::Key(key) => {
                RefusalBacktestProfile::RunEngineVectorKey { key: key.to_string() }
            }
            VectorUnbuilt::Door(door) => RefusalBacktestProfile::RunEngineVectorDoor { door },
            VectorUnbuilt::SpotLaw => RefusalBacktestProfile::RunEngineVectorSpotLaw {
                key: "account.margin_mode".to_string(),
            },
            VectorUnbuilt::Conversion => RefusalBacktestProfile::RunEngineVectorConversion {
                key: "account.conversion".to_string(),
            },
            VectorUnbuilt::Size => RefusalBacktestProfile::RunEngineVectorSize {
                size: risk_size(profile).unwrap_or_default(),
            },
        }
    }
}

/// The run's size in its own words when it is of a kind worked out from a stop or an ATR (`percent_risk`,
/// `percent_risk_atr`), which a vector run has neither of. `None` for the three kinds the kernel carries, and for a
/// size that is no size (the strategy's own build refuses that one in its words).
fn risk_size(profile: &ProfileBacktest) -> Option<String> {
    let size = profile.law_strategy()?.trade_size().ok()?.size;
    (size.needs_stop() || size.atr().is_some()).then(|| size.to_string())
}

/// The options a strategy file's header `[run]` states for its EVENT form (`vike_tactics::RuleRunOptions`), which no
/// signal of a vector run reads. Every field, named: an option added to the header is judged here, or nothing builds.
fn header_run_stated(profile: &ProfileBacktest) -> bool {
    let header = profile.law_strategy().and_then(|s| s.source.as_ref()?.header.as_ref());
    let Some(StrategyFileHeaderRun { bound_exits, stacked_closes, fills_a_day, touch_at_market }) =
        header.and_then(|h| h.run)
    else {
        return false;
    };
    bound_exits || stacked_closes || fills_a_day.is_some() || touch_at_market
}

/// Each knob the kernel does not carry: how it is refused, and whether a profile states it (the module doc).
pub(crate) const VECTOR_UNBUILT: &[(VectorUnbuilt, VectorKnobStated)] = &[
    // a tick profile at a door that is not the tick door's own (a walk-forward over a tape)
    (VectorUnbuilt::Door(EventsDoor::Ticks), |p| p.data.kind == ReplayKind::Tick),
    // one run of one strategy: no portfolio, no schedule of the account's right to trade, no input beside its bars
    (VectorUnbuilt::Key("mounts"), |p| !p.mounts.is_empty()),
    (VectorUnbuilt::Key("trading_status"), |p| !p.trading_status.is_empty()),
    (VectorUnbuilt::Key("not_active_policy"), |p| p.not_active_policy.is_some()),
    (VectorUnbuilt::Key("inputs"), |p| !p.inputs.is_empty()),
    // the run's one series: one symbol of the run's venue, over bars of a length in time
    (VectorUnbuilt::Key("data.symbols"), |p| p.data.resolved_series().len() != 1),
    (VectorUnbuilt::Key("data.series"), |p| {
        let venue = p.data.default_venue();
        p.data.resolved_series().iter().any(|s| s.venue != venue || s.leg_name() != s.symbol)
    }),
    (VectorUnbuilt::Key("data.interval"), |p| {
        vike_marketdata::interval::interval_ms(&p.data.interval).is_none_or(|ms| ms <= 0)
    }),
    (VectorUnbuilt::Key("data.warmup"), |p| p.data.warmup.is_some()),
    (VectorUnbuilt::Key("data.detail_interval"), |p| p.data.detail_interval.is_some()),
    (VectorUnbuilt::Key("data.reference"), |p| !p.data.reference.is_empty()),
    (VectorUnbuilt::Key("data.mark"), |p| !p.data.mark.is_empty()),
    (VectorUnbuilt::Key("data.feed_status"), |p| p.data.feed_status),
    (VectorUnbuilt::Key("data.universe"), |p| p.data.universe.is_some()),
    (VectorUnbuilt::Key("data.options"), |p| p.data.options.is_some()),
    // the account's money: every symbol on margin, one value a unit
    (VectorUnbuilt::SpotLaw, |p| {
        let series = p.data.resolved_series();
        // an unknown or isolated mode is refused by its own words where the run reads it
        crate::run::profile::cash_symbols(p.account.margin_mode, &series)
            .is_ok_and(|cash| !cash.is_empty())
    }),
    (VectorUnbuilt::Key("account.multipliers"), |p| !p.account.multipliers.is_empty()),
    (VectorUnbuilt::Key("account.settlement_period_ms"), |p| {
        p.account.settlement_period_ms.is_some()
    }),
    // the run's schedule: one decision a bar, on the run's own bars
    (VectorUnbuilt::Key("run.events"), |p| p.run.events.is_some()),
    (VectorUnbuilt::Key("run.decide"), |p| {
        crate::run::profile::decide_mode(p.run.decide.as_deref())
            .is_ok_and(|mode| mode == DecideMode::Simultaneous)
    }),
    (VectorUnbuilt::Key("run.timeframes"), |p| !p.run.timeframes.is_empty()),
    (VectorUnbuilt::Key("run.feed_latency"), |p| p.run.feed_latency),
    (VectorUnbuilt::Key("run.seed_bar_interval_ms"), |p| p.run.seed_bar_interval_ms.is_some()),
    (VectorUnbuilt::Key("run.clamp_to_leverage"), |p| p.run.clamp_to_leverage),
    (VectorUnbuilt::Key("run.sizer"), |p| p.run.sizer.is_some()),
    // the report: a whole entry commission (the core refuses it too), a risk-free rate and a curve's sampling, which
    // no row of `vector_core` holds to the core
    (VectorUnbuilt::Key("report.whole_entry_commission"), |p| p.report.whole_entry_commission),
    (VectorUnbuilt::Key("report.risk_free_rate"), |p| p.report.risk_free_rate.is_some()),
    (VectorUnbuilt::Key("report.equity_sample_every"), |p| p.report.equity_sample_every.is_some()),
    // the strategy: its size of three kinds, its orders at the next open, no option of its event form
    (VectorUnbuilt::Size, |p| risk_size(p).is_some()),
    (VectorUnbuilt::Key("the strategy file's [strategy] fill = \"close\""), |p| {
        p.law_strategy().and_then(|s| s.source.as_ref()).is_some_and(|s| s.fill_at_close)
    }),
    (VectorUnbuilt::Key("the strategy file's [run] options"), header_run_stated),
    // the pre-trade gate and the backtest's own risk laws: the kernel sends every order it sizes
    (VectorUnbuilt::Key("risk.order_value_min"), |p| p.risk.order_value_min.is_some()),
    (VectorUnbuilt::Key("risk.order_units_min"), |p| p.risk.order_units_min.is_some()),
    (VectorUnbuilt::Key("risk.order_value_max"), |p| p.risk.order_value_max.is_some()),
    (VectorUnbuilt::Key("risk.position_value_max"), |p| p.risk.position_value_max.is_some()),
    (VectorUnbuilt::Key("risk.orders_per_window_max"), |p| p.risk.orders_per_window_max.is_some()),
    (VectorUnbuilt::Key("risk.orders_window_ms"), |p| p.risk.orders_window_ms.is_some()),
    (VectorUnbuilt::Key("risk.leverage_max"), |p| p.risk.leverage_max.is_some()),
    (VectorUnbuilt::Key("risk.block_reduce_only_overshoot"), |p| {
        p.risk.block_reduce_only_overshoot.is_some()
    }),
    (VectorUnbuilt::Key("risk.equity_reserve_percent"), |p| {
        p.risk.equity_reserve_percent.is_some()
    }),
    (VectorUnbuilt::Key("risk.open_risk_percent_max"), |p| p.risk.open_risk_percent_max.is_some()),
    (VectorUnbuilt::Key("risk.drawdown_size_cut"), |p| p.risk.drawdown_size_cut.is_some()),
    (VectorUnbuilt::Key("risk.drawdown_size_percent_min"), |p| {
        p.risk.drawdown_size_percent_min.is_some()
    }),
    (VectorUnbuilt::Key("risk.venue_style_liquidation"), |p| p.risk.venue_style_liquidation),
    (VectorUnbuilt::Key("risk.margin_call"), |p| p.risk.margin_call.is_some()),
    (VectorUnbuilt::Key("risk.open_positions_max"), |p| p.risk.open_positions_max != 0),
    (VectorUnbuilt::Key("risk.open_long_max"), |p| p.risk.open_long_max != 0),
    (VectorUnbuilt::Key("risk.open_short_max"), |p| p.risk.open_short_max != 0),
    (VectorUnbuilt::Key("risk.mount_leverage_max"), |p| p.risk.mount_leverage_max.is_some()),
];

/// `Err` naming the first thing of `profile` a vector run at `door` does not carry (the module doc).
pub(crate) fn refuse_unbuilt(
    profile: &ProfileBacktest,
    door: EventsDoor,
) -> Result<(), HarnessError> {
    let refused = match door {
        EventsDoor::Ticks | EventsDoor::Permutation => Some(VectorUnbuilt::Door(door)),
        EventsDoor::Bars | EventsDoor::Sweep | EventsDoor::WalkForward => None,
    };
    if let Some(row) = refused {
        return Err(row.refusal(profile).into());
    }
    if let Some(key) = profile.exchange.stated_keys().into_iter().next() {
        let key = format!("exchange.{key}");
        return Err(RefusalBacktestProfile::RunEngineVectorKey { key }.into());
    }
    match VECTOR_UNBUILT.iter().find(|(_, stated)| stated(profile)) {
        Some((row, _)) => Err(row.refusal(profile).into()),
        None => Ok(()),
    }
}

#[cfg(test)]
#[path = "knobs_tests.rs"]
mod knobs_tests;
