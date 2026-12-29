//! `ProfileRisk` / `ProfileRiskError` — the TOML `[risk]` → [`RiskLimits`] converter, gated on a
//! [`GridFetch`] (`risk/grid.rs`).
//! It lives in vike-model, at the bottom of the graph, so `vike-backtest` (which sat ALONGSIDE
//! `vike-core` and could not depend on it, until decision 0090's amendment of 2026-12-21) and
//! `vike-config` (which cannot link the exec layer) share the ONE converter paper and live use rather
//! than growing a second one that drifts.
//!
//! ## Two owners, one struct: the venue's instrument grid vs the operator's risk budget
//!
//! [`RiskLimits`] holds two separate concerns in one struct: `tick_size`/`lot_size`/`min_qty`/
//! `min_notional` (the **venue**'s instrument grid, populated by `RiskLimits::from_properties`
//! from a real fetch at mount; `[risk]` spells the last two `order_units_min`/`order_value_min`) and
//! everything else (the **operator**'s risk budget, which a `[risk]` TOML section sets). **THE RULE: the venue owns the instrument grid; the operator owns
//! the risk budget. Neither overwrites the other.** A reference risk engine (instrument
//! limits and engine-config limits as separate checks in one pass) and LEAN
//! (`SymbolProperties` vs `RiskManagementModel`) keep the same two concerns apart.
//!
//! [`ProfileRisk::apply_to`] is the enforcement point: a profile that sets a venue-owned field
//! while a real grid was fetched is a **config error at load** (`Err` naming the offending key) —
//! never a silent clamp, which is how an operator sets a limit that never takes effect and never
//! learns. The one exception — a profile MAY supply the instrument fields when no grid was fetched
//! (the `make_engine` permissive-default fallback after a fetch failure, or a backtest/paper
//! mount) — is gated on the caller passing [`GridFetch::NoGridFetched`], never inferred from a
//! field happening to be `None`.
//!
//! A mount derives the [`GridFetch`] from the TIER of the account it mounts
//! ([`GridFetch::for_tier`]: a `paper` account fetches no grid, a `demo`/`live` one fetches the
//! venue's — decision 0156 item 7); a run profile states no tier of its own, so a profile that sets
//! a venue-owned field is refused on every `demo`/`live` account it reaches, here, at mount.
//! `vike-backtest`'s `ProfileBacktest` always merges as [`GridFetch::NoGridFetched`] and rejects
//! `orders_per_window_max` at load: a wall-clock throttle is meaningless in sim time
//! (`OrderBrokerSimulator::build_risk_gate` always disarms it).
//!
//! ## One leverage concept, one name: `leverage_max` (issue #822)
//!
//! `[risk]` exposes **`leverage_max` only**; [`ProfileRisk::initial_margin_requirement`] converts it
//! (`initial_margin = 1.0 / leverage_max`) at THIS config edge into the field the buying-power check reads,
//! which keeps the serde name it has always had — renaming it would change
//! `vike_execution::state_hash` and break journal replay. `[risk] initial_margin_requirement` is
//! GONE: [`ProfileRisk`] is `deny_unknown_fields`, so a profile still setting it fails LOUDLY at
//! load naming the key. `vike_simulator::OrderBrokerSimulator::build_risk_gate` maps `StrategyEngineConfig::leverage` onto
//! `RiskLimits::initial_margin_requirement` the same way, so "10x" means the same thing in backtest, paper
//! and live. Hummingbot likewise carries one leverage concept, never a "max
//! leverage" pre-trade check beside a margin fraction.
//!
//! ## The profile's words are not the journal's
//!
//! The trading names (step 2, the owner's yes of 2026-12-17) renamed every `[risk]` key to its subject
//! first and its limit last (`order_value_max`, `order_units_min`, `position_value_max`), and the one
//! fraction to a 100-scale percent (`equity_reserve_percent`, divided by 100 on its way into
//! [`RiskLimits::required_free_buying_power_percent`]). [`RiskLimits`] keeps every field name it had:
//! its serde is a JOURNAL format (the crate's `CLAUDE.md`), so only this table's words moved.
//! [`PROFILE_KEY_RENAMES`] is the one list of what moved, which every loader refuses by and the row
//! rename (`vike-trader config rename-keys`) writes by.

use serde::Deserialize;
use std::fmt;

use crate::{GridFetch, RiskLimits};

/// `[risk]` — the pre-trade gate limits. A field-for-field mirror of [`RiskLimits`] (kept as a
/// mirror, not the type itself, so unknown-key denial applies inside `[risk]` too);
/// [`ProfileRisk::to_risk_limits`] is the compile-checked conversion.
///
/// ⚠ The FIRST paragraph of each field's doc is published verbatim into
/// `crates/vike-backtest/tests/fixtures/profile.json`, through the `JsonSchema` derive this crate's
/// off-by-default `profile-schema` feature adds.
#[derive(Debug, Clone, PartialEq, Deserialize, Default)]
#[cfg_attr(feature = "profile-schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ProfileRisk {
    pub tick_size: Option<f64>,
    pub lot_size: Option<f64>,
    /// per-order minimum value (notional) floor, in the account's currency (venue grid).
    pub order_value_min: Option<f64>,
    /// per-order minimum quantity floor (venue lot-size grid); checked on the lot-rounded qty.
    pub order_units_min: Option<f64>,
    /// `[risk] order_value_max` — the per-order value (notional) cap the pre-trade gate evaluates
    /// on every order this engine admits, whatever its origin (strategy-emitted,
    /// control-socket-originated, reconcile-originated), but **a position-covered reduce**, which
    /// passes it and stays judged by `position_value_max`. It lands verbatim in
    /// [`RiskLimits::max_notional_per_order`] and is denied as `over-max-notional`.
    ///
    /// ⚠ **The `policy.order_value_max` row carries a ceiling of this exact NAME that judges
    /// a DIFFERENT ACT**: it guards only the EDGE surfaces a human types at, and
    /// `vike_tradehub_core::AdapterPolicy::from` drops it before it can reach a [`RiskLimits`]. Nothing
    /// compares the two numbers at load, mount or submit;
    /// `vike_config::ceilings::PRE_TRADE_CEILINGS` is the authority for both rows, and
    /// `vike-trader config show` renders it.
    ///
    /// Absent is NOT "uncapped" on a live-intent venue: `vike_tradehub_core::require_live_risk_budget`
    /// refuses the mount pre-connect naming this key.
    pub order_value_max: Option<f64>,
    /// `[risk] position_value_max` — cap on **ONE SYMBOL's** projected open value (notional) at
    /// **ONE VENUE**, in the account's quote currency: one position, never an account-wide,
    /// cross-symbol or cross-venue total (the account's is the `policy.account_positions_value_max`
    /// row). It lands verbatim in [`RiskLimits::max_total_exposure`], whose doc is the authority on
    /// the scope and on the test that pins it.
    pub position_value_max: Option<f64>,
    /// the order throttle's count of orders per window (`orders_window_ms`).
    pub orders_per_window_max: Option<usize>,
    /// throttle window (ms); only active when `orders_per_window_max` is set
    #[serde(default)]
    pub orders_window_ms: i64,
    /// THE leverage knob (>= 1.0), e.g. `10.0` ⇒ 10x. Arms the pre-trade buying-power check by
    /// converting to [`RiskLimits::initial_margin_requirement`] (`1.0 / leverage_max`) — see
    /// [`ProfileRisk::initial_margin_requirement`] and the module doc's "One leverage concept, one name".
    /// Omitted ⇒ the buying-power lane stays off here (a live mount then applies its own
    /// conservative 1× rescue).
    pub leverage_max: Option<f64>,
    #[serde(default)]
    pub block_reduce_only_overshoot: bool,
    /// the share of equity held back from the buying power, in percent (`10` = 10 %), `[0, 100)`
    /// (LEAN's free-buying-power haircut).
    #[serde(default)]
    pub equity_reserve_percent: f64,
    /// `[risk] open_risk_percent_max` — the most of the account's sizing equity, in percent (`6` is 6 %), that every
    /// open position and resting opening order of the account may lose to its protective stop, a strategy's new
    /// opening order included; a position with no stop counts at its whole value. An opening order past it is cut to
    /// what is left, and refused when nothing is (`execution.risk.open_risk_full`). Absent: no such rule.
    ///
    /// An ACCOUNT rule ([`AccountRules`]): the live core's drain judges it, never the pre-trade gate, so it is no
    /// [`RiskLimits`] field. A backtest on the simulator refuses it.
    pub open_risk_percent_max: Option<f64>,
    /// `[risk] drawdown_size_cut` — each 1 % of a strategy's OWN drawdown (its profit and loss, never the account's)
    /// cuts its new opening orders by this many percent: `2` sends 80 % of the asked size at a 10 % drawdown.
    /// Absent: no cut. An account rule, as `open_risk_percent_max`.
    pub drawdown_size_cut: Option<f64>,
    /// `[risk] drawdown_size_percent_min` — the floor of `drawdown_size_cut`, in percent of the asked size (`25`:
    /// never below a quarter). Only beside `drawdown_size_cut`; absent, the cut has no floor.
    pub drawdown_size_percent_min: Option<f64>,
    /// `[risk] open_positions_max` — how many symbols of the ACCOUNT may hold a slot at once (a position, or a live
    /// order that can still open one), whoever opened them: an order that is no covered reduce and would take a NEW
    /// symbol past it is refused when placed (`over-open-positions`); one on a symbol already open passes at the
    /// limit. It lands verbatim in [`RiskLimits::open_positions_max`]. Absent: no limit; `0` is refused at load; at
    /// most 65 535 (the `u16` the limits keep).
    ///
    /// A backtest's `[risk]` states the same key with `0` for no limit (`vike_backtest`'s `ProfileBacktestRisk`).
    pub open_positions_max: Option<u16>,
    /// `[risk] open_long_max` — `open_positions_max` for LONG slots (a long position, or a live buy that can still
    /// open): a buy on a new long symbol past it is refused (`over-open-long`). Absent: no limit.
    pub open_long_max: Option<u16>,
    /// `[risk] open_short_max` — `open_positions_max` for SHORT slots: a sell on a new short symbol past it is
    /// refused (`over-open-short`). Absent: no limit.
    pub open_short_max: Option<u16>,
}

/// **The account rules of `[risk]`** (`open_risk_percent_max`, `drawdown_size_cut`, `drawdown_size_percent_min`): the
/// open-risk ceiling and the drawdown size cut the live core's drain applies to a strategy's opening orders, before it
/// journals them (`vike_risk::account_rules`). Built by [`ProfileRisk::account_rules`]; `None` there is no rule, and
/// every account then trades exactly as before.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AccountRules {
    /// [`ProfileRisk::open_risk_percent_max`].
    pub open_risk_percent_max: Option<f64>,
    /// [`ProfileRisk::drawdown_size_cut`].
    pub drawdown_size_cut: Option<f64>,
    /// [`ProfileRisk::drawdown_size_percent_min`].
    pub drawdown_size_percent_min: Option<f64>,
}

/// **One profile key the trading names renamed** (step 2, the owner's yes of 2026-12-17): the old
/// dotted path, the new one, and what the number is multiplied by on the way. An old key is REFUSED
/// wherever a run starts or a stored row loads, in words naming the new key and its number; it is
/// never read, and no alias of it is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProfileKeyRename {
    /// The dotted path the key had (`risk.max_leverage`).
    pub old: &'static str,
    /// The dotted path it has now (`risk.leverage_max`).
    pub new: &'static str,
    /// The power of ten the number is multiplied by: `0` the same number, `2` a fraction become a
    /// 100-scale percent, `3` seconds become milliseconds.
    pub times_pow10: u32,
}

/// **Every profile key the trading names renamed**: the `[risk]` table (this file, and the one key
/// only a backtest's `[risk]` holds), `[guards]` (the daemon run part, `vike_config::ProfileGuards`),
/// `[account]`, `[exchange.resolution]` and `[report]` (a backtest profile). The one list the loaders refuse by (`vike_config::ProfileRun::from_toml_str`,
/// `vike_backtest`'s profile parse) and the row rename writes by.
pub const PROFILE_KEY_RENAMES: &[ProfileKeyRename] = &[
    ProfileKeyRename { old: "risk.min_notional", new: "risk.order_value_min", times_pow10: 0 },
    ProfileKeyRename { old: "risk.min_qty", new: "risk.order_units_min", times_pow10: 0 },
    ProfileKeyRename {
        old: "risk.max_notional_per_order",
        new: "risk.order_value_max",
        times_pow10: 0,
    },
    ProfileKeyRename {
        old: "risk.max_total_exposure",
        new: "risk.position_value_max",
        times_pow10: 0,
    },
    ProfileKeyRename {
        old: "risk.max_orders_per_window",
        new: "risk.orders_per_window_max",
        times_pow10: 0,
    },
    ProfileKeyRename { old: "risk.window_ms", new: "risk.orders_window_ms", times_pow10: 0 },
    ProfileKeyRename { old: "risk.max_leverage", new: "risk.leverage_max", times_pow10: 0 },
    // A backtest's own `[risk]` key (`vike_backtest`'s `ProfileBacktestRisk`, the owner's yes of 2026-12-18), then the
    // three open-position limits both `[risk]` tables state (RISK-10).
    ProfileKeyRename {
        old: "risk.max_mount_leverage",
        new: "risk.mount_leverage_max",
        times_pow10: 0,
    },
    ProfileKeyRename {
        old: "risk.max_open_positions",
        new: "risk.open_positions_max",
        times_pow10: 0,
    },
    ProfileKeyRename { old: "risk.max_open_long", new: "risk.open_long_max", times_pow10: 0 },
    ProfileKeyRename { old: "risk.max_open_short", new: "risk.open_short_max", times_pow10: 0 },
    ProfileKeyRename {
        old: "risk.required_free_buying_power_percent",
        new: "risk.equity_reserve_percent",
        times_pow10: 2,
    },
    ProfileKeyRename {
        old: "guards.max_drawdown",
        new: "guards.drawdown_percent_max",
        times_pow10: 2,
    },
    ProfileKeyRename { old: "account.cash", new: "account.initial_capital", times_pow10: 0 },
    ProfileKeyRename {
        old: "exchange.resolution.window_secs",
        new: "exchange.resolution.window_ms",
        times_pow10: 3,
    },
    // The closed-trade block's switch (the owner's word of 2026-12-28: `closed_trades = false` read as no closed
    // trades, where it leaves out their statistics alone), a backtest profile's `[report]` key.
    ProfileKeyRename {
        old: "report.closed_trades",
        new: "report.closed_trades_statistics",
        times_pow10: 0,
    },
];

impl ProfileKeyRename {
    /// The rename of the dotted path `old`, `None` for a key that was not renamed.
    #[must_use]
    pub fn of(old: &str) -> Option<&'static ProfileKeyRename> {
        PROFILE_KEY_RENAMES.iter().find(|rename| rename.old == old)
    }

    /// `value` — a number's text as TOML or JSON writes it (`0.07`, `-1_000`, `5e-2`) — as the NEW
    /// key holds it: the decimal point moved [`Self::times_pow10`] places in the TEXT, never a float
    /// product, so `0.07` becomes exactly `7` (`0.07 * 100.0` is `7.000000000000001`) and the new
    /// key, divided back at its reader, is the very double the old one was. `None` for a text that
    /// is not a plain decimal number (`inf`, `nan`, a string).
    #[must_use]
    pub fn new_value(&self, value: &str) -> Option<String> {
        shift_decimal(value, self.times_pow10)
    }
}

/// A plain decimal number's text with its point moved `places` to the right, written with no
/// exponent, no leading zero before a digit and no trailing zero after the point.
fn shift_decimal(text: &str, places: u32) -> Option<String> {
    let text: String = text.trim().chars().filter(|c| *c != '_').collect();
    let (sign, unsigned) = match text.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", text.strip_prefix('+').unwrap_or(&text)),
    };
    let (mantissa, exponent) = match unsigned.split_once(['e', 'E']) {
        Some((m, e)) => (m, e.parse::<i64>().ok()?),
        None => (unsigned, 0),
    };
    let (int, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = format!("{int}{frac}");
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // Where the point stands in `digits` once moved.
    let point = int.len() as i64 + exponent + i64::from(places);
    let width = digits.len() as i64;
    let (whole, fraction) = if point <= 0 {
        (String::new(), format!("{}{digits}", "0".repeat(point.unsigned_abs() as usize)))
    } else if point >= width {
        (format!("{digits}{}", "0".repeat((point - width) as usize)), String::new())
    } else {
        (digits[..point as usize].to_string(), digits[point as usize..].to_string())
    };
    let whole = whole.trim_start_matches('0');
    let fraction = fraction.trim_end_matches('0');
    let whole = if whole.is_empty() { "0" } else { whole };
    let sign = if whole == "0" && fraction.is_empty() { "" } else { sign };
    Some(if fraction.is_empty() {
        format!("{sign}{whole}")
    } else {
        format!("{sign}{whole}.{fraction}")
    })
}

impl ProfileRisk {
    /// This profile's account rules, `None` when it states none of the three keys.
    #[must_use]
    pub fn account_rules(&self) -> Option<AccountRules> {
        let rules = AccountRules {
            open_risk_percent_max: self.open_risk_percent_max,
            drawdown_size_cut: self.drawdown_size_cut,
            drawdown_size_percent_min: self.drawdown_size_percent_min,
        };
        (rules != AccountRules::default()).then_some(rules)
    }

    /// **The `[risk]` table's keys, in declaration order** — serde's own derived field list,
    /// asked of the derive rather than written down beside it (`vike_utility::serde_fields`).
    /// vike-config's `[risk]` mirror and `vike-trader config show` enumerate it, so neither carries
    /// a roster that could drift from this struct.
    #[must_use]
    pub fn keys() -> &'static [&'static str] {
        vike_utility::serde_fields::declared_fields::<Self>()
    }

    /// The initial-margin fraction [`RiskLimits::initial_margin_requirement`] stores, derived from this
    /// profile's operator-facing [`ProfileRisk::leverage_max`]: `initial_margin = 1.0 / leverage_max`
    /// (`10.0` ⇒ `0.1`). `None` ⇒ the buying-power check stays disarmed.
    ///
    /// GUARD: a non-finite or `< 1.0` leverage is nonsense (`0.0` divides by zero; a negative gives
    /// a NEGATIVE margin requirement, i.e. unbounded buying power). It is rejected at load by
    /// `vike_config::ProfileRun::validate` AND by [`ProfileRisk::apply_to`]; here, on the two
    /// INFALLIBLE paths a hand-built `ProfileRisk` reaches, it degrades to the most conservative
    /// reading, `Some(1.0)` (1×), never to `None` (gate off) and never to a negative fraction.
    pub fn initial_margin_requirement(&self) -> Option<f64> {
        match self.leverage_max {
            Some(leverage) if leverage.is_finite() && leverage >= 1.0 => Some(1.0 / leverage),
            Some(_) => Some(1.0),
            None => None,
        }
    }

    /// [`ProfileRisk::equity_reserve_percent`] as the FRACTION
    /// [`RiskLimits::required_free_buying_power_percent`] holds (`10` ⇒ `0.1`): divided here, at the
    /// config edge, the one place the two scales meet.
    #[must_use]
    pub fn equity_reserve_fraction(&self) -> f64 {
        self.equity_reserve_percent / 100.0
    }

    /// This profile with its [`ProfileRisk::leverage_max`] NARROWED by a box-wide leverage
    /// `ceiling` (the settings row `policy.leverage_max`, `vike_config::Policy::leverage_max`) —
    /// the ONE site that row is enforced at, so that everything derived from the profile's leverage
    /// follows it by construction: the pre-trade buying-power lane
    /// ([`ProfileRisk::initial_margin_requirement`], `initial_margin = 1.0 / leverage_max`) and the account leverage each
    /// perp venue's bridge posts (`vike_bridge_core::leverage::resolve_startup_leverage`, which
    /// must never disagree with the gate).
    ///
    /// **It only ever LOWERS a number, and never sets one.**
    ///
    /// * `leverage_max` above the `ceiling` becomes the `ceiling`;
    /// * at or under it, or with no `ceiling` (`None`, the ordinary box: the row is absent), the
    ///   profile comes back UNCHANGED, field for field;
    /// * a profile that names NO `leverage_max` comes back unchanged too. Its buying-power lane
    ///   stays at the mount's own `1×` floor (`initial_margin = 1.0`), which no ceiling `>= 1.0` can undercut,
    ///   and each venue keeps its historical account leverage — a ceiling that SET a leverage would
    ///   raise one on every box that wrote it, which is the opposite of a ceiling.
    ///
    /// `ceiling` is the value the settings edge already validated (finite, `>= 1.0`:
    /// `vike_config::Policy::apply`). A hand-built nonsense value cannot loosen anything here:
    /// `f64::min` ignores a NaN operand, and a sub-1 or non-finite leverage already degrades to 1×
    /// in [`ProfileRisk::initial_margin_requirement`].
    #[must_use]
    pub fn narrowed_to_leverage_ceiling(&self, ceiling: Option<f64>) -> ProfileRisk {
        let mut narrowed = self.clone();
        if let (Some(held), Some(cap)) = (self.leverage_max, ceiling) {
            narrowed.leverage_max = Some(held.min(cap));
        }
        narrowed
    }

    /// Build the real [`RiskLimits`]. Constructed field-by-field (NO `..Default`) so a
    /// new `RiskLimits` field is a compile error here — the intended drift alarm.
    pub fn to_risk_limits(&self) -> RiskLimits {
        RiskLimits {
            tick_size: self.tick_size,
            lot_size: self.lot_size,
            min_notional: self.order_value_min,
            min_qty: self.order_units_min,
            max_notional_per_order: self.order_value_max,
            max_total_exposure: self.position_value_max,
            max_orders_per_window: self.orders_per_window_max,
            window_ms: self.orders_window_ms,
            max_leverage: self.leverage_max,
            block_reduce_only_overshoot: self.block_reduce_only_overshoot,
            initial_margin_requirement: self.initial_margin_requirement(),
            symbol_rows: Default::default(),
            required_free_buying_power_percent: self.equity_reserve_fraction(),
            // Pre-trade impact knobs stay OFF here: only `RiskGate::check_with_book` consults
            // them and the runtime hands the gate no book yet, so a `[risk]` knob would be inert
            // and misleading. Surfacing them belongs with that wiring.
            max_slippage_bps: None,
            require_fillable: false,
            // The price collar stays OFF too, for the same reason: surfacing it belongs with the
            // operator-facing wiring (a per-symbol band table).
            price_collar: None,
            deny_unadmitted_symbols: false,
            // a profile states no venue's banded grid (`RiskLimits::from_properties` carries one)
            tick_bands: None,
            // ⚠ NOT a profile field, and deliberately never one: the ACCOUNT-aggregate ceiling is
            // a property of the BOX and its wallet, not of the strategy run pointed at it. It
            // arrives from the `policy.account_positions_value_max` row through `vike_tradehub_core::AdapterPolicy`
            // (`vike_config::Policy::account_positions_value_max` carries the argument); accepting it
            // here too would give one ceiling two authorities, one swappable with `--profile`.
            max_account_exposure: None,
            // ⚠ NOT a profile field either, for the same reason
            // (`vike_config::Policy::sizing_equity_max`).
            max_sizing_equity: None,
            open_positions_max: self.open_positions_max,
            open_long_max: self.open_long_max,
            open_short_max: self.open_short_max,
        }
    }

    /// The `risk.*` keys naming the venue-owned instrument fields THIS profile sets — a list, so
    /// the split from the operator-owned fields is visible as data rather than branch logic.
    /// `pub`: `vike-core::ProfileRun::validate`'s `mode = "live"` structural gate calls it too.
    pub fn venue_owned_fields_set(&self) -> Vec<&'static str> {
        [
            ("risk.tick_size", self.tick_size.is_some()),
            ("risk.lot_size", self.lot_size.is_some()),
            ("risk.order_units_min", self.order_units_min.is_some()),
            ("risk.order_value_min", self.order_value_min.is_some()),
        ]
        .into_iter()
        .filter_map(|(name, set)| set.then_some(name))
        .collect()
    }

    /// Merge this profile's OPERATOR-owned risk budget onto `base` — a [`RiskLimits`]
    /// already built by the mount (typically `RiskLimits::from_properties`, or the
    /// permissive `RiskLimits::new` default after a failed fetch) — without letting
    /// either side silently overwrite the other's concern (the module doc's "Two owners, one
    /// struct").
    ///
    /// Behavior, by field group:
    /// - **Venue-owned** (`tick_size`/`lot_size`/`order_units_min`/`order_value_min`): under
    ///   [`GridFetch::VenueFetched`], this profile setting ANY of them is a config error — `Err`
    ///   naming every offending key — and a successful result keeps `base`'s. Under
    ///   [`GridFetch::NoGridFetched`] the profile's own instrument fields become the result's.
    /// - **Operator-owned** (everything [`ProfileRisk::to_risk_limits`] also sets from this
    ///   profile, plus the `initial_margin_requirement` DERIVED from `leverage_max`): always this profile's.
    /// - **Neither side's concern** (`initial_margin_by_symbol` — a live `Command::SetMargin` override or a
    ///   symbol admission's own margin rate; the
    ///   book-impact knobs; the price collar; and `max_account_exposure`/`max_sizing_equity`, which
    ///   belong to a THIRD owner, the policy file via `vike_tradehub_core::AdapterPolicy`): carried over
    ///   from `base` untouched.
    pub fn apply_to(
        &self,
        base: RiskLimits,
        grid: GridFetch,
    ) -> Result<RiskLimits, ProfileRiskError> {
        if grid == GridFetch::VenueFetched {
            let offending = self.venue_owned_fields_set();
            if !offending.is_empty() {
                return Err(ProfileRiskError::Validation(format!(
                    "profile sets venue-owned instrument field(s) [{}] but a real venue grid was \
                     fetched at mount — the venue owns tick_size/lot_size/order_units_min/order_value_min, \
                     the operator owns the risk budget, and neither may silently overwrite the \
                     other. Remove {} from `[risk]`, or mount with no fetched grid if you meant \
                     the profile to be authoritative for the instrument fields.",
                    offending.join(", "),
                    if offending.len() == 1 { "it" } else { "them" }
                )));
            }
        }

        // `orders_window_ms` is taken from THIS profile only when it sets the throttle; otherwise
        // `base`'s window carries through. It is `#[serde(default)]` on an `i64`, so an unset key
        // parses to `0`: taking it unconditionally would zero `base`'s real window
        // (`RiskLimits::new`'s 1000) whenever ANY profile merges in — cutoff == now, a throttle
        // that looks armed and never trips. The positivity check mirrors `ProfileRun::validate`'s,
        // which lives in another crate and is skippable by building a bare `ProfileRisk`.
        let window_ms = match self.orders_per_window_max {
            Some(n) => {
                if self.orders_window_ms <= 0 {
                    return Err(ProfileRiskError::Validation(format!(
                        "risk.orders_per_window_max = {n} is set but risk.orders_window_ms = {} — \
                         the sliding-window throttle needs a positive window (ms) to have any \
                         cutoff; set risk.orders_window_ms > 0 alongside orders_per_window_max (or \
                         omit both to leave the throttle disabled)",
                        self.orders_window_ms
                    )));
                }
                self.orders_window_ms
            }
            None => base.window_ms,
        };

        // `leverage_max` is ENFORCED (it becomes the `initial_margin_requirement` the buying-power check
        // reads): `0.0` divides by zero and a negative yields a NEGATIVE margin requirement, i.e.
        // unbounded buying power. Rejected here as well as at load, for `orders_window_ms`'s reason.
        if let Some(leverage) = self.leverage_max
            && (!leverage.is_finite() || leverage < 1.0)
        {
            return Err(ProfileRiskError::Validation(format!(
                "risk.leverage_max = {leverage} is not a usable leverage — it must be finite and \
                     >= 1.0 (1.0 = no leverage, 10.0 = 10x). It arms the pre-trade buying-power \
                     check as an initial-margin requirement of 1/leverage_max, so a zero or \
                     negative value would mean infinite or negative buying power; omit the key to \
                     leave the check disarmed"
            )));
        }

        let (tick_size, lot_size, min_qty, min_notional) = match grid {
            GridFetch::VenueFetched => {
                (base.tick_size, base.lot_size, base.min_qty, base.min_notional)
            }
            GridFetch::NoGridFetched => {
                (self.tick_size, self.lot_size, self.order_units_min, self.order_value_min)
            }
        };
        // The venue's banded grid goes with the venue's tick, never with the profile's.
        let tick_bands = match grid {
            GridFetch::VenueFetched => base.tick_bands,
            GridFetch::NoGridFetched => None,
        };

        // Field-by-field (NO `..base`/`..Default`), so a new `RiskLimits` field is a compile
        // error HERE too: a second, independent drift alarm.
        Ok(RiskLimits {
            tick_size,
            lot_size,
            min_notional,
            min_qty,
            max_notional_per_order: self.order_value_max,
            max_total_exposure: self.position_value_max,
            max_orders_per_window: self.orders_per_window_max,
            window_ms,
            max_leverage: self.leverage_max,
            block_reduce_only_overshoot: self.block_reduce_only_overshoot,
            initial_margin_requirement: self.initial_margin_requirement(),
            symbol_rows: base.symbol_rows,
            required_free_buying_power_percent: self.equity_reserve_fraction(),
            max_slippage_bps: base.max_slippage_bps,
            require_fillable: base.require_fillable,
            price_collar: base.price_collar,
            deny_unadmitted_symbols: base.deny_unadmitted_symbols,
            tick_bands,
            // Carried from `base`, never from this profile — a THIRD owner's field (the policy
            // file's, via `vike_tradehub_core::AdapterPolicy`). Were this `None`, merging a profile that
            // never mentions the key would silently disarm the box's account ceiling.
            max_account_exposure: base.max_account_exposure,
            // Carried from `base` for the same reason (the box's equity ceiling).
            max_sizing_equity: base.max_sizing_equity,
            open_positions_max: self.open_positions_max,
            open_long_max: self.open_long_max,
            open_short_max: self.open_short_max,
        })
    }

    /// Merge ONLY this profile's OPERATOR-owned fields onto `base`, ignoring — never rejecting —
    /// any venue-owned instrument field this profile might also (illegally) set; `base`'s own
    /// `tick_size`/`lot_size`/`min_qty`/`min_notional` are always kept. Infallible, unlike
    /// [`ProfileRisk::apply_to`].
    ///
    /// `vike-tradehub-core`'s live merge site falls back to this when `apply_to` rejects a profile under
    /// [`GridFetch::VenueFetched`]: one illegal venue field must drop only itself, never mount the
    /// operator's ENTIRE risk budget unarmed.
    pub fn apply_operator_budget_only(&self, base: RiskLimits) -> RiskLimits {
        let window_ms = match self.orders_per_window_max {
            Some(_) if self.orders_window_ms > 0 => self.orders_window_ms,
            _ => base.window_ms,
        };
        RiskLimits {
            tick_size: base.tick_size,
            lot_size: base.lot_size,
            min_notional: base.min_notional,
            min_qty: base.min_qty,
            max_notional_per_order: self.order_value_max,
            max_total_exposure: self.position_value_max,
            // Only reached when `apply_to` already errored on an UNRELATED field, so a throttle
            // whose window is still non-positive degrades to disarmed (`None`) rather than
            // raising a second error.
            max_orders_per_window: if window_ms > 0 { self.orders_per_window_max } else { None },
            window_ms,
            max_leverage: self.leverage_max,
            block_reduce_only_overshoot: self.block_reduce_only_overshoot,
            initial_margin_requirement: self.initial_margin_requirement(),
            symbol_rows: base.symbol_rows,
            required_free_buying_power_percent: self.equity_reserve_fraction(),
            max_slippage_bps: base.max_slippage_bps,
            require_fillable: base.require_fillable,
            price_collar: base.price_collar,
            deny_unadmitted_symbols: base.deny_unadmitted_symbols,
            // `base`'s tick, so `base`'s banded grid
            tick_bands: base.tick_bands,
            // From `base`, as in `apply_to`: a REJECTED profile must not take the box's account
            // ceiling down with it.
            max_account_exposure: base.max_account_exposure,
            // From `base`, likewise for the box's equity ceiling.
            max_sizing_equity: base.max_sizing_equity,
            open_positions_max: self.open_positions_max,
            open_long_max: self.open_long_max,
            open_short_max: self.open_short_max,
        }
    }
}

/// A run-profile loader failure — distinct kinds so a caller can tell a bad key from a bad value.
/// ONE type shared with `vike-core::ProfileRun`'s loaders, which name it here
/// (`vike-backtest::ProfileBacktest` uses its own `HarnessError`); this module needs it only as
/// [`ProfileRisk::apply_to`]'s error type. There is no I/O kind: a run profile is loaded from the
/// rendered text of a settings row, never from a file (decision 0111).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileRiskError {
    /// TOML syntax / type / unknown-field error (the DENY policy surfaces here)
    Parse(String),
    /// syntactically valid but semantically nonsensical (e.g. a `leverage_max` below 1.0)
    Validation(String),
}

impl fmt::Display for ProfileRiskError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProfileRiskError::Parse(m) => write!(f, "run profile parse error: {m}"),
            ProfileRiskError::Validation(m) => write!(f, "run profile validation error: {m}"),
        }
    }
}

impl std::error::Error for ProfileRiskError {}

#[path = "profile_tests.rs"]
#[cfg(test)]
mod profile_tests;
