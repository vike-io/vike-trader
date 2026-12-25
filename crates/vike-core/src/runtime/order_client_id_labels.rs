//! HOT: runs on every order of a usual run (`mint_order_client_id`); no split without an F0.
//! **The labels a core-made order client id carries, and the mint that renders them** (decision 0270).
//!
//! - **Source and strategy come from the OWNER**: `S` and the mount's `Mount::order_client_id_code` on
//!   `EngineRoute::Mount` (a strategy's submits, groups and budget-latch flatten) and for a strategy's
//!   conditional fire, which lowers on its arm's engine (`CoreHot::order_client_id_owner`); `E` and `0000` for
//!   everything else (an operator's order that reached the core with no id, an operator's fired core-held
//!   stop, a margin call, a flatten leg).
//! - **The intent comes from the routed engine's FOLDED state** (`OrderClientIdIntent::of`): the symbol's
//!   `default_margin_mode_of` (`Cash` is spot) and its net `Both` position before the order. A replay core
//!   that folded the same state labels the same order alike.
//! - **The render is the engine's plan** (`CoreHot::order_client_id_plans`, chosen once per engine): one index and
//!   a straight append, no venue read and no table (the HFT rule). A v1 session renders no label at all,
//!   so it mints today's exact bytes.
//!
//! Per ORDER, never per message: every caller is a command arm in `apply/`.
//!
//! **Every core mint is AFTER routing, through the routed engine's plan, with labels from `crates/vike-core/src/runtime/order_client_id_labels.rs`**
//! (decision 0270; the list above says where the source, strategy and intent labels come from; `CoreHot::order_client_id_owner` is set
//! around a strategy's conditional fire by `release_fired`): `mint_order_client_id` / `mint_stem` mint through `CoreHot::order_client_id_plans` (a v2 mint is the order's
//! KEY alone, its id empty; every reader renders the text from the key, `CoreOrders::name`)
//! (one stem per bracket and list, plain ids for a list past 35 legs of one role and a combo, `mint_plain`; a sender's stem checked by `stem_in_use` under every intent). A cancel-then-new replacement takes `…R<n>` through the same mint
//! (`CoreCold::order_client_id_successor`). An explicit id is asked `crates/vike-core/src/runtime/refusals/unroutable.rs`'s `refuse_explicit_order_client_id` (held
//! answered, the late-retry memory `recent_order_client_ids`, every core-held store: `core_holds_key`) by the single submit and each batch leg,
//! and `order_key_in_use` asks the registry in any status, the memory and the same stores for lists, combos, bracket stems and the successor. A v1 session renders no label: today's bytes. Per order,
//! never per message. ⚠ The replay core holds no live mount, so on a v2 journal the refold lowers a `StrategySubmit`, `OrderEmulationFire` or `MarginCallLiquidate` as its MOUNT's
//! (`crates/vike-core/src/replay/refold.rs`'s `replay_tail`: an `OrderOn` under the mount's id) and its strategy ids carry the owner as live (the order client id v2 boot row). Suite: `runtime/tests/order_client_id_labels.rs`.

use super::*;
use vike_model::events::PositionSide;
use vike_model::orders::client_id::{
    OrderClientIdAccountCode, OrderClientIdIntent, OrderClientIdLabels, OrderClientIdLegRole,
    OrderClientIdPlan, OrderClientIdShape, OrderClientIdSource, OrderClientIdStem,
    OrderClientIdStrategyCode, OrderIdKey,
};

impl<C: ExecutionClient> CoreThread<C> {
    /// Who made an order lowered on `route`: a strategy (`S`, its mount's code, `0000` for a mount nobody
    /// gave one) on `EngineRoute::Mount` or while [`CoreHot::order_client_id_owner`] names the mount (its conditional
    /// fire, on its arm's engine); the engine itself (`E`, `0000`) otherwise.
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

    /// What a `side` order on `symbol` (empty: the engine's own) does to engine `engine_index`'s folded book.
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
    /// (`CoreOrders::name`), as on a history core. A v1 session, or one the parse reads as foreign (no row), mints its
    /// text as before.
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
            && let Some(row) = row
            && let Some(key) = plan.mint_key_under(
                &mut self.hot.order_client_id_gen,
                labels,
                row,
                self.hot.engine.registry.sessions(),
            )
        {
            return (OrderClientId::default(), key);
        }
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

    /// ONE plain id on engine `engine_index`'s plan for `labels` (a combo's, a long list's leg), and its key from the
    /// same words under [`Self::mint_row`]'s row: one sequence number. On a live core a v2 mint under its row is the key
    /// alone, its id EMPTY ([`Self::mint_order_client_id`]'s rule).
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

    /// **The session row engine `engine_index`'s plan (`plan`, the caller's read of it) mints `src`'s and `strat`'s ids
    /// under** (decision 0317 as amended 2026-12-02): [`CoreHot::mint_rows`]' entry, read once per (engine, source,
    /// strategy) through `OrderClientIdPlan::mint_row` (which hashes the prefix, [`Self::read_mint_row`]), so a mint
    /// hashes nothing. Per order, on a live core.
    pub(crate) fn mint_row(
        &mut self,
        engine_index: usize,
        plan: OrderClientIdPlan,
        src: OrderClientIdSource,
        strat: OrderClientIdStrategyCode,
    ) -> Option<u32> {
        let entry = MintRow {
            engine: engine_index,
            src,
            strat,
            session: self.hot.order_client_id_gen.session_str().as_ptr() as usize,
            plan: (plan.shape(), plan.account()),
            row: None,
        };
        match self.hot.mint_rows.0.iter().find(|r| r.names_alike(&entry)) {
            Some(found) => found.row,
            None => self.read_mint_row(plan, entry),
        }
    }

    /// [`Self::mint_row`]'s first mint under `entry`'s words: `plan` reads its row and [`CoreHot::mint_rows`] keeps it.
    /// Cold: once per entry, so a mint that finds its row carries none of this.
    #[cold]
    #[inline(never)]
    fn read_mint_row(&mut self, plan: OrderClientIdPlan, entry: MintRow) -> Option<u32> {
        let sessions = self.hot.engine.registry.sessions();
        let row = plan.mint_row(&self.hot.order_client_id_gen, entry.src, entry.strat, sessions);
        self.hot.mint_rows.0.push(MintRow { row, ..entry });
        row
    }

    /// ONE group's stem on engine `engine_index`, lowered on `route`: one sequence number on a v2 session, none on
    /// a v1 one (whose legs then mint whole, one each, as every group did before stems). With it the row its legs' keys
    /// are under and the plan's `U` width ([`Self::mint_row`], `Self::mint_leg`).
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

/// **The keyed mint's session rows** ([`CoreThread::mint_row`]): one per (engine, source, strategy) the core minted for.
#[derive(Default)]
pub(crate) struct MintRows(Vec<MintRow>);

/// One entry of [`MintRows`]: valid while the engine's plan and the generator's session it was read under are still the
/// ones minting (a test that rewrites a plan or swaps the session reads it again; a debug mint checks its key).
#[derive(Clone, Copy)]
struct MintRow {
    engine: usize,
    src: OrderClientIdSource,
    strat: OrderClientIdStrategyCode,
    /// The address of the generator's session text: a new session is a new text.
    session: usize,
    plan: (OrderClientIdShape, OrderClientIdAccountCode),
    row: Option<u32>,
}

impl MintRow {
    /// Whether `other` is a mint under the same words (its row aside).
    fn names_alike(&self, other: &MintRow) -> bool {
        self.engine == other.engine
            && self.src == other.src
            && self.strat == other.strat
            && self.session == other.session
            && self.plan == other.plan
    }
}

#[cfg(test)]
#[path = "tests/order_client_id_labels.rs"]
mod tests;
