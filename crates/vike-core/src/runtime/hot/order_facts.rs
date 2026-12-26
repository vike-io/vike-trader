//! HOT: the two order-facts doors a usual run pays: every order's number (`number_lowered_key`) and every fill's
//! facts (`fill_facts`). The role's contract and its container: `crates/vike-core/src/runtime/order_facts.rs`; the
//! other doors: `crates/vike-core/src/runtime/cold/order_facts.rs`.

use vike_execution::OrderCoreId;
use vike_model::orders::client_id::OrderIdKey;

use crate::runtime::order_facts::FillFacts;

impl<C: vike_execution::ExecutionClient> super::CoreThread<C> {
    /// [`Self::number_lowered`] of an order its mint drew NO text for (a history core's plain order, a live core's every
    /// mint), by its `key` ([`CoreOrders::insert_minted_key`], decision 0270's amendment of 2026-12-08).
    /// `inline(always)`: `lower_submit` numbers every order through it: its frame goes, F0 core full -0.28 instr/bar,
    /// folio-core 10 -5.83/step. Its other callers are the cold group mints (a combo, a batch, a group's legs).
    ///
    /// How often: once per order a strategy places (`lower_submit`), every trading bar of a usual run, and once per leg
    /// of a cold group mint.
    #[inline(always)]
    pub(crate) fn number_lowered_key(&mut self, key: OrderIdKey, engine: usize) -> OrderCoreId {
        let row = self.order_client_id_row_needed(engine);
        let slot = self.hot.orders.insert_minted_key(engine, key, row);
        if let Some(lowered) = self.hot.lowered.as_mut() {
            lowered.push(Some(slot));
        }
        slot
    }

    /// **A delivered fill's order and what the fill lane reads off its facts** ([`FillFacts`]): [`Self::order_of`]'s
    /// order (`slot` the number its engine captured at the fold, a hash of `order_client_id` only on the fallback) and its
    /// facts, read once. All `None` for an order the core holds no facts for.
    ///
    /// How often: once per fill of a usual run (`hot/order_events.rs`'s fill lane), and once per fill the cold order
    /// lane takes.
    #[inline]
    pub(crate) fn fill_facts(
        &self,
        slot: Option<OrderCoreId>,
        order_client_id: &OrderIdKey,
    ) -> (Option<OrderCoreId>, FillFacts) {
        let held = match slot.and_then(|s| Some((s, self.hot.orders.get(s)?))) {
            Some(held) => Some(held),
            None => self
                .number_of_key(None, *order_client_id)
                .and_then(|o| Some((o, self.hot.orders.get(o)?))),
        };
        let Some((order, f)) = held else { return (None, FillFacts::default()) };
        let facts =
            FillFacts { mount: f.mount, engine: f.row.or(f.engine), strategy_id: f.strategy_id };
        (Some(order), facts)
    }
}
