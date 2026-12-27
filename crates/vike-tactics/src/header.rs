//! What a rule declares ONCE (decision 0269's agreed shape): the defaults a call states only where
//! it differs ([`RuleDefaults`]: its `entries_max`), and the commission and slippage it states, in THE cost type
//! (`vike_model::Commission` and `vike_model::Slippage`, the owner's word of 2026-11-19); the side an order
//! takes is the order layer's `vike_model::OrderSide`.

use vike_model::{Commission, Slippage};

/// The rule's defaults, declared once ([`crate::Rule::defaults`]); a run may state another
/// ([`crate::RuleRun::defaults`]). The size an entry stating none takes is NOT here: it is the strategy's `size`
/// setting, which its run hands over ([`crate::RuleRun::trade_size`]; the trade-size spec of 2026-12-17).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RuleDefaults {
    /// The most entries one side may hold when another is asked for; `0` and `1` both mean one.
    pub entries_max: usize,
    /// The stated commission, charged on each fill of a round trip: the default of the file's `commission`
    /// param, which a backtest charges unless the run sets that param (the owner's ruling of 2026-11-18) as
    /// [`Commission::schedule`] builds it; live, the venue charges what it charges. `Commission::None`
    /// states none, so a run that sets no `commission` pays the venue's commission table by each symbol's
    /// kept row (the owner's law of 2026-12-25), and none on a symbol with no row.
    pub commission: Commission,
    /// The stated slippage, against the trader on each fill: the default of the file's `slippage` param,
    /// which a backtest charges unless the run sets that param, as the table [`Slippage::table`] builds.
    /// There is no venue table of slippage, so with neither a fill slips nothing.
    pub slippage: Slippage,
}

impl RuleDefaults {
    /// One entry a side, no commission, no slippage.
    pub const PLAIN: RuleDefaults =
        RuleDefaults { entries_max: 1, commission: Commission::None, slippage: Slippage::None };
}
