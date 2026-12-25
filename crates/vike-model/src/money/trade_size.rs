//! [`TradeSize`], how big an entry is: a STRATEGY setting (the owner's word of 2026-12-16, the trade-size
//! spec of 2026-12-17), one value for a file's header (`[params.size]`, `type = "size"`), a run's
//! `[strategy.params] size`, a Rust rule and a Rhai script. Five kinds, each a TOML key and a constructor of the
//! same word: [`percent_of_equity`], [`order_value`] (money in the account's currency), [`order_units`] (units:
//! coins, shares, contracts, lots), [`percent_risk`] (a percent of equity lost to the entry's protective stop) and
//! [`percent_risk_atr`] (a percent of equity lost per one ATR of the rule's own bars, `atr` the ATR's length).
//! The kinds are closed: a caller builds one by its function and reads it by [`TradeSize::word`],
//! [`TradeSize::amount`] and [`TradeSize::atr`], never by a variant.
//!
//! **One money law** ([`TradeSize::units`]), the order layer's and no second formula (`crates/vike-model/CLAUDE.md`'s
//! "What one unit of quantity is worth"): a unit's worth is [`ContractValue::unit_value`], a percent of equity
//! [`share_quantity`] with the commission in it, a loss to the stop [`ContractValue::move_risk`] and per ATR
//! [`ContractValue::move_risk_against`]; every kind but `order_units` is floored to the lot step
//! ([`floor_to_step`]), and one that floors below one lot answers [`TradeSizeShort::BelowLot`], never `0`.
//! `order_units` is the units as stated, never floored: an explicit `.size(x)` keeps the meaning it had.
//!
//! **Where the size an entry takes comes from** ([`TradeSize::resolve`]): the run's `size`, else the header's
//! `[params.size] default`, else [`TRADE_SIZE_DEFAULT`] (10% of equity). Each reading is refused in the words of
//! [`RefusalTradeSize`], which name the fix.

use serde::{Deserialize, Serialize};

use crate::params::{ParamValue, Params};
use crate::{Commission, CommissionUnit, ContractValue, floor_to_step, share_quantity};

vike_utility::word_enum! {
    /// The five kinds, each its TOML key and its constructor's name. Its serde tag is its word
    /// (`crates/vike-model/src/money/trade_size_tests.rs`).
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
    #[serde(rename_all = "snake_case")]
    enum TradeSizeKind {
        PercentOfEquity => "percent_of_equity",
        OrderValue => "order_value",
        OrderUnits => "order_units",
        PercentRisk => "percent_risk",
        PercentRiskAtr => "percent_risk_atr",
    }
}

/// How big an entry is: one of the five kinds and its number, and for `percent_risk_atr` the ATR's length.
/// Built by its kind's function; on a wire `{"kind": "percent_of_equity", "amount": 10.0}`, `"atr"` beside
/// `percent_risk_atr` alone. `Display` is the TOML a run writes: `{ percent_of_equity = 10 }`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct TradeSize {
    kind: TradeSizeKind,
    amount: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    atr: Option<u32>,
}

/// What an entry that states no size takes when neither the run nor the header names one: 10% of equity.
pub const TRADE_SIZE_DEFAULT: TradeSize = percent_of_equity(10.0);

/// The ATR length `percent_risk_atr` takes when its `atr` is not stated.
pub const TRADE_SIZE_ATR_DEFAULT: u32 = 14;

/// `percent` percent of the account's equity (`10.0` is 10%), the commission in it.
pub const fn percent_of_equity(percent: f64) -> TradeSize {
    TradeSize { kind: TradeSizeKind::PercentOfEquity, amount: percent, atr: None }
}

/// `money` in the account's currency, worth that at the entry's price.
pub const fn order_value(money: f64) -> TradeSize {
    TradeSize { kind: TradeSizeKind::OrderValue, amount: money, atr: None }
}

/// `units` units: coins, shares, contracts or lots, as stated.
pub const fn order_units(units: f64) -> TradeSize {
    TradeSize { kind: TradeSizeKind::OrderUnits, amount: units, atr: None }
}

/// The size that loses `percent` percent of equity if the entry's protective stop fills.
pub const fn percent_risk(percent: f64) -> TradeSize {
    TradeSize { kind: TradeSizeKind::PercentRisk, amount: percent, atr: None }
}

/// The size that loses `percent` percent of equity on a move of one ATR over `atr` of the rule's own bars.
pub const fn percent_risk_atr(percent: f64, atr: u32) -> TradeSize {
    TradeSize { kind: TradeSizeKind::PercentRiskAtr, amount: percent, atr: Some(atr) }
}

/// A bare number is units: `.size(2.0)` is `order_units(2.0)`.
impl From<f64> for TradeSize {
    fn from(units: f64) -> Self {
        order_units(units)
    }
}

/// What `vike_tactics::TacticsSizing::order_units_for` answers, as an entry's size: the units it worked out, or the
/// size it handed back (a `percent_risk` or `percent_risk_atr` size, which needs the entry's stop or ATR), which the
/// entry then works out itself.
impl From<Result<f64, TradeSize>> for TradeSize {
    fn from(worked_out: Result<f64, TradeSize>) -> Self {
        worked_out.map_or_else(|handed_back| handed_back, order_units)
    }
}

/// Where the size an entry stating none takes came from ([`TradeSize::resolve`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum TradeSizeFrom {
    /// The run's `[strategy.params] size`.
    Run,
    /// The file header's `[params.size] default`.
    Header,
    /// Neither: [`TRADE_SIZE_DEFAULT`].
    Default,
}

vike_utility::word_enum! { impl TradeSizeFrom { Run => "run", Header => "header", Default => "default", } }

/// The size an entry stating none takes in a run, and where it came from: a run report's `trade_size`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct TradeSizeChosen {
    /// The size.
    pub size: TradeSize,
    /// Its source.
    pub from: TradeSizeFrom,
}

/// What a size is worked out from at an entry ([`TradeSize::units`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TradeSizeAt {
    /// The entry's price: the last price for a market entry, its level for a stop or a limit.
    pub price: f64,
    /// `+1` a buy, `-1` a sell.
    pub side: i32,
    /// The account's equity.
    pub equity: f64,
    /// What one unit of the symbol is worth.
    pub value: ContractValue,
    /// The commission the header states, reserved in a `percent_of_equity` size.
    pub commission: Commission,
    /// The lot step the size is floored to; `None` (or not above zero) floors nothing.
    pub step: Option<f64>,
    /// The protective stop's level, for `percent_risk`.
    pub stop: Option<f64>,
    /// The ATR over the size's own length, for `percent_risk_atr`; `NaN` before it has its bars.
    pub atr: f64,
}

/// Why a size gives no units at an entry ([`TradeSize::units`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TradeSizeShort {
    /// It floors below one lot (or to nothing).
    BelowLot,
    /// `percent_risk` with no protective stop stated for the entry.
    NeedsStop,
    /// `percent_risk` with a stop on the entry's side of its price, or at it.
    StopWrongSide,
    /// `percent_risk_atr` before the ATR has its bars, or with an ATR that moves nothing.
    NeedsAtr,
}

impl TradeSize {
    /// The kinds' words, each a TOML key and a constructor.
    pub const KIND_WORDS: [&'static str; 5] = TradeSizeKind::WORDS;

    /// Its kind's word: `percent_of_equity`, `order_value`, `order_units`, `percent_risk` or `percent_risk_atr`.
    pub const fn word(self) -> &'static str {
        self.kind.word()
    }

    /// Its number: the percent, the money or the units.
    pub const fn amount(self) -> f64 {
        self.amount
    }

    /// The ATR's length, `percent_risk_atr`'s alone.
    pub const fn atr(self) -> Option<u32> {
        self.atr
    }

    /// The units an `order_units` size states; `None` for every other kind, whose units an entry works out.
    pub const fn stated_units(self) -> Option<f64> {
        match self.kind {
            TradeSizeKind::OrderUnits => Some(self.amount),
            _ => None,
        }
    }

    /// Whether it is `percent_risk`, sized from the protective stop its entry's exit states.
    pub const fn needs_stop(self) -> bool {
        matches!(self.kind, TradeSizeKind::PercentRisk)
    }

    /// The units it is at `at` (the module doc's law): `order_units` as stated, every other kind floored to the
    /// step and above zero, else why not.
    pub fn units(self, at: &TradeSizeAt) -> Result<f64, TradeSizeShort> {
        let share = self.amount / 100.0;
        let unit = || at.value.unit_value(at.price, 1.0).unwrap_or(0.0);
        let units = match self.kind {
            TradeSizeKind::OrderUnits => return Ok(self.amount),
            TradeSizeKind::PercentOfEquity => {
                let (rate, per_unit, per_order) = match at.commission.counted() {
                    Some((pct, CommissionUnit::Percent)) => (pct / 100.0, 0.0, 0.0),
                    Some((c, CommissionUnit::PerContract)) => (0.0, c, 0.0),
                    Some((c, CommissionUnit::PerOrder)) => (0.0, 0.0, c),
                    // shortcut: a probability-scaled or uncounted schedule reserves nothing in a size; upgrade when a rule states one.
                    _ => (0.0, 0.0, 0.0),
                };
                share_quantity(share, at.equity, unit(), rate, per_unit, per_order)
            }
            TradeSizeKind::OrderValue => {
                let unit = unit();
                if unit != 0.0 { self.amount / unit } else { 0.0 }
            }
            TradeSizeKind::PercentRisk => {
                let stop = at.stop.ok_or(TradeSizeShort::NeedsStop)?;
                // a long's stop below its price, a short's above; NaN and the price itself are neither
                let room = (at.price - stop) * f64::from(at.side);
                if room.is_nan() || room <= 0.0 {
                    return Err(TradeSizeShort::StopWrongSide);
                }
                share * at.equity / at.value.move_risk(at.price, stop)
            }
            TradeSizeKind::PercentRiskAtr => {
                let risk = Some(at.atr)
                    .filter(|atr| *atr > 0.0)
                    .and_then(|atr| at.value.move_risk_against(at.price, at.side, atr))
                    .filter(|risk| *risk > 0.0)
                    .ok_or(TradeSizeShort::NeedsAtr)?;
                share * at.equity / risk
            }
        };
        let floored =
            at.step.filter(|step| *step > 0.0).map_or(units, |step| floor_to_step(units, step));
        if floored > 0.0 && floored.is_finite() {
            Ok(floored)
        } else {
            Err(TradeSizeShort::BelowLot)
        }
    }

    /// The size a param value states (`at` names where, in the refusal's words): a table of exactly one kind key
    /// whose number is above zero, `atr` (a whole number from 1) beside `percent_risk_atr` alone, which takes
    /// [`TRADE_SIZE_ATR_DEFAULT`] without one.
    pub fn from_param(value: &ParamValue, at: &str) -> Result<TradeSize, RefusalTradeSize> {
        let at = at.to_string();
        let table = match value {
            ParamValue::Table(table) => table,
            ParamValue::Int(_) | ParamValue::Float(_) => {
                let value = value.as_f64().map_or_else(String::new, |n| n.to_string());
                return Err(RefusalTradeSize::BareNumber { at, value });
            }
            other => return Err(RefusalTradeSize::NotATable { at, got: other.type_str().into() }),
        };
        if let Some(key) =
            table.keys().find(|k| *k != "atr" && TradeSizeKind::from_word(k).is_none())
        {
            return Err(RefusalTradeSize::UnknownKey { at, key: key.clone() });
        }
        let kinds: Vec<(TradeSizeKind, &ParamValue)> =
            table.iter().filter_map(|(k, v)| Some((TradeSizeKind::from_word(k)?, v))).collect();
        let [(kind, number)] = kinds.as_slice() else {
            let keys = table.keys().map(String::as_str).collect::<Vec<_>>().join(", ");
            let keys = if keys.is_empty() { "no kind".to_string() } else { keys };
            return Err(RefusalTradeSize::OneKind { at, keys });
        };
        let kind = *kind;
        let amount = match number.as_f64() {
            Some(n) if n.is_finite() && n > 0.0 => n,
            other => {
                let value = other.map_or_else(|| number.type_str().to_string(), |n| n.to_string());
                return Err(RefusalTradeSize::NotPositive { at, kind: kind.word().into(), value });
            }
        };
        match (kind, table.get("atr")) {
            (TradeSizeKind::PercentRiskAtr, None) => {
                Ok(percent_risk_atr(amount, TRADE_SIZE_ATR_DEFAULT))
            }
            (TradeSizeKind::PercentRiskAtr, Some(atr)) => {
                match atr.as_integer().and_then(|n| u32::try_from(n).ok()).filter(|n| *n >= 1) {
                    Some(n) => Ok(percent_risk_atr(amount, n)),
                    None => Err(RefusalTradeSize::AtrNotLength { at, got: Self::shown(atr) }),
                }
            }
            (_, Some(_)) => Err(RefusalTradeSize::AtrBeside { at, kind: kind.word().into() }),
            (_, None) => Ok(TradeSize { kind, amount, atr: None }),
        }
    }

    /// The size an entry that states none takes: the run's `size` (`run`), else the header's `[params.size]
    /// default` (`header`), else [`TRADE_SIZE_DEFAULT`], with where it came from. A run's `percent_risk_atr` that
    /// states no `atr` takes the header's when the header's is `percent_risk_atr` too (an axis changes only its own
    /// key, and a Studio point writes the axis alone), else [`TRADE_SIZE_ATR_DEFAULT`]. `Err` for a value either
    /// states that is no size.
    pub fn resolve(
        run: Option<&ParamValue>,
        header: Option<&ParamValue>,
    ) -> Result<TradeSizeChosen, RefusalTradeSize> {
        if let Some(v) = run {
            let mut size = Self::from_param(v, TRADE_SIZE_RUN_AT)?;
            let atr_unstated = v.as_table().is_some_and(|t| !t.contains_key("atr"));
            let own = header.and_then(|h| Self::from_param(h, TRADE_SIZE_HEADER_AT).ok());
            if let Some(own) = own.filter(|own| atr_unstated && own.kind == size.kind) {
                size.atr = own.atr;
            }
            return Ok(TradeSizeChosen { size, from: TradeSizeFrom::Run });
        }
        if let Some(v) = header {
            let size = Self::from_param(v, TRADE_SIZE_HEADER_AT)?;
            return Ok(TradeSizeChosen { size, from: TradeSizeFrom::Header });
        }
        Ok(TradeSizeChosen { size: TRADE_SIZE_DEFAULT, from: TradeSizeFrom::Default })
    }

    /// Writes one search axis of the size into a run's `params`: `axis` is a kind (`size.order_value`'s
    /// `order_value`) or `atr`, `value` the point's number, `header` the header's `[params.size] default`, which the
    /// axis starts from while `params` state no `size`. The merge rule (the trade-size spec of 2026-12-17): an axis
    /// changes only its own key; an axis of another kind replaces the kind whole, keeping `atr` only for
    /// `percent_risk_atr`. What it writes is read as any run's `size` is ([`Self::resolve`]), refusals included.
    pub fn write_axis(
        params: &mut Params,
        axis: &str,
        value: ParamValue,
        header: Option<&ParamValue>,
    ) {
        let start = params.get("size").or(header).and_then(ParamValue::as_table).cloned();
        let mut size = start.clone().unwrap_or_default();
        if axis == "atr" || start.is_some_and(|t| t.contains_key(axis)) {
            size.insert(axis, value);
        } else {
            let atr = size.remove("atr").filter(|_| axis == TradeSizeKind::PercentRiskAtr.word());
            size = Params::new();
            size.insert(axis, value);
            if let Some(atr) = atr {
                size.insert("atr", atr);
            }
        }
        params.insert("size", ParamValue::Table(size));
    }

    /// A param value as a run wrote it, for a refusal: a number as its digits, anything else its kind.
    fn shown(value: &ParamValue) -> String {
        value.as_f64().map_or_else(|| value.type_str().to_string(), |n| n.to_string())
    }
}

/// What starts a `[paramscan]` axis of the size: `size.order_value`, `size.atr` ([`TradeSize::write_axis`]).
pub const TRADE_SIZE_AXIS_PREFIX: &str = "size.";

/// Where a run's size is read, as a refusal names it.
pub const TRADE_SIZE_RUN_AT: &str = "[strategy.params] size";

/// Where a header's size is read, as a refusal names it.
pub const TRADE_SIZE_HEADER_AT: &str = "[params.size] default";

/// The TOML a run writes: `{ percent_of_equity = 10 }`, `{ percent_risk_atr = 1, atr = 14 }`.
impl std::fmt::Display for TradeSize {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{{ {} = {}", self.word(), self.amount)?;
        if let Some(atr) = self.atr {
            write!(f, ", atr = {atr}")?;
        }
        f.write_str(" }")
    }
}

vike_errors::error_enum! {
    /// A size refused as it is read (a run's `size`, a header's `[params.size]`), each in words naming the fix.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalTradeSize with ids RefusalTradeSizeId {
        /// A bare number: units, a percent or money?
        BareNumber { at: String, value: String } => "size.bare_number":
            "{at} is the bare number {value}: say what {value} is: `size = {{ order_units = {value} }}` for units \
             (coins, shares, contracts, lots), `{{ percent_of_equity = {value} }}` for a percent of equity, or \
             `{{ order_value = {value} }}` for money",
        /// Neither a table nor a number.
        NotATable { at: String, got: String } => "size.not_a_table":
            "{at} is a {got}: a size is a table of one kind, as `size = {{ percent_of_equity = 10 }}`; the kinds \
             are percent_of_equity, order_value, order_units, percent_risk and percent_risk_atr",
        /// A key that is no kind and not `atr`.
        UnknownKey { at: String, key: String } => "size.unknown_key":
            "{at}: `{key}` is no size kind: a size states one of percent_of_equity, order_value, order_units, \
             percent_risk and percent_risk_atr, as `size = {{ percent_of_equity = 10 }}`",
        /// No kind key, or more than one.
        OneKind { at: String, keys: String } => "size.one_kind":
            "{at} states {keys}: a size states exactly one of percent_of_equity, order_value, order_units, \
             percent_risk and percent_risk_atr (with `atr` beside percent_risk_atr only), as \
             `size = {{ percent_of_equity = 10 }}`",
        /// Zero, negative, not finite, or not a number.
        NotPositive { at: String, kind: String, value: String } => "size.not_positive":
            "{at}: `{kind} = {value}` is no size: a size is a number above zero, as `{kind} = 10`",
        /// `atr` beside a kind that is not `percent_risk_atr`.
        AtrBeside { at: String, kind: String } => "size.atr_beside":
            "{at}: `atr` is the ATR length of percent_risk_atr alone, and this size is {kind}: remove `atr`, or \
             size by `{{ percent_risk_atr = 1, atr = 14 }}`",
        /// `atr` that is not a whole number from 1.
        AtrNotLength { at: String, got: String } => "size.atr_not_length":
            "{at}: `atr = {got}` is no ATR length: it is a whole number of bars from 1, as `atr = 14`",
        /// `type = "size"` on a key not named `size`.
        NotNamedSize { key: String } => "size.not_named_size":
            "`[params.{key}]` declares `type = \"size\"`, and a strategy has one trade size, named `size`: rename \
             it `[params.size]`",
        /// `[params.size]` of another type: `size` is the trade size, never a file's own number.
        NotSizeType { got: String } => "size.not_size_type":
            "`[params.size]` declares `type = \"{got}\"`, and `size` is the strategy's trade size: write \
             `type = \"size\"` and `default = {{ order_units = 1.0 }}` (a number of units N reads \
             `{{ order_units = N }}`), and read it as a size",
        /// A run's `size` for a file whose header declares none.
        Undeclared => "size.undeclared":
            "this file declares no size setting: add `[params.size]` to its header (`type = \"size\"`, \
             `default = {{ percent_of_equity = 10 }}`), or remove `size` from `[strategy.params]`",
    }
}

#[cfg(test)]
#[path = "trade_size_tests.rs"]
mod trade_size_tests;
