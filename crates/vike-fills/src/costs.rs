//! **The cost params' grammar: [`costs_of`] reads a run's commission and slippage into THE cost type,
//! `vike_model::Costs`** (the owner's ruling of 2026-11-18, decision 0269's addendum, and his word of
//! 2026-11-19: "1 type and unified"). A strategy file's backtest (`vike_backtest::run::costs::run_costs`),
//! the vectorized kernel (`vike_backtest_vectorized::VectorBacktestEngine::run`) and a research study read the same
//! keys through it, so a key means one thing wherever it is written. The type, its commission
//! (`vike_model::Commission`, which a strategy file states too) and the schedule a commission is charged as
//! (`vike_model::Commission::schedule`) are vike-model's; the keys, their defaults and their refusals are here.
//!
//! Each cost param is a table of exactly ONE kind key (the trading-names step 2, the owner's word of 2026-12-17:
//! written as the size is, the same in a profile, a Studio params row, a `[paramscan]` axis and a Rhai `defaults()`):
//! - `commission = { <kind> = <amount> }`, the amount a number >= 0 and the kind one of
//!   `vike_model::CommissionUnit::WORDS`: `percent` of the fill's value (`0.05` is 0.05%), `per_contract`,
//!   `per_order`, or `probability_scaled` (a prediction market's taker commission, `amount x p(1-p)` a share,
//!   `vike_model::CommissionSchedule::ProbabilityScaled`).
//! - `slippage = { percent = <amount> }` (of the price) or `slippage = { ticks = <amount>, tick_size = <price> }`,
//!   `tick_size` the price of one tick (above zero, and beside `ticks` alone), the shapes of
//!   `vike_model::ProfileEngineSlippage`. A ticks slippage the caller states lends its tick when the run gives none.
//! - A param left out takes what the caller states (a strategy's `commission_stated`/`stated_slippage`, a stated shape
//!   no kind names included: a schedule, a market impact model); one set names its kind and replaces it whole.
//!   Nothing stated and nothing set is none.
//! - The retired spellings are REFUSED with the new form written out, never read ([`retired`]): a key of
//!   `vike_model::COST_PARAMS_RETIRED` (`commission_unit`, `slippage_unit`, `slippage_tick`) and a bare number
//!   (`commission = 0.05`, which is `commission = { percent = 0.05 }`; a file that named another unit gets that one).
//!
//! An axis of one entry of a cost param (`[paramscan] commission.percent = [..]`, `slippage.ticks`) lands on the
//! run's table by `vike_model::set_axis`: a kind replaces the kind, any other entry changes only itself.
//!
//! An engine is handed a `Costs` resolved: `vike_model::Commission::engine_commission` for the commission fields and
//! `crate::market_impact::slippage_terms` of its `slippage` for the slippage ones, the same two calls for
//! the event engine and the kernel. The refusals speak a strategy file's words (`strategy.params.…`), and each
//! is a [`RefusalFillsCost`] variant, which the backtest profile's published schema lists
//! (`crate::refusals::RefusalFillsCostId::ALL`).

use vike_model::params::{ParamValue, Params};
use vike_model::{
    Commission, CommissionSchedule, CommissionUnit, Costs, ProfileEngineSlippage,
    SLIPPAGE_TICK_SIZE, Slippage, SlippageModel, SlippageUnit,
};

use crate::refusals::RefusalFillsCost;

/// The costs `params` set over what the caller states (the module doc): `commission_stated` and
/// `stated_slippage` are a strategy's own (`vike_model::Strategy::commission_stated`,
/// `vike_model::Strategy::stated_slippage`), `None` where nothing is stated.
///
/// # Errors
///
/// A cost param that is not what its key takes, or a retired spelling, in words naming the key.
pub fn costs_of(
    params: &Params,
    commission_stated: Option<CommissionSchedule>,
    stated_slippage: Option<ProfileEngineSlippage>,
) -> Result<Costs, RefusalFillsCost> {
    retired(params)?;
    let [commission_key, slippage_key] = vike_model::COST_PARAMS;
    let (commission, commission_set) = match params.get(commission_key) {
        None => {
            let stated = commission_stated.filter(|s| !matches!(s, CommissionSchedule::Free));
            (stated.map_or(Commission::None, Commission::Schedule), false)
        }
        Some(v) => (commission_of(v)?, true),
    };
    let (slippage, slippage_set) = match params.get(slippage_key) {
        None => (stated_slippage, false),
        // The one mapping of a counted slippage to the engine's table (`vike_model::Slippage::table`).
        Some(v) => (slippage_of(v, stated_slippage.as_ref())?.table(), true),
    };
    Ok(Costs { commission, commission_set, slippage, slippage_set })
}

/// **The commission one symbol's fills are charged** (the owner's law of 2026-12-25): the run's `commission`
/// param (an explicit zero included, `Costs::commission_set`), else what the strategy file states, else the
/// venue table's schedule for the symbol's KEPT row (`kept_row_commission`,
/// `vike_venues::commission_schedule_for_row`), else none. `None` charges nothing.
/// `costs` is `None` where the caller has no run statement at all.
/// A table row is never written into a `Costs`: it stays a bare schedule, so nothing a STATED amount is asked
/// (its unit, its currency) is ever asked of it.
/// How often: once a symbol, at a run's or a book's build. Never per fill.
#[must_use]
pub fn commission_schedule_of(
    costs: Option<&Costs>,
    kept_row_commission: Option<CommissionSchedule>,
) -> Option<CommissionSchedule> {
    match costs {
        Some(c) if c.commission_set || !matches!(c.commission, Commission::None) => {
            c.commission.schedule()
        }
        _ => kept_row_commission.filter(|s| !matches!(s, CommissionSchedule::Free)),
    }
}

/// **Refuses a retired spelling** (the module doc) with its new form written out: a retired key, or a cost param
/// set as a bare number. A bare amount is a percent; a file that named a unit gets that unit's form.
fn retired(params: &Params) -> Result<(), RefusalFillsCost> {
    let [commission, slippage] = vike_model::COST_PARAMS;
    let [commission_unit, slippage_unit, slippage_tick] = vike_model::COST_PARAMS_RETIRED;
    let old = |key: &str| params.get(key).map(|v| format!("{key} = {}", shown(v)));
    let bare = |key: &str| params.get(key).and_then(ParamValue::as_f64).and(old(key));
    let number = |key: &str| {
        params
            .get(key)
            .and_then(ParamValue::as_f64)
            .map_or("<amount>".to_string(), |n| n.to_string())
    };
    let word = |key: &str| params.get(key).and_then(ParamValue::as_str);
    if let Some(old) = old(commission_unit).or_else(|| bare(commission)) {
        let kind = match word(commission_unit) {
            None => CommissionUnit::Percent.word(),
            Some(w) => CommissionUnit::of(w).map_or("<kind>", CommissionUnit::word),
        };
        let new = format!("{commission} = {{ {kind} = {} }}", number(commission));
        return Err(RefusalFillsCost::CommissionRetired { old, new });
    }
    if let Some(old) = old(slippage_unit).or_else(|| old(slippage_tick)).or_else(|| bare(slippage))
    {
        let unit = match word(slippage_unit) {
            None if params.contains_key(slippage_tick) => Some(SlippageUnit::Ticks),
            None => Some(SlippageUnit::Percent),
            Some(w) => SlippageUnit::of(w),
        };
        let amount = number(slippage);
        let new = match unit {
            Some(SlippageUnit::Ticks) => {
                let tick = params
                    .get(slippage_tick)
                    .and_then(ParamValue::as_f64)
                    .map_or("<the price of one tick>".to_string(), |t| t.to_string());
                format!("{slippage} = {{ ticks = {amount}, {SLIPPAGE_TICK_SIZE} = {tick} }}")
            }
            Some(SlippageUnit::Percent) => format!("{slippage} = {{ percent = {amount} }}"),
            None => format!("{slippage} = {{ <kind> = {amount} }}"),
        };
        return Err(RefusalFillsCost::SlippageRetired { old, new });
    }
    Ok(())
}

/// A param value in the words a refusal shows it: a number as itself, a word quoted, a table as its
/// keys, else its type.
fn shown(v: &ParamValue) -> String {
    match (v.as_f64(), v.as_str(), v.as_table()) {
        (Some(n), _, _) => n.to_string(),
        (None, Some(s), _) => format!("{s:?}"),
        (None, None, Some(t)) => format!("{{ {} }}", keys_of(t)),
        (None, None, None) => format!("a {}", v.type_str()),
    }
}

/// A table's keys, as a refusal names them.
fn keys_of(table: &Params) -> String {
    table.keys().map(String::as_str).collect::<Vec<_>>().join(", ")
}

/// `param`'s value as the table it must be.
fn table_of<'v>(param: &str, v: &'v ParamValue) -> Result<&'v Params, RefusalFillsCost> {
    v.as_table()
        .ok_or_else(|| RefusalFillsCost::NotATable { key: param.to_string(), got: shown(v) })
}

/// The one kind of `kinds` `table` names, when it names exactly one and every other key of it is one of
/// `other`.
fn one_kind<U: Copy>(
    table: &Params,
    kinds: &[(&'static str, U)],
    other: &[&str],
) -> Option<(&'static str, U)> {
    let mut named = kinds.iter().filter(|(w, _)| table.contains_key(w));
    let (word, unit) = *named.next()?;
    let alone =
        named.next().is_none() && table.keys().all(|k| k == word || other.contains(&k.as_str()));
    alone.then_some((word, unit))
}

/// The entry `key` of `param`'s table, a number >= 0, else refused naming `param.key`.
fn amount(table: &Params, param: &str, key: &str) -> Result<f64, RefusalFillsCost> {
    let v = table.get(key);
    match v.and_then(ParamValue::as_f64) {
        Some(n) if n.is_finite() && n >= 0.0 => Ok(n),
        _ => Err(RefusalFillsCost::NotANonNegativeNumber {
            key: format!("{param}.{key}"),
            got: v.map_or_else(|| "nothing".to_string(), shown),
        }),
    }
}

/// `commission = { <kind> = <amount> }`.
fn commission_of(v: &ParamValue) -> Result<Commission, RefusalFillsCost> {
    let [commission, _] = vike_model::COST_PARAMS;
    let table = table_of(commission, v)?;
    let Some((kind, unit)) = one_kind(table, &CommissionUnit::WORDS, &[]) else {
        return Err(RefusalFillsCost::CommissionNotOneKind { keys: keys_of(table) });
    };
    Ok(Commission::Counted { amount: amount(table, commission, kind)?, unit })
}

/// `slippage = { percent = <amount> }` or `{ ticks = <amount>, tick_size = <price> }`, the tick lent by a stated
/// ticks slippage when the table gives none.
fn slippage_of(
    v: &ParamValue,
    stated: Option<&ProfileEngineSlippage>,
) -> Result<Slippage, RefusalFillsCost> {
    let [_, slippage] = vike_model::COST_PARAMS;
    let table = table_of(slippage, v)?;
    let not_one_kind = || RefusalFillsCost::SlippageNotOneKind { keys: keys_of(table) };
    let Some((kind, unit)) = one_kind(table, &SlippageUnit::WORDS, &[SLIPPAGE_TICK_SIZE]) else {
        return Err(not_one_kind());
    };
    let amount = amount(table, slippage, kind)?;
    match unit {
        SlippageUnit::Percent if table.contains_key(SLIPPAGE_TICK_SIZE) => Err(not_one_kind()),
        SlippageUnit::Percent => Ok(Slippage::percent(amount)),
        SlippageUnit::Ticks => {
            let own = stated.filter(|s| s.model == SlippageModel::Ticks).and_then(|s| s.tick);
            let tick = match table.contains_key(SLIPPAGE_TICK_SIZE) {
                false => own,
                true => Some(tick_size_of(table)?),
            };
            let tick = tick.ok_or(RefusalFillsCost::SlippageTicksWithoutTickSize)?;
            Ok(Slippage::ticks(amount, tick))
        }
    }
}

/// `slippage.tick_size`: a price, above zero.
fn tick_size_of(table: &Params) -> Result<f64, RefusalFillsCost> {
    let [_, slippage] = vike_model::COST_PARAMS;
    match amount(table, slippage, SLIPPAGE_TICK_SIZE)? {
        0.0 => Err(RefusalFillsCost::SlippageTickSizeZero),
        t => Ok(t),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(entries: &[(&str, ParamValue)]) -> ParamValue {
        let mut t = Params::new();
        for (k, v) in entries {
            t.insert(*k, v.clone());
        }
        ParamValue::Table(t)
    }

    fn params(entries: &[(&str, ParamValue)]) -> Params {
        match table(entries) {
            ParamValue::Table(t) => t,
            _ => unreachable!("a table"),
        }
    }

    const F: fn(f64) -> ParamValue = ParamValue::Float;

    /// Each kind of each cost param reads as the one cost type states it, and a set table replaces what the
    /// strategy states, whose ticks lend their tick to a table that gives none.
    #[test]
    fn one_kind_in_a_table_reads_as_the_cost_it_names() {
        let cost = |p: Params| costs_of(&p, None, None).expect("a cost the grammar reads");
        for (word, unit) in CommissionUnit::WORDS {
            let c = cost(params(&[("commission", table(&[(word, F(0.5))]))]));
            assert_eq!(
                (c.commission, c.commission_set),
                (Commission::Counted { amount: 0.5, unit }, true)
            );
        }
        let pct = cost(params(&[("slippage", table(&[("percent", F(0.05))]))]));
        assert_eq!(pct.slippage, Slippage::percent(0.05).table());
        let ticks =
            params(&[("slippage", table(&[("ticks", ParamValue::Int(2)), ("tick_size", F(0.5))]))]);
        assert_eq!(cost(ticks).slippage, Slippage::ticks(2.0, 0.5).table());
        let stated = Slippage::ticks(1.0, 0.25).table();
        let lent = params(&[("slippage", table(&[("ticks", F(3.0))]))]);
        let c = costs_of(&lent, None, stated).expect("the stated tick");
        assert_eq!(c.slippage, Slippage::ticks(3.0, 0.25).table());
        let own = Commission::per_contract(0.05).schedule();
        let set = params(&[("commission", table(&[("percent", F(0.1))]))]);
        assert_eq!(costs_of(&set, own, None).expect("set").commission, Commission::percent(0.1));
        let unset = costs_of(&Params::new(), own, None).expect("stated");
        assert_eq!(
            (unset.commission_set, unset.commission.counted()),
            (false, Some((0.05, CommissionUnit::PerContract)))
        );
    }

    /// **The one order of a symbol's commission** (the owner's law of 2026-12-25): the run's param first, an
    /// explicit zero included; else what the file states; else the venue table's row for the symbol's kept row;
    /// else none. A free row and no row are both none, and a caller with no run statement reads the row.
    #[test]
    fn a_symbols_commission_is_the_runs_then_the_files_then_its_kept_rows_then_none() {
        let row = CommissionSchedule::PercentMakerTaker { maker_bps: 2.0, taker_bps: 5.5 };
        let set = |amount: f64| {
            costs_of(&params(&[("commission", table(&[("percent", F(amount))]))]), None, None)
                .expect("a set commission")
        };
        // The run's param wins over a row, and a zero is a statement: the table is not read.
        assert_eq!(
            commission_schedule_of(Some(&set(0.1)), Some(row)),
            Commission::percent(0.1).schedule()
        );
        let zero = commission_schedule_of(Some(&set(0.0)), Some(row)).expect("a stated zero");
        assert_eq!(zero, CommissionSchedule::PercentMakerTaker { maker_bps: 0.0, taker_bps: 0.0 });
        // What the file states wins over a row.
        let own = Commission::per_contract(0.05).schedule();
        let stated = costs_of(&Params::new(), own, None).expect("stated");
        assert_eq!(commission_schedule_of(Some(&stated), Some(row)), own);
        // Neither: the kept row's schedule; a free row and no row are none.
        let silent = costs_of(&Params::new(), None, None).expect("nothing stated");
        assert_eq!(commission_schedule_of(Some(&silent), Some(row)), Some(row));
        assert_eq!(commission_schedule_of(Some(&silent), Some(CommissionSchedule::Free)), None);
        assert_eq!(commission_schedule_of(Some(&silent), None), None);
        // A file that states `Free` states nothing (`costs_of`), so the row still answers.
        let free = costs_of(&Params::new(), Some(CommissionSchedule::Free), None).expect("free");
        assert_eq!(commission_schedule_of(Some(&free), Some(row)), Some(row));
        // No run statement at all: the row, or none.
        assert_eq!(commission_schedule_of(None, Some(row)), Some(row));
        assert_eq!(commission_schedule_of(None, None), None);
    }

    /// The retired spellings are refused with the new form written out, the unit a file named kept.
    #[test]
    fn a_retired_spelling_is_refused_with_its_new_form() {
        let new = |p: Params| match costs_of(&p, None, None) {
            Err(RefusalFillsCost::CommissionRetired { new, .. })
            | Err(RefusalFillsCost::SlippageRetired { new, .. }) => new,
            other => panic!("not a retired refusal: {other:?}"),
        };
        assert_eq!(new(params(&[("commission", F(0.05))])), "commission = { percent = 0.05 }");
        let unit = ParamValue::Str("per_contract".into());
        assert_eq!(
            new(params(&[("commission", F(0.5)), ("commission_unit", unit)])),
            "commission = { per_contract = 0.5 }"
        );
        assert_eq!(new(params(&[("slippage", F(0.03))])), "slippage = { percent = 0.03 }");
        let ticks = ParamValue::Str("ticks".into());
        assert_eq!(
            new(params(&[
                ("slippage", F(2.0)),
                ("slippage_unit", ticks),
                ("slippage_tick", F(0.01))
            ])),
            "slippage = { ticks = 2, tick_size = 0.01 }"
        );
    }

    /// No kind, two kinds, a stray key, `tick_size` beside a percent, ticks with no tick, a zero tick and a
    /// negative amount are each refused.
    #[test]
    fn a_table_of_no_one_kind_is_refused() {
        let refused = |p: Params| costs_of(&p, None, None).expect_err("refused");
        let two = table(&[("percent", F(0.1)), ("per_order", F(1.0))]);
        assert!(matches!(
            refused(params(&[("commission", two)])),
            RefusalFillsCost::CommissionNotOneKind { .. }
        ));
        let none = table(&[]);
        assert!(matches!(
            refused(params(&[("commission", none)])),
            RefusalFillsCost::CommissionNotOneKind { .. }
        ));
        let stray = table(&[("percent", F(0.1)), ("tick_size", F(0.5))]);
        assert!(matches!(
            refused(params(&[("slippage", stray)])),
            RefusalFillsCost::SlippageNotOneKind { .. }
        ));
        let no_tick = table(&[("ticks", F(2.0))]);
        assert_eq!(
            refused(params(&[("slippage", no_tick)])),
            RefusalFillsCost::SlippageTicksWithoutTickSize
        );
        let zero = table(&[("ticks", F(2.0)), ("tick_size", F(0.0))]);
        assert_eq!(refused(params(&[("slippage", zero)])), RefusalFillsCost::SlippageTickSizeZero);
        let negative = table(&[("percent", F(-1.0))]);
        assert!(matches!(
            refused(params(&[("commission", negative)])),
            RefusalFillsCost::NotANonNegativeNumber { ref key, .. } if key == "commission.percent"
        ));
        let word = ParamValue::Str("a".into());
        assert!(matches!(
            refused(params(&[("commission", word)])),
            RefusalFillsCost::NotATable { .. }
        ));
    }
}
