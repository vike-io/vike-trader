//! HOT: the mint of ONE plain order's id (`mint_order_client_id`), who made it (`order_client_id_who`) and the session
//! row it is keyed under (`mint_row`, `MintRow::names_alike`): every order of a usual run. The role's contract and the
//! mint rows' types: `crates/vike-core/src/runtime/order_client_id_labels.rs`; the intent read, a group's stem and
//! legs, and a row's first read: `crates/vike-core/src/runtime/cold/order_client_id_labels.rs`.

use crate::runtime::order_client_id_labels::MintRow;
use vike_model::orders::client_id::{
    OrderClientIdIntent, OrderClientIdLabels, OrderClientIdPlan, OrderClientIdSource,
    OrderClientIdStrategyCode, OrderIdKey,
};

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// Who made an order lowered on `route`: a strategy (`S`, its mount's code, `0000` for a mount nobody
    /// gave one) on `EngineRoute::Mount` or while [`CoreHot::order_client_id_owner`] names the mount (its conditional
    /// fire, on its arm's engine); the engine itself (`E`, `0000`) otherwise.
    ///
    /// How often: once per mint: every order a submit lowers with no id of its own, and once per group, list and combo.
    pub(crate) fn order_client_id_who(
        &self,
        route: EngineRoute,
    ) -> (OrderClientIdSource, OrderClientIdStrategyCode) {
        let mount = match route {
            EngineRoute::Mount(i) => Some(i),
            EngineRoute::Payload | EngineRoute::Engine(_) => self.hot.order_client_id_owner,
        };
        match mount {
            // the slot's code, kept since the slot was made (`submit_facts.rs`)
            Some(i) => (OrderClientIdSource::Strategy, self.mount_strategy_code(i)),
            None => (OrderClientIdSource::Engine, OrderClientIdStrategyCode::NONE),
        }
    }

    /// ONE plain order's id for `req` on engine `engine_index`, lowered on `route`: one sequence number, and the id's KEY
    /// from the same words (decision 0317, [`Self::mint_row`]), which its request carries and its facts file where it is
    /// numbered, so nothing parses it. `key`: `req.symbol` interned when the caller holds it (a drain's submit), which
    /// its intent is read by.
    ///
    /// `textless`: the caller reads no text of the order (`lower_submit`'s plain order: no release, no contingency link,
    /// not emulated). On a history core's v2 mint the text is then not minted at all: the id is EMPTY, the key is the
    /// order's, and its text is rendered from the key where it is read (`CoreOrders::name`; decision 0270's amendment
    /// of 2026-12-08). A debug build renders it at the mint and compares (`OrderClientIdPlan::mint_key_under`). **Its
    /// intent label is not read** (decision 0270's amendment of 2026-12-15, the owner's «yes»): the key carries
    /// `OpenLong` whatever the order does, as only a venue, a reconcile and a person read the label, and a history core
    /// shows its text to a log line and `CoreStepper::finish`'s list alone (-63 instructions an order, no margin mode or
    /// position read).
    ///
    /// **A live core mints no text** (the generator-space PR's "Next"): every v2 mint under its session row is its KEY
    /// alone, `textless` or not, its id EMPTY, and every reader renders the text from the key its facts file
    /// (`CoreOrders::name`), as on a history core. A v1 session mints its text, keyed under its row too (the fence's
    /// P9: no mint of the core reads a text into a key).
    ///
    /// How often: once per order a submit lowers with no id of its own (`lower_submit`, each leg of a batch): every
    /// strategy order of a usual run; and once per denial a streak counts under a reserved range.
    pub(crate) fn mint_order_client_id(
        &mut self,
        route: EngineRoute,
        engine_index: usize,
        req: &OrderRequest,
        key: Option<vike_marketdata::Symbol>,
        textless: bool,
    ) -> (OrderClientId, OrderIdKey) {
        let (src, strat) = self.order_client_id_who(route);
        let plan = self.hot.order_client_id_plans[engine_index];
        let row = self.mint_row(engine_index, plan, src, strat);
        // a history core's plain order reads no intent (the method doc)
        let history_plain = textless && self.engine(engine_index).registry.frees_finished();
        let intent = if history_plain {
            OrderClientIdIntent::OpenLong
        } else {
            match key {
                Some(symbol) => self.order_client_id_intent_of_key(
                    engine_index,
                    req.side,
                    req.reduce_only,
                    symbol,
                ),
                None => self.order_client_id_intent(
                    engine_index,
                    req.side,
                    req.reduce_only,
                    &req.symbol,
                ),
            }
        };
        let labels = OrderClientIdLabels::new(src, strat, intent);
        if history_plain
            && let Some(key) = plan.mint_key_under(
                &mut self.hot.order_client_id_gen,
                labels,
                row,
                self.hot.engine.registry.sessions(),
            )
        {
            return (OrderClientId::default(), key);
        }
        if !self.engine(engine_index).registry.frees_finished()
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

    /// **The session row engine `engine_index`'s plan (`plan`, the caller's read of it) mints `src`'s and `strat`'s ids
    /// under** (decision 0317 as amended 2026-12-02): [`CoreHot::mint_rows`]' entry, read once per (engine, source,
    /// strategy) through `OrderClientIdPlan::mint_row` (which hashes the prefix, [`Self::read_mint_row`]), so a mint
    /// hashes nothing.
    ///
    /// How often: once per mint (an order, a plain id, a group's stem): a find over the rows kept, a handful on any
    /// core.
    pub(crate) fn mint_row(
        &mut self,
        engine_index: usize,
        plan: OrderClientIdPlan,
        src: OrderClientIdSource,
        strat: OrderClientIdStrategyCode,
    ) -> u32 {
        let entry = MintRow {
            engine: engine_index,
            src,
            strat,
            session: self.hot.order_client_id_gen.session_str().as_ptr() as usize,
            plan: (plan.shape(), plan.account()),
            // the probe's: `names_alike` reads no row
            row: 0,
        };
        match self.hot.mint_rows.0.iter().find(|r| r.names_alike(&entry)) {
            Some(found) => found.row,
            None => self.read_mint_row(plan, entry),
        }
    }
}

impl MintRow {
    /// Whether `other` is a mint under the same words (its row aside).
    ///
    /// How often: once per row [`CoreThread::mint_row`] probes: one to a handful per mint.
    fn names_alike(&self, other: &MintRow) -> bool {
        self.engine == other.engine
            && self.src == other.src
            && self.strat == other.strat
            && self.session == other.session
            && self.plan == other.plan
    }
}
