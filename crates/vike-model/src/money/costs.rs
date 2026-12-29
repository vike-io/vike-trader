//! **THE cost type, [`Costs`], its commission, [`Commission`], and its counted slippage, [`Slippage`]** (the
//! owner's word of 2026-11-19: "1 type and unified"): what a strategy file STATES (`vike_tactics::RuleDefaults`'
//! `commission` and `slippage`), what a backtest
//! and a research study SET in params, and what the vectorized kernel is handed, one type for all of them.
//! Here, beside [`crate::CommissionSchedule`] and [`crate::ProfileEngineSlippage`], because the order language
//! (`vike-tactics`, layer 15) states one and may name nothing above this crate.
//!
//! Data and its schedule only: the param grammar that reads a [`Costs`] off a run's keys
//! (`commission = { percent = 0.05 }`, `slippage = { ticks = 2, tick_size = 0.5 }`: one kind key in a table, the
//! trading-names step 2 of 2026-12-17) and its refusals are `vike_fills::costs::costs_of`'s. A commission reaches an engine as the [`crate::CommissionSchedule`]
//! [`Commission::schedule`] builds, a slippage as the table [`Slippage::table`] builds: one mapping each (they
//! were `vike_tactics`' `RuleDefaultsCommission::schedule` and `RuleDefaultsSlippage::table`, each with a copy in the
//! backtest's grammar).

use crate::params::{ParamValue, Params};
use crate::{CommissionSchedule, ProfileEngineSlippage, SlippageModel};

/// **The parameters every strategy file has without declaring them** (the owner's ruling of
/// 2026-11-18, decision 0269's addendum): what a backtest charges each fill, a strategy PARAMETER like
/// any other. Each is a table of exactly ONE kind key (the trading-names step 2, the owner's word of
/// 2026-12-17: written as the size is): `commission = { percent = 0.05 }`, its kinds
/// [`CommissionUnit::WORDS`], and `slippage = { percent = 0.05 }` or `{ ticks = 2, tick_size = 0.5 }`, its
/// kinds [`SlippageUnit::WORDS`], `tick_size` the price of one tick. Here, beside [`Costs`], so the file
/// header that refuses to declare one, the param grammar that reads them and the surfaces that name them
/// read one list. The order is published: keep it.
pub const COST_PARAMS: [&str; 2] = ["commission", "slippage"];

/// **The cost keys the trading-names step 2 retired** (2026-12-17): a kind is a key of the cost param's
/// table now, so a run that still sets one is refused by `vike_fills::costs::costs_of` in words naming
/// its new form, never read. A door that sets the cost params aside before its own param checks sets
/// these aside too ([`is_cost_key`]), so the refusal that reaches the user is that one.
pub const COST_PARAMS_RETIRED: [&str; 3] = ["commission_unit", "slippage_unit", "slippage_tick"];

/// Whether the cost grammar (`vike_fills::costs::costs_of`) judges `key`: a cost param ([`COST_PARAMS`]),
/// or a retired one it refuses with its new form ([`COST_PARAMS_RETIRED`]).
pub fn is_cost_key(key: &str) -> bool {
    COST_PARAMS.contains(&key) || COST_PARAMS_RETIRED.contains(&key)
}

/// The entry of `slippage = { ticks = 2, tick_size = 0.5 }` that is the price of one tick.
pub const SLIPPAGE_TICK_SIZE: &str = "tick_size";

/// **One axis point written over a run's params**, the one rule a search's grid
/// (`vike_backtest::run::profile::ProfileStrategy::with_overrides`) and a Studio point
/// (`vike_studio_core::studio_profile::point_profile`) share: `key` a param, set whole, or `<param>.<entry>`, an axis
/// of one entry of a table param (`[paramscan] commission.percent = [..]`, TOML's dotted key), which sets that entry
/// and keeps of the table what [`axis_keeps`] keeps. A param that is no table becomes one. A `size.<kind>` or
/// `size.atr` axis is the trade size's ([`crate::TradeSize::write_axis`]: another kind replaces the kind whole).
pub fn set_axis(params: &mut Params, key: &str, value: ParamValue) {
    if let Some(axis) = key.strip_prefix(crate::TRADE_SIZE_AXIS_PREFIX) {
        // no header here: over params that state no `size` the axis starts from none, and a `percent_risk_atr` it
        // writes without `atr` takes the header's when the run starts (`crate::TradeSize::resolve`)
        crate::TradeSize::write_axis(params, axis, value, None);
        return;
    }
    let Some((param, entry)) = key.split_once('.') else {
        params.insert(key, value);
        return;
    };
    let slot = params.entry(param).or_insert_with(ParamValue::empty_table);
    let mut table = Params::new();
    for (other, kept) in slot.as_table().into_iter().flat_map(Params::iter) {
        if axis_keeps(param, entry, other) {
            table.insert(other.clone(), kept.clone());
        }
    }
    table.insert(entry, value);
    *slot = ParamValue::Table(table);
}

/// What an axis of `entry` of `param`'s table keeps of its entry `other` (the trading-names step 2's merge rule, the
/// size axes' too): a cost param's KIND replaces the kind, so the other kinds go, and `tick_size` goes with every
/// slippage kind but `ticks`; any other entry (`slippage.tick_size`) changes only itself. A table no cost param names
/// keeps everything.
fn axis_keeps(param: &str, entry: &str, other: &str) -> bool {
    let [commission, slippage] = COST_PARAMS;
    if param == commission {
        return !CommissionUnit::WORDS.iter().any(|(w, _)| *w == entry);
    }
    if param == slippage && SlippageUnit::WORDS.iter().any(|(w, _)| *w == entry) {
        return other == SLIPPAGE_TICK_SIZE && entry == SlippageUnit::Ticks.word();
    }
    true
}

/// What a counted commission is counted in: the one kind key of `commission = { <kind> = <amount> }`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CommissionUnit {
    /// Of the fill's value, in percent: `0.05` is 0.05%.
    Percent,
    /// Per contract (unit) filled.
    PerContract,
    /// Per order, whatever its size.
    PerOrder,
    /// A taker fill's `commission x p(1-p)` a share, `p` its price as a probability (a maker pays none).
    ProbabilityScaled,
}

impl CommissionUnit {
    /// Every commission kind word with its unit, in the order a refusal or a help text lists them.
    pub const WORDS: [(&'static str, CommissionUnit); 4] = [
        ("percent", CommissionUnit::Percent),
        ("per_contract", CommissionUnit::PerContract),
        ("per_order", CommissionUnit::PerOrder),
        ("probability_scaled", CommissionUnit::ProbabilityScaled),
    ];

    /// The unit a commission kind word names, `None` for a word that names none.
    pub fn of(word: &str) -> Option<Self> {
        Self::WORDS.iter().find(|(w, _)| *w == word).map(|(_, u)| *u)
    }

    /// The commission kind word of this unit.
    pub fn word(self) -> &'static str {
        Self::WORDS.iter().find(|(_, u)| *u == self).map_or("percent", |(w, _)| w)
    }
}

/// What a counted slippage is counted in: the one kind key of `slippage = { <kind> = <amount> }`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SlippageUnit {
    /// Of the price, in percent: `0.05` is 0.05%.
    Percent,
    /// Ticks of `tick_size` (`slippage = { ticks = 2, tick_size = 0.5 }`).
    Ticks,
}

impl SlippageUnit {
    /// Every slippage kind word with its unit, in the order a refusal or a help text lists them.
    pub const WORDS: [(&'static str, SlippageUnit); 2] =
        [("percent", SlippageUnit::Percent), ("ticks", SlippageUnit::Ticks)];

    /// The unit a slippage kind word names, `None` for a word that names none.
    pub fn of(word: &str) -> Option<Self> {
        Self::WORDS.iter().find(|(w, _)| *w == word).map(|(_, u)| *u)
    }

    /// The slippage kind word of this unit.
    pub fn word(self) -> &'static str {
        Self::WORDS.iter().find(|(_, u)| *u == self).map_or("percent", |(w, _)| w)
    }
}

/// A slippage counted in a unit, against the trader on each fill: none, a percent of the price, or ticks of
/// a tick's price. What a strategy file states (`vike_tactics::RuleDefaults::slippage`) and what the param
/// grammar counts (`vike_fills::costs::costs_of`); an engine is handed the table [`Self::table`] builds,
/// which [`Costs::slippage`] holds beside the shapes no unit names (a market impact model).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Slippage {
    /// No slippage.
    None,
    /// `amount` in `unit`; `tick` is the price of one tick, which only [`SlippageUnit::Ticks`] reads.
    Counted { amount: f64, unit: SlippageUnit, tick: Option<f64> },
}

impl Slippage {
    /// `percent` of the fill's price, as a rule states it: `0.05` is 0.05%.
    pub const fn percent(percent: f64) -> Self {
        Slippage::Counted { amount: percent, unit: SlippageUnit::Percent, tick: None }
    }

    /// `ticks` ticks of `tick` (the price one tick is), on every fill no limit bounds.
    pub const fn ticks(ticks: f64, tick: f64) -> Self {
        Slippage::Counted { amount: ticks, unit: SlippageUnit::Ticks, tick: Some(tick) }
    }

    /// The slippage table an engine is handed for it (`crate::Strategy::stated_slippage`, [`Costs::slippage`]):
    /// the `percent` model (a fraction of the price) or the `ticks` model, the one mapping (it was
    /// `vike_tactics::RuleDefaultsSlippage::table` and a copy in the backtest's grammar); `None` states none.
    pub fn table(&self) -> Option<ProfileEngineSlippage> {
        let blank = |model: SlippageModel| ProfileEngineSlippage {
            model,
            value: None,
            ticks: None,
            tick: None,
            base: None,
            exec_time: None,
            window: None,
            gamma: None,
            eta: None,
        };
        match *self {
            Slippage::None => None,
            Slippage::Counted { amount, unit: SlippageUnit::Percent, .. } => {
                Some(ProfileEngineSlippage {
                    value: Some(amount / 100.0),
                    ..blank(SlippageModel::Percent)
                })
            }
            Slippage::Counted { amount, unit: SlippageUnit::Ticks, tick } => {
                Some(ProfileEngineSlippage {
                    ticks: Some(amount),
                    tick,
                    ..blank(SlippageModel::Ticks)
                })
            }
        }
    }
}

/// A commission: none, an amount in a unit, or a schedule charged as it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Commission {
    /// No commission.
    None,
    /// `amount` in `unit`.
    Counted { amount: f64, unit: CommissionUnit },
    /// A schedule charged as stated (a shape no unit names: a maker and taker split, a floor, a cap).
    Schedule(CommissionSchedule),
}

impl Commission {
    /// `percent` of the fill's value, as a rule states it: `0.05` is 0.05%.
    pub const fn percent(percent: f64) -> Self {
        Commission::Counted { amount: percent, unit: CommissionUnit::Percent }
    }

    /// `amount` a contract (unit) filled.
    pub const fn per_contract(amount: f64) -> Self {
        Commission::Counted { amount, unit: CommissionUnit::PerContract }
    }

    /// `amount` an order, whatever its size.
    pub const fn per_order(amount: f64) -> Self {
        Commission::Counted { amount, unit: CommissionUnit::PerOrder }
    }

    /// The engine's schedule for it (`crate::Strategy::commission_stated`, `vike_simulator::StrategyEngineConfig::commission_schedule`);
    /// `None` charges nothing.
    pub fn schedule(&self) -> Option<CommissionSchedule> {
        match *self {
            Commission::None => None,
            Commission::Counted { amount, unit } => Some(match unit {
                CommissionUnit::Percent => CommissionSchedule::PercentMakerTaker {
                    maker_bps: amount * 100.0,
                    taker_bps: amount * 100.0,
                },
                CommissionUnit::PerContract => CommissionSchedule::PerShareWithFloor {
                    per_share: amount,
                    min: 0.0,
                    max_percent: 0.0,
                },
                CommissionUnit::PerOrder => CommissionSchedule::PerShareWithFloor {
                    per_share: 0.0,
                    min: amount,
                    max_percent: 0.0,
                },
                CommissionUnit::ProbabilityScaled => CommissionSchedule::ProbabilityScaled {
                    taker_rate: amount,
                    maker_rate: 0.0,
                    maker_rebate_share: 0.0,
                },
            }),
            Commission::Schedule(s) => Some(s),
        }
    }

    /// The engine's two commission fields, `(commission_rate, commission_schedule)`: the flat rate is never used, so a
    /// commission is charged as the very schedule [`Self::schedule`] builds.
    pub fn engine_commission(&self) -> (f64, Option<CommissionSchedule>) {
        (0.0, self.schedule())
    }

    /// The commission as an amount in a unit, where one names it: a stated schedule is read back
    /// ([`Self::schedule`]'s inverse), `None` for no commission and for a shape no unit names.
    pub fn counted(&self) -> Option<(f64, CommissionUnit)> {
        match *self {
            Commission::None => None,
            Commission::Counted { amount, unit } => Some((amount, unit)),
            Commission::Schedule(s) => counted_of(&s),
        }
    }

    /// Whether this commission is a MONEY AMOUNT the run states (`per_order`, `per_contract`): money of the
    /// ACCOUNT's currency, never of the symbol's quote. The booking site takes the fill law's number as stated;
    /// no conversion rate touches it. `false` for a percent, the probability curve, no commission and a stated
    /// schedule no unit names: those are priced on the fill's value, in the quote currency, and convert with it.
    /// A `Commission` is always a run's OWN statement (a param, or the strategy file's default of that param,
    /// read back through [`Self::counted`]); a venue's table stays a bare [`CommissionSchedule`], and the currency
    /// of a table row's money amount is the row's own answer (`vike_venues::commission_currency_for_row`, written in
    /// quote money by [`CommissionSchedule::in_quote`]), never this one.
    /// How often: once per run or per book build, never per fill.
    pub fn is_in_account_currency(&self) -> bool {
        matches!(self.counted(), Some((_, CommissionUnit::PerOrder | CommissionUnit::PerContract)))
    }

    /// Whether every fill is free.
    pub fn is_free(&self) -> bool {
        match self {
            Commission::None => true,
            Commission::Counted { amount, .. } => *amount == 0.0,
            Commission::Schedule(s) => matches!(s, CommissionSchedule::Free),
        }
    }

    /// The commission in words: `none`, `0.05% of the fill's value`, `0.05 per contract`, …, or a stated
    /// schedule no unit names in `schedule_words`.
    pub fn words(&self, schedule_words: impl Fn(&CommissionSchedule) -> String) -> String {
        if self.is_free() {
            return "none".to_string();
        }
        let Some(counted) = self.counted() else {
            return match self {
                Commission::Schedule(s) => schedule_words(s),
                _ => "none".to_string(),
            };
        };
        match counted {
            (amount, CommissionUnit::Percent) => format!("{amount}% of the fill's value"),
            (amount, CommissionUnit::PerContract) => format!("{amount} per contract"),
            (amount, CommissionUnit::PerOrder) => format!("{amount} per order"),
            (amount, CommissionUnit::ProbabilityScaled) => {
                format!("{amount} x p(1-p) a share, taker")
            }
        }
    }
}

/// A schedule read back as an amount in a unit, where one names it.
fn counted_of(stated: &CommissionSchedule) -> Option<(f64, CommissionUnit)> {
    match *stated {
        CommissionSchedule::PercentMakerTaker { maker_bps, taker_bps }
            if maker_bps == taker_bps =>
        {
            Some((taker_bps / 100.0, CommissionUnit::Percent))
        }
        CommissionSchedule::PerShareWithFloor { per_share, min, max_percent }
            if min == 0.0 && max_percent == 0.0 =>
        {
            Some((per_share, CommissionUnit::PerContract))
        }
        CommissionSchedule::PerShareWithFloor { per_share, min, max_percent }
            if per_share == 0.0 && max_percent == 0.0 =>
        {
            Some((min, CommissionUnit::PerOrder))
        }
        CommissionSchedule::ProbabilityScaled { taker_rate, maker_rate, maker_rebate_share }
            if maker_rate == 0.0 && maker_rebate_share == 0.0 =>
        {
            Some((taker_rate, CommissionUnit::ProbabilityScaled))
        }
        _ => None,
    }
}

/// What a run charges each fill: THE cost type (the module doc).
#[derive(Debug, Clone, PartialEq)]
pub struct Costs {
    pub commission: Commission,
    /// Whether a `commission*` key set it (else the stated one, or none).
    pub commission_set: bool,
    /// The slippage as the `[engine.slippage]`-shaped table the engine is handed; `None` is none.
    pub slippage: Option<ProfileEngineSlippage>,
    /// Whether a `slippage*` key set it.
    pub slippage_set: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The schedule of a counted commission reads back as that amount in that unit, and the four
    /// one-line constructors are the four counted shapes a rule states.
    #[test]
    fn a_counted_commission_round_trips_through_its_schedule() {
        for (c, unit) in [
            (Commission::percent(0.05), CommissionUnit::Percent),
            (Commission::per_contract(0.5), CommissionUnit::PerContract),
            (Commission::per_order(1.5), CommissionUnit::PerOrder),
        ] {
            let schedule = c.schedule().expect("a counted commission has a schedule");
            assert_eq!(Commission::Schedule(schedule).counted(), c.counted());
            assert_eq!(c.counted().map(|(_, u)| u), Some(unit));
            assert_eq!(CommissionUnit::of(unit.word()), Some(unit));
        }
        assert_eq!(Commission::None.schedule(), None);
    }

    /// A money amount a run states (`per_order`, `per_contract`) is the account's money, set as a counted
    /// commission or read back from the schedule a strategy file states as its own default; a percent, the
    /// probability curve, no commission and a schedule no unit names (a floor AND a cap) are priced on the
    /// fill's value, in the quote currency.
    #[test]
    fn a_money_amount_commission_is_in_the_account_currency() {
        for c in [Commission::per_order(1.0), Commission::per_contract(0.01)] {
            assert!(c.is_in_account_currency(), "{c:?}");
            let stated = Commission::Schedule(c.schedule().expect("a counted commission's"));
            assert!(stated.is_in_account_currency(), "{stated:?}: a strategy file's own default");
        }
        let floor_and_cap =
            CommissionSchedule::PerShareWithFloor { per_share: 0.005, min: 1.0, max_percent: 1.0 };
        for c in [
            Commission::percent(0.05),
            Commission::Counted { amount: 0.07, unit: CommissionUnit::ProbabilityScaled },
            Commission::None,
            Commission::Schedule(floor_and_cap),
        ] {
            assert!(!c.is_in_account_currency(), "{c:?}");
        }
    }

    /// The cost params and the two units' words, pinned in their published order, each word naming its
    /// unit and each unit its word.
    #[test]
    fn the_cost_params_and_the_unit_words_are_pinned() {
        assert_eq!(COST_PARAMS.join(","), "commission,slippage");
        assert_eq!(COST_PARAMS_RETIRED.join(","), "commission_unit,slippage_unit,slippage_tick");
        assert!(COST_PARAMS.iter().chain(&COST_PARAMS_RETIRED).all(|k| is_cost_key(k)));
        assert!(!is_cost_key("size"));
        let commission: Vec<&str> = CommissionUnit::WORDS.iter().map(|(w, _)| *w).collect();
        assert_eq!(commission, ["percent", "per_contract", "per_order", "probability_scaled"]);
        let slippage: Vec<&str> = SlippageUnit::WORDS.iter().map(|(w, _)| *w).collect();
        assert_eq!(slippage, ["percent", "ticks"]);
        for (word, unit) in CommissionUnit::WORDS {
            assert_eq!((CommissionUnit::of(word), unit.word()), (Some(unit), word));
        }
        for (word, unit) in SlippageUnit::WORDS {
            assert_eq!((SlippageUnit::of(word), unit.word()), (Some(unit), word));
        }
        assert_eq!(SlippageUnit::of("pips"), None);
    }

    /// An axis of a kind replaces the kind (a ticks slippage's `tick_size` goes with it unless the kind is
    /// ticks), any other entry changes only itself, and a key with no dot is set whole.
    #[test]
    fn an_axis_of_a_cost_kind_replaces_the_kind() {
        let entries = |params: &Params, param: &str| -> Vec<String> {
            params
                .get(param)
                .and_then(ParamValue::as_table)
                .map_or_else(Vec::new, |t| t.keys().cloned().collect())
        };
        let mut params = Params::new();
        set_axis(&mut params, "commission.per_order", ParamValue::Float(1.0));
        set_axis(&mut params, "commission.percent", ParamValue::Float(0.1));
        assert_eq!(entries(&params, "commission"), ["percent"]);
        set_axis(&mut params, "slippage.ticks", ParamValue::Int(2));
        set_axis(&mut params, "slippage.tick_size", ParamValue::Float(0.5));
        assert_eq!(entries(&params, "slippage"), ["tick_size", "ticks"]);
        set_axis(&mut params, "slippage.ticks", ParamValue::Int(3));
        assert_eq!(entries(&params, "slippage"), ["tick_size", "ticks"], "ticks keeps its tick");
        set_axis(&mut params, "slippage.percent", ParamValue::Float(0.2));
        assert_eq!(entries(&params, "slippage"), ["percent"], "a percent drops the tick");
        set_axis(&mut params, "fast", ParamValue::Int(5));
        set_axis(&mut params, "fast", ParamValue::Int(7));
        assert_eq!(params.get("fast"), Some(&ParamValue::Int(7)));
        set_axis(&mut params, "band.lower", ParamValue::Int(1));
        set_axis(&mut params, "band.upper", ParamValue::Int(2));
        assert_eq!(entries(&params, "band"), ["lower", "upper"], "a table no cost names keeps all");
        // the size's axes take the size's rule: another kind replaces the kind, `atr` stays beside its kind
        set_axis(&mut params, "size.percent_of_equity", ParamValue::Int(10));
        set_axis(&mut params, "size.order_value", ParamValue::Int(500));
        assert_eq!(entries(&params, "size"), ["order_value"], "a size states one kind");
        set_axis(&mut params, "size.percent_risk_atr", ParamValue::Int(1));
        set_axis(&mut params, "size.atr", ParamValue::Int(20));
        set_axis(&mut params, "size.percent_risk_atr", ParamValue::Int(2));
        assert_eq!(
            entries(&params, "size"),
            ["atr", "percent_risk_atr"],
            "the atr stays beside its kind"
        );
    }

    /// A stated slippage's table is the shape the profile's own check takes: a percent is the table's
    /// fraction of the price, ticks keep their tick, and none states none.
    #[test]
    fn a_counted_slippage_is_the_table_the_engine_takes() {
        let percent = Slippage::percent(0.05).table().expect("stated");
        assert_eq!((percent.model, percent.value), (SlippageModel::Percent, Some(0.05 / 100.0)));
        let ticks = Slippage::ticks(2.0, 0.25).table().expect("stated");
        assert_eq!(
            (ticks.model, ticks.ticks, ticks.tick),
            (SlippageModel::Ticks, Some(2.0), Some(0.25))
        );
        assert_eq!((percent.check(), ticks.check()), (Ok(()), Ok(())));
        assert_eq!(Slippage::None.table(), None);
    }
}
