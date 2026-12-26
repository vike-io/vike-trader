//! COLD: the labels' rare code: an order's intent read off the folded book (`order_client_id_intent`,
//! `order_client_id_intent_of_key`: a live core's mint and a history order whose text is read; a history core's plain
//! order reads none), a combo's or a long list's plain id (`mint_plain`), a group's stem, its legs and a sender's
//! stem's probe (`mint_stem`, `mint_leg`, `stem_in_use`) and a session row's first read (`read_mint_row`). The role's
//! contract: `crates/vike-core/src/runtime/order_client_id_labels.rs`; the mint every order pays:
//! `crates/vike-core/src/runtime/hot/order_client_id_labels.rs`.

use crate::runtime::order_client_id_labels::MintRow;
use vike_model::events::PositionSide;
use vike_model::orders::client_id::{
    OrderClientIdIntent, OrderClientIdLabels, OrderClientIdLegRole, OrderClientIdPlan,
    OrderClientIdSource, OrderClientIdStem, OrderClientIdStrategyCode, OrderIdKey,
};

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// What a `side` order on `symbol` (empty: the engine's own) does to engine `engine_index`'s folded book.
    ///
    /// How often: once per mint that reads its intent by the order's symbol text (a live core's, a history order's
    /// whose text is read) and per leg of a bracket or a list; never for a history core's plain order.
    pub(crate) fn order_client_id_intent(
        &self,
        engine_index: usize,
        side: i32,
        reduce_only: bool,
        symbol: &str,
    ) -> OrderClientIdIntent {
        let engine = self.engine(engine_index);
        let symbol = if symbol.is_empty() { engine.symbol } else { symbol.into() };
        let cash =
            engine.account.default_margin_mode_of_key(symbol) == vike_model::MarginMode::Cash;
        OrderClientIdIntent::of(
            side,
            reduce_only,
            cash,
            engine.position_size_of_key(symbol, PositionSide::Both),
        )
    }

    /// [`Self::order_client_id_intent`] by the order's INTERNED symbol (a drain's submit, `CoreHot::submit_names`):
    /// its margin mode and its position read by handle, no text compared. Never empty: a drain names a symbol.
    ///
    /// How often: once per drained order's mint that reads its intent (a live core's, a history order's whose text is
    /// read); never for a history core's plain order.
    pub(crate) fn order_client_id_intent_of_key(
        &self,
        engine_index: usize,
        side: i32,
        reduce_only: bool,
        symbol: vike_marketdata::Symbol,
    ) -> OrderClientIdIntent {
        let engine = self.engine(engine_index);
        let cash =
            engine.account.default_margin_mode_of_key(symbol) == vike_model::MarginMode::Cash;
        OrderClientIdIntent::of(
            side,
            reduce_only,
            cash,
            engine.position_size_of_key(symbol, PositionSide::Both),
        )
    }

    /// ONE plain id on engine `engine_index`'s plan for `labels` (a combo's, a long list's leg), and its key from the
    /// same words under [`Self::mint_row`]'s row: one sequence number. On a live core a v2 mint under its row is the key
    /// alone, its id EMPTY ([`Self::mint_order_client_id`]'s rule).
    ///
    /// How often: once per combo, and per leg of a list past 35 legs of one role.
    pub(crate) fn mint_plain(
        &mut self,
        engine_index: usize,
        (src, strat): (OrderClientIdSource, OrderClientIdStrategyCode),
        labels: OrderClientIdLabels,
    ) -> (OrderClientId, OrderIdKey) {
        let plan = self.hot.order_client_id_plans[engine_index];
        let row = self.mint_row(engine_index, plan, src, strat);
        if let Some(row) = row
            && !self.engine(engine_index).registry.frees_finished()
            && let Some(key) = plan.mint_key_under(
                &mut self.hot.order_client_id_gen,
                labels,
                row,
                self.hot.engine.registry.sessions(),
            )
        {
            return (OrderClientId::default(), key);
        }
        plan.mint_keyed(
            &mut self.hot.order_client_id_gen,
            labels,
            row,
            self.hot.engine.registry.sessions(),
        )
    }

    /// [`Self::mint_row`]'s first mint under `entry`'s words: `plan` reads its row and [`CoreHot::mint_rows`] keeps it.
    /// Cold: once per entry, so a mint that finds its row carries none of this.
    ///
    /// How often: once per entry: the first mint under an (engine, source, strategy) on a session and plan.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn read_mint_row(
        &mut self,
        plan: OrderClientIdPlan,
        entry: MintRow,
    ) -> Option<u32> {
        let sessions = self.hot.engine.registry.sessions();
        let row = plan.mint_row(&self.hot.order_client_id_gen, entry.src, entry.strat, sessions);
        self.hot.mint_rows.0.push(MintRow { row, ..entry });
        row
    }

    /// ONE group's stem on engine `engine_index`, lowered on `route`: one sequence number on a v2 session, none on
    /// a v1 one (whose legs then mint whole, one each, as every group did before stems). With it the row its legs' keys
    /// are under and the plan's `U` width ([`Self::mint_row`], `Self::mint_leg`).
    ///
    /// How often: once per bracket and per order list.
    pub(crate) fn mint_stem(
        &mut self,
        route: EngineRoute,
        engine_index: usize,
    ) -> (OrderClientIdStem, Option<(u32, u8)>) {
        let (src, strat) = self.order_client_id_who(route);
        let plan = self.hot.order_client_id_plans[engine_index];
        let row = self.mint_row(engine_index, plan, src, strat);
        let stem = plan.generate_stem(&mut self.hot.order_client_id_gen, src, strat);
        (stem, row.map(|row| (row, plan.shape().u_width)))
    }

    /// ONE leg of `stem` (`intent`, `role`) on engine `engine_index`, and its KEY: under `row` and its `U` width (the
    /// stem's [`Self::mint_stem`] row, or a sender's stem's own, `OrderClientIdStem::row`; `None` parses the leg's text
    /// once). On a live core a v2 stem's leg under its row is the key alone, its id EMPTY (`OrderClientIdStem::leg_key`).
    ///
    /// How often: once per leg of a bracket or an order list.
    pub(crate) fn mint_leg(
        &mut self,
        engine_index: usize,
        stem: &OrderClientIdStem,
        (intent, role): (OrderClientIdIntent, OrderClientIdLegRole),
        row: Option<(u32, u8)>,
    ) -> (OrderClientId, OrderIdKey) {
        let (row, width) = match row {
            Some((row, width)) => (Some(row), width),
            None => (None, self.hot.order_client_id_plans[engine_index].shape().u_width),
        };
        if let Some(row) = row
            && !self.engine(engine_index).registry.frees_finished()
            && let Some(key) =
                stem.leg_key((intent, role), (row, width), self.hot.engine.registry.sessions())
        {
            return (OrderClientId::default(), key);
        }
        stem.leg_keyed(
            &mut self.hot.order_client_id_gen,
            (intent, role),
            (row, width),
            self.hot.engine.registry.sessions(),
        )
    }

    /// **The key of the first leg id a SENDER's stem would name that this node already holds or remembers**
    /// (`order_key_in_use`), under ANY intent: a resend after an unclear reply must find the group it
    /// placed even when a fill in between moved the position the intent was read from. `None` when
    /// the stem is free. A given stem is v2 (`OrderClientIdStem::given`), so the probe draws no sequence number: each
    /// leg's key is built from the stem's row, its `U` and the leg's labels (`OrderClientIdStem::leg_key`), no leg text
    /// rendered or parsed. Cold: per command, `roles.len()` times six probes.
    ///
    /// How often: once per bracket command that names a stem.
    pub(crate) fn stem_in_use(
        &self,
        engine_index: usize,
        stem: &OrderClientIdStem,
        roles: &[OrderClientIdLegRole],
    ) -> Option<OrderIdKey> {
        let sessions = self.hot.engine.registry.sessions();
        let row = stem.row(sessions)?;
        for &role in roles {
            for intent in OrderClientIdIntent::ALL {
                let key = stem.leg_key((intent, role), row, sessions)?;
                if self.order_key_in_use(engine_index, key) {
                    return Some(key);
                }
            }
        }
        None
    }
}

#[cfg(test)]
#[path = "../tests/order_client_id_labels.rs"]
mod tests;
