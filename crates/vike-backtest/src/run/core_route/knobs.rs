//! **What a run on the core does not carry yet, refused by its profile key** (the core-route plan's D10): the check
//! reads the RESOLVED configuration the bar lane builds (`crate::run::bar_engine_params`, then the run's inputs,
//! conversions and funding), so every field of it is either handed to the core (the paper book, the mounts, the
//! record: `super`'s module doc) or refused here by the key that set it, and no profile runs on the core without a
//! knob it states.
//!
//! Two passes, the first hit refused: every `[exchange]` key the profile states
//! (`vike_model::ProfileExchange::stated_keys`, exhaustive) that the paper book does not honour
//! (`vike_model::PAPER_EXCHANGE_KEYS`, which `vike_paper::exchange_terms` hands the book) and a run on the core does
//! not carry beside them ([`CORE_EXCHANGE_KEYS`]: the close fill and the other `[exchange.in_bar]` rules), by its
//! dotted path ([`RefusalBacktestProfile::RunEventsCoreKey`]), then each row of [`CORE_UNBUILT`] in order, by its
//! [`CoreUnbuilt`]: the key, or where the key also states what the core carries, the refusal that says which use of
//! it the core lacks (its own id, the key a param). A row leaves when its knob reaches the core.
//!
//! ⚠ Three fields are carried, never refused: the tick a strategy reads (`kept_ticks`, which every run on a venue with
//! kept rows states, and `dated_ticks`, which `run.attach_dated_ticks` states) and its market day (`market_days`).
//! The tick goes into the engine's grid, each slot's own (`super::ticks`, which refuses by its reason a run whose
//! dated tick changes inside it), the day as each series' calendar (`vike_core::CoreConfig::series_calendar`, off
//! `crate::run::KeptRows::calendars`, the rows `market_days` reads).

use vike_simulator::StrategyEngineConfig;

use crate::HarnessError;
use crate::run::profile::{EventsEngine, ProfileBacktest};
use crate::run::refusals::RefusalBacktestProfile;

/// Whether a run's resolved configuration (and its profile) states a row's knob.
pub(crate) type CoreKnobStated = fn(&StrategyEngineConfig, &ProfileBacktest) -> bool;

/// The `[exchange]` keys a run on the core carries beside the daemon's paper book's
/// (`vike_model::PAPER_EXCHANGE_KEYS`): the close fill, by the core's mounts
/// (`vike_core::CoreConfig::mount_fills_at_close`); the in-bar rules that order the book, by the paper book
/// (`vike_paper::ExecutionClientPaper::with_in_bar`, which `vike_paper::exchange_terms` hands them); the reduce-only
/// law at the fill, by the core's brokers (`vike_core::CoreConfig::rests_reduce_only_while_flat`). The daemon's loader
/// still refuses all but the walk by name.
const CORE_EXCHANGE_KEYS: &[&str] = &[
    "in_bar.fill_at_close",
    "in_bar.price_order",
    "in_bar.ties_in_placement_order",
    "in_bar.queue_order",
    "in_bar.committed_stops",
    "in_bar.trail_from_fill",
    "in_bar.reduce_only_at_fill",
];

/// How a row of [`CORE_UNBUILT`] is refused (the module doc): by the profile key that states its knob, or by the
/// refusal that says which use of its key the core lacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CoreUnbuilt {
    /// The key alone says it ([`RefusalBacktestProfile::RunEventsCoreKey`]).
    Key(&'static str),
    /// `account.conversion`: conversion pairs of different intervals (the core's account judges every rate by ONE
    /// window, twice the pairs' interval: `super`'s `drive`). The same refusal answers a run whose engine refused one
    /// of its pair's rates (`vike_core::history::CoreStepper::quote_rate_refusals`).
    Conversion,
    /// `account.margin_mode`: the spot law (`"Cash"` written, or the key absent over a spot pair; `"Cross"` runs).
    SpotLaw,
    /// A strategy file's own option commission (`vike_model::Strategy::commission_stated`, a share of the underlying): no profile
    /// key states it.
    OptionCommission,
    /// `data.symbols`: a coin-margined symbol (its ledger and its volume are the coin's).
    CoinMargined,
}

impl CoreUnbuilt {
    /// The refusal of a run that states this row's knob, under the `run.events` word (`word`) it asked for.
    pub(crate) fn refusal(self, word: EventsEngine) -> RefusalBacktestProfile {
        let key = |key: &str| key.to_string();
        match self {
            Self::Key(path) => RefusalBacktestProfile::RunEventsCoreKey { word, key: key(path) },
            Self::Conversion => RefusalBacktestProfile::RunEventsCoreConversion {
                word,
                key: key("account.conversion"),
            },
            Self::SpotLaw => RefusalBacktestProfile::RunEventsCoreSpotLaw {
                word,
                key: key("account.margin_mode"),
            },
            Self::OptionCommission => {
                RefusalBacktestProfile::RunEventsCoreOptionCommission { word }
            }
            Self::CoinMargined => {
                RefusalBacktestProfile::RunEventsCoreCoinMargined { word, key: key("data.symbols") }
            }
        }
    }
}

/// Each knob the core does not carry yet: how it is refused, and whether a run states it (the module doc).
pub(crate) const CORE_UNBUILT: &[(CoreUnbuilt, CoreKnobStated)] = &[
    // the account's money: one dollar ledger, linear, every symbol on margin
    (CoreUnbuilt::Key("account.account_currency"), |c, _| {
        c.account_currency.as_deref().is_some_and(|word| !word.eq_ignore_ascii_case("USD"))
    }),
    (CoreUnbuilt::Conversion, |c, _| {
        c.conversions.windows(2).any(|w| w[0].interval_ms != w[1].interval_ms)
    }),
    (CoreUnbuilt::SpotLaw, |c, _| !c.cash_symbols.is_empty()),
    (CoreUnbuilt::Key("account.multiplier"), |c, _| c.multiplier != 1.0),
    (CoreUnbuilt::Key("account.multipliers"), |c, _| !c.multipliers.is_empty()),
    (CoreUnbuilt::Key("account.settlement_period_ms"), |c, _| c.settlement_period_ms.is_some()),
    (CoreUnbuilt::OptionCommission, |c, _| !c.commission_underlyings.is_empty()),
    (CoreUnbuilt::CoinMargined, |c, _| !c.contract_values.is_empty() || !c.coin_volume.is_empty()),
    // what the run's one venue and series are
    (CoreUnbuilt::Key("data.venue"), |_, p| {
        vike_model::Venue::from_word(&p.data.default_venue()).is_none()
    }),
    (CoreUnbuilt::Key("data.series"), |_, p| {
        let venue = p.data.default_venue();
        p.data.resolved_series().iter().any(|s| s.venue != venue || s.leg_name() != s.symbol)
    }),
    (CoreUnbuilt::Key("data.interval"), |_, p| {
        vike_marketdata::interval::interval_ms(&p.data.interval).is_none()
    }),
    // the backtest's own risk laws: the margin call's two modes the live watchdog never runs
    // (`vike_risk::margin_call`'s module doc), `risk.maint_margin`'s rule the core's own (`super`'s `drive`)
    (CoreUnbuilt::Key("risk.venue_style_liquidation"), |c, _| c.venue_style_liquidation),
    (CoreUnbuilt::Key("risk.margin_call"), |c, _| c.shortfall_cover.is_some()),
    (CoreUnbuilt::Key("risk.mount_leverage_max"), |_, p| p.risk.mount_leverage_max.is_some()),
    (CoreUnbuilt::Key("mounts.max_leverage"), |_, p| {
        p.mounts.iter().any(|m| m.max_leverage.is_some())
    }),
    (CoreUnbuilt::Key("mounts.max_loss"), |_, p| p.mounts.iter().any(|m| m.max_loss.is_some())),
    (CoreUnbuilt::Key("run.clamp_to_leverage"), |c, _| c.clamp_to_leverage),
    // the run's schedule and what its strategy reads beside its bars
    (CoreUnbuilt::Key("run.timeframes"), |c, _| !c.timeframes.is_empty()),
    (CoreUnbuilt::Key("strategy.inputs"), |c, _| !c.inputs.series.is_empty()),
    (CoreUnbuilt::Key("trading_status"), |_, p| !p.trading_status.is_empty()),
    (CoreUnbuilt::Key("not_active_policy"), |_, p| p.not_active_policy.is_some()),
    // the closed-trade block: the core's ledger books the default share of an entry commission
    (CoreUnbuilt::Key("report.whole_entry_commission"), |_, p| p.report.whole_entry_commission),
];

/// `Err` naming the first knob of `params` (and `profile`) a run on the core does not carry (the module doc), and the
/// `run.events` word (`events`) the run asked for.
pub(crate) fn refuse_unbuilt(
    params: &StrategyEngineConfig,
    profile: &ProfileBacktest,
    events: EventsEngine,
) -> Result<(), HarnessError> {
    let exchange = profile.exchange.stated_keys().into_iter().find(|key| {
        !vike_model::PAPER_EXCHANGE_KEYS.contains(key) && !CORE_EXCHANGE_KEYS.contains(key)
    });
    let refusal = match exchange {
        Some(key) => RefusalBacktestProfile::RunEventsCoreKey {
            word: events,
            key: format!("exchange.{key}"),
        },
        None => match CORE_UNBUILT.iter().find(|(_, stated)| stated(params, profile)) {
            Some((row, _)) => row.refusal(events),
            None => return Ok(()),
        },
    };
    Err(HarnessError::from(refusal))
}

#[cfg(test)]
#[path = "knobs_tests.rs"]
mod knobs_tests;
