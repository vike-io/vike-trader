//! HOT: a series' rank in a moment (`series_rank`): the history stepper's moment door orders the members of every
//! moment of several series by it. The role's contract and its types:
//! `crates/vike-core/src/runtime/strategy_drive/subscriptions.rs`; the audience rule's asks and its tables' rebuilds:
//! `crates/vike-core/src/runtime/cold/subscriptions.rs`.

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// **Series `id`'s RANK in a moment** (`CoreCold::bar_rank`): the slot of the first mount that hears it and the
    /// series' place in that mount's list (`0` its own symbol, `1 + k` its `k`-th declared leg); for a series no mount
    /// hears, the same of the first mount that declares it (`declared_rank`), else `(u32::MAX, id)`: decision 0300's
    /// slot rule, the simulator's cross-section order. Resolved with the series' [`Self::bar_hearer`] row, so a moment
    /// orders its members by number.
    ///
    /// How often: once per member of each moment of several members the moment fold ranks (`rank_moment`: the history
    /// stepper's moment door and a live moment), once per member of a history run's plan ranked (`rank_run`) and per
    /// series a delivered bar step compares (`deliver_bar_step`): one table read while the series' row is resolved.
    pub(crate) fn series_rank(&mut self, id: usize) -> (u32, u32) {
        if self.hot.bar_audience.get(id).is_none_or(Option::is_none) {
            self.resolve_bar_audience(id);
        }
        self.cold.bar_rank.get(id).copied().unwrap_or((u32::MAX, u32::MAX))
    }
}
