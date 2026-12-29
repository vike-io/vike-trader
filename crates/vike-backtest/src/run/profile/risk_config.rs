//! The `[risk]` section of a BACKTEST profile: `ProfileBacktestRisk`, the pre-trade gate's limits (the live
//! `[risk]` keys, `vike_model::ProfileRisk`) and the risk rules only a backtest states (the liquidation
//! watchdog, the margin call, the open-position ceilings, the run's mount leverage cap).

use serde::Deserialize;

use vike_model::ProfileRisk;
use vike_simulator::ShortfallCover;

use crate::HarnessError;
use crate::run::refusals::RefusalBacktestProfile;

#[cfg(doc)]
use super::{ProfileBacktest, ProfileBacktestRun};

/// `[risk]` of a backtest profile.
///
/// Its first eleven keys are the live run profile's `[risk]`, name for name ([`ProfileRisk`]): stated, they
/// arm the pre-trade `RiskGate` through the ONE converter paper and live use
/// ([`Self::limits`], `ProfileRisk::to_risk_limits`). The three after them are the live profile's account rules,
/// read only to be refused ([`Self::account_rule_stated`]). The rest are a backtest's alone and never reach
/// `ProfileRisk`, which the live profile and the journal's shapes share (decision 0325). The three open-position
/// limits are keys of the live `[risk]` too (RISK-10), and still never reach it here: `0` is no limit, and the
/// simulator judges them at its own fill lane ([`Self::limits`] leaves them absent).
///
/// ⚠ **The gate is armed when a profile states at least one of the eleven gate keys**, and by nothing
/// else: a `[risk]` table that states only a backtest's own keys (`maint_margin`, a ceiling) arms no gate,
/// as a profile with no `[risk]` table at all.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[cfg_attr(feature = "profile-schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ProfileBacktestRisk {
    /// The price grid of the gate (`vike_model::ProfileRisk::tick_size`); a backtest fetches no venue grid,
    /// so the profile may state it.
    #[serde(default)]
    pub tick_size: Option<f64>,
    /// The size grid of the gate (`vike_model::ProfileRisk::lot_size`).
    #[serde(default)]
    pub lot_size: Option<f64>,
    /// The per-order minimum value (notional) of the gate (`vike_model::ProfileRisk::order_value_min`).
    #[serde(default)]
    pub order_value_min: Option<f64>,
    /// per-order minimum quantity floor (venue lot-size grid); checked on the lot-rounded qty.
    #[serde(default)]
    pub order_units_min: Option<f64>,
    /// `[risk] order_value_max` — the per-order value (notional) cap the pre-trade gate evaluates on
    /// every order the run's engine admits, but **a position-covered reduce**, which passes it and stays
    /// judged by `position_value_max`. Denied as `over-max-notional`
    /// (`vike_model::ProfileRisk::order_value_max`).
    #[serde(default)]
    pub order_value_max: Option<f64>,
    /// `[risk] position_value_max` — cap on **ONE SYMBOL's** projected open value (one position), in
    /// the account's currency, never an account-wide or cross-symbol total
    /// (`vike_model::ProfileRisk::position_value_max`): size it for a SINGLE instrument.
    #[serde(default)]
    pub position_value_max: Option<f64>,
    /// A WALL-CLOCK order-rate throttle, REFUSED in a backtest profile ([`ProfileBacktest::validate`]): sim
    /// time is not wall time. The key is read so the refusal can name it.
    #[serde(default)]
    pub orders_per_window_max: Option<usize>,
    /// throttle window (ms); only active when `orders_per_window_max` is set
    #[serde(default)]
    pub orders_window_ms: Option<i64>,
    /// THE leverage knob, e.g. `10.0` ⇒ 10x: the one leverage figure of a backtest profile (the old
    /// `engine.leverage` merged into it, decision 0325). It arms the pre-trade buying-power check as an
    /// initial-margin requirement of `1.0 / leverage_max`, as in paper and live, so it must be finite and
    /// `>= 1.0`, refused at load otherwise. Omitted ⇒ unlevered.
    ///
    /// With [`ProfileBacktestRun::clamp_to_leverage`] on, the same figure is what an order is clamped to
    /// (any figure above 0, one under 1 included: only the clamp takes it),
    /// no gate is built, and no other gate key may sit beside it ([`ProfileBacktest::validate`]).
    #[serde(default)]
    pub leverage_max: Option<f64>,
    /// Deny a reduce-only order that would overshoot the position (`vike_model::RiskLimits`).
    #[serde(default)]
    pub block_reduce_only_overshoot: Option<bool>,
    /// the share of equity held back from the buying power, in percent (`10` = 10 %), `[0, 100)`
    /// (`vike_model::ProfileRisk::equity_reserve_percent`, LEAN's free-buying-power haircut).
    #[serde(default)]
    pub equity_reserve_percent: Option<f64>,
    /// The open-risk ceiling of the account rules (`vike_model::ProfileRisk::open_risk_percent_max`). REFUSED in a
    /// backtest profile ([`ProfileBacktest::validate`]): the simulator, every backtest's engine, does not run the
    /// account rules; the live core, paper and a backtest on the core do. The key is read so the refusal can name it.
    #[serde(default)]
    pub open_risk_percent_max: Option<f64>,
    /// The drawdown size cut of the account rules (`vike_model::ProfileRisk::drawdown_size_cut`), refused as
    /// `open_risk_percent_max` is.
    #[serde(default)]
    pub drawdown_size_cut: Option<f64>,
    /// The floor of that cut (`vike_model::ProfileRisk::drawdown_size_percent_min`), refused as
    /// `open_risk_percent_max` is.
    #[serde(default)]
    pub drawdown_size_percent_min: Option<f64>,
    /// Maintenance-margin RATE (a fraction of adverse notional), folded as
    /// `|size| · adverse · multiplier · maint_margin` by the liquidation watchdog.
    ///
    /// ⚠ `<= 0.0` short-circuits `check_liquidation` ENTIRELY — `0.0` means margin is OFF, not
    /// "zero margin required". ⚠ It is not part of the pre-trade `RiskGate`; `[risk]` owns that.
    #[serde(default)]
    pub maint_margin: f64,
    /// Equity cushion held above the maintenance requirement before the watchdog liquidates.
    /// ⚠ Defaults to `0.10` to match `StrategyEngineConfig::default()` — a bare `#[serde(default)]` would
    /// give `0.0` and silently change every profile that omits the key.
    #[cfg_attr(
        feature = "profile-schema",
        schemars(extend("x-default-function" = "default_liquidation_buffer"))
    )]
    #[serde(default = "default_liquidation_buffer")]
    pub liquidation_buffer: f64,
    /// Opt-in stress knob. ⚠ `true` selects the retired TOTAL-WIPE liquidation model — once
    /// `eq_adv <= maint_margin * notional_adv` at the intrabar adverse marks, it force-closes the
    /// WHOLE account (bar mode, `StrategyEngine::check_liquidation`) / the triggering symbol in
    /// full (tick mode, `StrategyEngine::check_liquidation_tick`). `false` (the default) runs the
    /// shared LEAN law (`vike_risk::liquidation::cross_liquidation_plan`) instead: PARTIAL, losers-first
    /// liquidation with the `liquidation_buffer` grace line — the opposite of a total wipe. Despite its
    /// name, `true` is the CRUDER model, not the gentler one.
    #[serde(default)]
    pub venue_style_liquidation: bool,
    /// Opt-in margin call ([`ShortfallCover`], whose doc is the rule): the account against its own
    /// long and short margin rates, a position it cannot carry cut by a multiple of the shortfall,
    /// and a fill it cannot margin refused whole. Absent (the default) leaves every fill and the
    /// liquidation above as they were. ⚠ BAR MODE ONLY, and it REPLACES the `maint_margin`
    /// liquidation, so [`ProfileBacktest::validate`] refuses it beside a `maint_margin` or
    /// `venue_style_liquidation`, and on a tick profile.
    #[serde(default)]
    pub margin_call: Option<ShortfallCover>,
    /// Ceiling on concurrently open positions. ⚠ `0` is the engine's UNLIMITED, not "none" — it is
    /// the default, and it is what every profile written before this key did.
    #[serde(default)]
    pub open_positions_max: usize,
    /// Ceiling on concurrently open LONG positions. ⚠ `0` means unlimited, as above.
    #[serde(default)]
    pub open_long_max: usize,
    /// Ceiling on concurrently open SHORT positions. ⚠ `0` means unlimited, as above.
    #[serde(default)]
    pub open_short_max: usize,
    /// The run's MOUNT leverage cap, the live mount's own (`vike_model::MountBudget::max_leverage`,
    /// decision 0249's leverage arm): the run is its one mount, so an OPENING order that takes the
    /// gross notional of everything the run holds, plus the order, past this many times the sizing
    /// equity is refused whole in the live drain's words (`over-mount-leverage`), before any
    /// pre-trade gate; a reduce is not judged. Absent (the default) is no cap, byte-identical. A
    /// finite figure `>= 1.0`, refused at load otherwise.
    ///
    /// It is a key of the BACKTEST profile's `[risk]` alone: the live run profile's `[risk]` is the account
    /// engine's `RiskLimits`, where a mount figure has no place (decision 0249), so this cap is held here,
    /// beside the gate keys, and never reaches `vike_model::ProfileRisk` (decision 0325).
    #[serde(default)]
    pub mount_leverage_max: Option<f64>,
}

impl Default for ProfileBacktestRisk {
    /// A profile with no `[risk]` table: no gate key, and every backtest key at the default it has when
    /// the table is written.
    fn default() -> Self {
        ProfileBacktestRisk {
            tick_size: None,
            lot_size: None,
            order_value_min: None,
            order_units_min: None,
            order_value_max: None,
            position_value_max: None,
            orders_per_window_max: None,
            orders_window_ms: None,
            leverage_max: None,
            block_reduce_only_overshoot: None,
            equity_reserve_percent: None,
            open_risk_percent_max: None,
            drawdown_size_cut: None,
            drawdown_size_percent_min: None,
            maint_margin: 0.0,
            liquidation_buffer: default_liquidation_buffer(),
            venue_style_liquidation: false,
            margin_call: None,
            open_positions_max: 0,
            open_long_max: 0,
            open_short_max: 0,
            mount_leverage_max: None,
        }
    }
}

impl ProfileBacktestRisk {
    /// **The pre-trade gate's limits, when the profile states any**: the eleven gate keys as the live
    /// `[risk]` type, `None` when the profile states none of them (no gate is armed). Built field by field
    /// with no `..Default`, so a key added to or taken from [`ProfileRisk`] is a compile error here until
    /// this table reads it too.
    pub fn limits(&self) -> Option<ProfileRisk> {
        let stated = self.tick_size.is_some()
            || self.lot_size.is_some()
            || self.order_value_min.is_some()
            || self.order_units_min.is_some()
            || self.order_value_max.is_some()
            || self.position_value_max.is_some()
            || self.orders_per_window_max.is_some()
            || self.orders_window_ms.is_some()
            || self.leverage_max.is_some()
            || self.block_reduce_only_overshoot.is_some()
            || self.equity_reserve_percent.is_some();
        stated.then(|| ProfileRisk {
            tick_size: self.tick_size,
            lot_size: self.lot_size,
            order_value_min: self.order_value_min,
            order_units_min: self.order_units_min,
            order_value_max: self.order_value_max,
            position_value_max: self.position_value_max,
            orders_per_window_max: self.orders_per_window_max,
            orders_window_ms: self.orders_window_ms.unwrap_or_default(),
            leverage_max: self.leverage_max,
            block_reduce_only_overshoot: self.block_reduce_only_overshoot.unwrap_or_default(),
            equity_reserve_percent: self.equity_reserve_percent.unwrap_or_default(),
            // never the gate's: refused at load on the simulator ([`Self::account_rule_stated`]), handed to the core's
            // drain on the core ([`Self::account_rules`])
            open_risk_percent_max: None,
            drawdown_size_cut: None,
            drawdown_size_percent_min: None,
            // ⚠ never the gate's either (RISK-10, the owner's answer 2 of 2026-12-28): on the simulator the three
            // open-position limits are its fill lane's own (`vike_simulator::StrategyEngineConfig::max_open_positions`
            // and its twins); stated here they would arm its `RiskGate` on a `[risk]` that states only them and judge
            // the limit twice by two rules, moving the simulator's numbers
            open_positions_max: None,
            open_long_max: None,
            open_short_max: None,
        })
    }

    /// The first account rule of `[risk]` this profile states, by its dotted path and its key: what
    /// [`ProfileBacktest::validate`] refuses, since the simulator does not run the account rules
    /// (`vike_model::AccountRules`).
    pub(crate) fn account_rule_stated(&self) -> Option<(&'static str, &'static str)> {
        [
            ("risk.open_risk_percent_max", "open_risk_percent_max", self.open_risk_percent_max),
            ("risk.drawdown_size_cut", "drawdown_size_cut", self.drawdown_size_cut),
            (
                "risk.drawdown_size_percent_min",
                "drawdown_size_percent_min",
                self.drawdown_size_percent_min,
            ),
        ]
        .into_iter()
        .find_map(|(path, key, value)| value.map(|_| (path, key)))
    }

    /// The account rules this profile states, `None` when it states none: what a run on the core hands its
    /// drain (`vike_core::CoreConfig::account_rules`), built by the live rule itself (`ProfileRisk::account_rules`)
    /// over the three keys.
    pub(crate) fn account_rules(&self) -> Option<vike_model::AccountRules> {
        ProfileRisk {
            open_risk_percent_max: self.open_risk_percent_max,
            drawdown_size_cut: self.drawdown_size_cut,
            drawdown_size_percent_min: self.drawdown_size_percent_min,
            ..ProfileRisk::default()
        }
        .account_rules()
    }

    /// The margin call `maint_margin` arms, `None` at `0` (no margin call): the live watchdog's terms at that
    /// maintenance rate, held over it by `liquidation_buffer`, its warning band the default. Every engine asks the one
    /// rule of them (`vike_risk::margin_call::check_margin_call`): a run on the core hands them its watchdog
    /// (`vike_core::CoreConfig::margin_call`), the vector kernel its bar loop; the simulator reads the same two keys.
    pub(crate) fn maint_margin_call(&self) -> Option<vike_model::MarginCallConfig> {
        (self.maint_margin > 0.0).then(|| vike_model::MarginCallConfig {
            maintenance_margin_requirement: self.maint_margin,
            buffer: self.liquidation_buffer,
            ..vike_model::MarginCallConfig::default()
        })
    }

    /// Whether the profile states a gate key OTHER than `leverage_max`: what
    /// [`ProfileBacktestRun::clamp_to_leverage`] refuses beside it, since the clamp builds no gate to read one.
    pub(crate) fn states_a_limit_beside_leverage(&self) -> bool {
        ProfileBacktestRisk { leverage_max: None, ..*self }.limits().is_some()
    }
}

/// `[risk.margin_call]`'s numbers as [`ShortfallCover::validate`] judges them, refused naming the
/// key: what [`ProfileBacktest::validate`] and the run's `StrategyEngineConfig` both read.
pub(crate) fn checked_margin_call(call: ShortfallCover) -> Result<ShortfallCover, HarnessError> {
    call.validate()
        .map_err(|e| HarnessError::from(RefusalBacktestProfile::RiskMarginCallRefused { e }))?;
    Ok(call)
}

/// The HARNESS default for [`ProfileBacktestRisk::liquidation_buffer`], equal to `StrategyEngineConfig::default()`'s `0.10`.
/// ⚠ Do not replace with `#[serde(default)]`: that yields `0.0` and arms liquidation at the
/// maintenance line with no cushion.
fn default_liquidation_buffer() -> f64 {
    0.10
}
