//! COLD: the order-facts doors no backtest path pays: a text's or a key's number (`intern_order`,
//! `intern_order_key`, `number_lowered`, `number_of_key`), a number's text or key (`name_of_number`, `name_of_key`,
//! `key_of_leg`), a mount's or a row's filing (`set_mount_of_key`, `set_row_of_key`), the release of an order a
//! registry kept (`release_order`) and the white-box tests' reads. The role's contract and its container:
//! `crates/vike-core/src/runtime/order_facts.rs`; the doors every order and fill pays:
//! `crates/vike-core/src/runtime/hot/order_facts.rs`.

use std::borrow::Cow;

use vike_execution::OrderCoreId;
use vike_model::OrderClientId;
use vike_model::orders::client_id::OrderIdKey;

#[cfg(test)]
use vike_model::OrderStrategyId;

impl<C: vike_execution::ExecutionClient> super::CoreThread<C> {
    /// The number of engine `engine`'s order `order_client_id` (`None`: a name on no engine in particular, a refusal id
    /// or a seed by name), minted when the core has none, for a name that may ALREADY sit in an engine's registry (an
    /// explicit id, a restored or adopted order): that engine's registry is told the number (every registry that holds
    /// the name, for `None`), so the fold names it by number from here on. The same id on another engine is another
    /// order under another number (decision 0207's point 5). A freshly minted name uses [`Self::intern_minted`] (no
    /// registry has it).
    ///
    /// How often: once per order text a contingency names (`apply/contingency.rs`) or a test files; never per plain
    /// order.
    pub(crate) fn intern_order(
        &mut self,
        engine: Option<usize>,
        order_client_id: &OrderClientId,
    ) -> OrderCoreId {
        // the name's key parsed once, here (THE parse, where it enters)
        let key = self.key_of_name(order_client_id.as_str());
        self.intern_order_key(engine, key, order_client_id)
    }

    /// [`Self::intern_order`] of the order keyed `key` whose text is `order_client_id` (a verb's explicit id, which its
    /// door keyed; EMPTY for an order a store holds by key alone, whose name its key renders): nothing parsed.
    ///
    /// How often: once per order filed by its key off the plain path (a contingency leg, a modify, the assembly, a
    /// restore, an emulated order); never per plain order.
    pub(crate) fn intern_order_key(
        &mut self,
        engine: Option<usize>,
        key: OrderIdKey,
        order_client_id: &OrderClientId,
    ) -> OrderCoreId {
        let known = self.number_of_key(engine, key);
        // the known order (filed under `engine` now when it was under none), else a new one
        let id = self.hot.orders.intern_key(engine, key, order_client_id);
        if known.is_some() {
            return id;
        }
        let engines = match engine {
            Some(e) => e..=e,
            None => 0..=self.hot.extra_engines.len(),
        };
        for i in engines {
            let registry = &mut self.engine_mut(i).registry;
            if let Some(at) = registry.get_index_of(&key) {
                registry.bind(at, id);
            }
        }
        id
    }

    /// **Number an order a lowering sends onto engine `engine`** (the one rule of where a number is minted, past every
    /// refusal of the lowering): EVERY order, whatever its engine (plan D's N4′: every store that links or tracks an
    /// order holds it by this number). The engine and, when the engine needs one, the row are recorded
    /// (`order_client_id_row_needed`, what the old row map held), and the number goes on [`CoreHot::lowered`](super::CoreHot::lowered), one per
    /// order the lowering returns. `key` is the name's key (its mint's, or its request's: the door keyed it), so
    /// nothing is parsed. `minted`: no registry can hold the name yet (a fresh mint), so none is asked. A mint that
    /// drew no text (an EMPTY name) is numbered by [`Self::number_lowered_key`].
    ///
    /// ⚠ **A lowering's buffer holds its own numbers alone, one per order it returns, in their order**: a lowering
    /// nested in a pump leaves no number in the buffer of the lowering that pumped (`CoreThread::pump_client_events`
    /// cuts them off), so the returned orders are the buffer's numbers, by position. `lower_strategy_with`, `submit_fired`'s
    /// `release_fired` and `latch_mount` read them so (a test build checks the count).
    ///
    /// shortcut: the number of an order on an engine that collects no order events (no mount on it) is not freed at
    /// its terminal (nothing there hears it): it lives as long as that live registry keeps the order, which is for
    /// ever (decision 0207), one facts row beside each registry row; a terminal hook on those engines frees it.
    ///
    /// How often: once per order lowered with an explicit id or a drawn text (a combo, a submit that is not plain); a
    /// plain order takes [`Self::number_lowered_key`].
    pub(crate) fn number_lowered(
        &mut self,
        order_client_id: &OrderClientId,
        key: OrderIdKey,
        engine: usize,
        minted: bool,
    ) -> OrderCoreId {
        let slot = if minted {
            self.intern_minted(engine, order_client_id, key)
        } else {
            self.intern_order_key(Some(engine), key, order_client_id)
        };
        self.note_order_engine(slot, engine);
        if let Some(lowered) = self.hot.lowered.as_mut() {
            lowered.push(Some(slot));
        }
        slot
    }

    /// [`Self::number_lowered_key`] for the cold group mints (a combo's, a batch's, a group's legs): one out-of-line
    /// body, so `number_lowered_key`'s `inline(always)` copy stays the drain's alone (`lower_submit`) and the group
    /// mints share one; inlined in each, their copies pushed `tick_streams_stepper`'s last writable segment over a page
    /// edge, one more `/proc/self/maps` line for glibc to parse at every start (F0 2026-12-15: `tick-core-msg-streams
    /// 1000000 0 4` +2.5k a process, the same at a tenth of the quotes).
    ///
    /// How often: once per order a group mint numbers (a combo, a batch, a group's legs); never per plain order.
    #[cold]
    #[inline(never)]
    pub(crate) fn number_lowered_key_cold(
        &mut self,
        key: OrderIdKey,
        engine: usize,
    ) -> OrderCoreId {
        self.number_lowered_key(key, engine)
    }

    /// [`Self::number_lowered`] of a fresh mint keyed `key` (a group's legs, a list's), its key filed beside its facts
    /// as every order's is. A leg minted with no text (a live core's) is numbered by its key alone: its name is
    /// rendered from it ([`Self::number_lowered_key`]).
    ///
    /// How often: once per order an order list or a keyed submit numbers; never per plain order.
    pub(crate) fn number_keyed(
        &mut self,
        order_client_id: &OrderClientId,
        key: OrderIdKey,
        engine: usize,
    ) -> OrderCoreId {
        if order_client_id.is_empty() {
            return self.number_lowered_key_cold(key, engine);
        }
        self.number_lowered(order_client_id, key, engine, true)
    }

    /// The order client id of the order numbered `leg` (its facts' one copy), for an engine's call, a note or a log
    /// line: empty for a number freed since.
    ///
    /// How often: once per order text rendered for a record, a note or a person (a contingency, a publish, a held
    /// release); never per plain order.
    pub(crate) fn name_of_number(&self, leg: OrderCoreId) -> OrderClientId {
        self.hot.orders.name(leg).map(Cow::into_owned).unwrap_or_default()
    }

    /// The KEY of the id `name` under the core's one session table (decision 0317 as amended 2026-12-02): THE parse, once
    /// where an id comes in (an operator's verb, a journal's or a config's text), for a store kept by key (the arms).
    ///
    /// How often: once per text a conditional, a restore, the write-ahead or a refusal turns into a key; never on the
    /// backtest path.
    pub(crate) fn key_of_name(&self, name: &str) -> OrderIdKey {
        self.hot.engine.registry.sessions().parse(name)
    }

    /// The KEY of the order numbered `leg`: the one filed beside its facts where it was numbered (every birth of an
    /// order's facts files it: the module doc), so nothing is parsed. A number freed since answers
    /// [`OrderIdKey::EMPTY`] (its key went with its facts, [`CoreOrders::release`]; what its empty name parsed to
    /// before). A live number with no key filed is a bug: a debug build stops on it, a release one answers EMPTY too
    /// (a key no order carries, so the engine call it feeds names nothing), never a parse of its name.
    ///
    /// How often: once per leg a contingency, a modify, a broker drain, a rebalance or the close watchdog names; never
    /// per plain order.
    pub(crate) fn key_of_leg(&self, leg: OrderCoreId) -> OrderIdKey {
        let key = self.hot.orders.key(leg);
        debug_assert!(
            key.is_some() || self.hot.orders.get(leg).is_none(),
            "an order numbered with no key filed: {leg:?}"
        );
        key.unwrap_or(OrderIdKey::EMPTY)
    }

    /// The key of the text `name` when the core's one session table holds it, without adding it (THE parse without its
    /// insert, `vike_model::orders::client_id::OrderSessions::lookup`): `None` for a text no order of the core carries.
    ///
    /// How often: once per text a restore, a journal record or a contingency looks up; never on the backtest path.
    pub(crate) fn key_lookup(&self, name: &str) -> Option<OrderIdKey> {
        self.hot.engine.registry.sessions().lookup(name)
    }

    /// The id `key` names, rendered by the core's one session table: for a journal record, a note, a published row.
    ///
    /// How often: once per refusal, note, publish or record that shows an order's text; never per plain order
    /// (measured: no instruction on the backtest path).
    pub(crate) fn name_of_key(&self, key: OrderIdKey) -> OrderClientId {
        self.hot.engine.registry.sessions().render(key)
    }

    /// The id `key` names, for a log line or a note: rendered by the core's one session table only when it is printed.
    ///
    /// How often: once per refusal, modify note or failed debug check that shows a key; never on the backtest path.
    pub(crate) fn key_shown(
        &self,
        key: OrderIdKey,
    ) -> vike_model::orders::client_id::OrderIdKeyDisplay<'_> {
        self.hot.engine.registry.sessions().display(key)
    }

    /// The engine the order numbered `leg` sits on: its row, else the engine its lowering sent it to (what
    /// `engine_of_order_key(..).unwrap_or(0)` answered by its key), engine 0 for one the core holds no facts of.
    ///
    /// How often: once per contingency or trade-link read of an order's engine; never per plain order.
    pub(crate) fn engine_of_number(&self, leg: OrderCoreId) -> usize {
        self.hot.orders.get(leg).and_then(|f| f.row.or(f.engine)).unwrap_or(0)
    }

    /// The registry figures of the order numbered `leg`, on its engine ([`Self::engine_of_number`]): by its number, else
    /// by its filed key (an order its registry holds unnumbered: a restored one). A history core's flat row builds no
    /// record.
    ///
    /// How often: once per contingency or held stop that reads an order's figures; never per plain order.
    pub(crate) fn figures_of_number(
        &self,
        leg: OrderCoreId,
    ) -> Option<vike_execution::execution_engine::OrderFigures<'_>> {
        let registry = &self.engine(self.engine_of_number(leg)).registry;
        let at = match registry.position_of(leg) {
            Some(at) => at,
            None => registry.get_index_of(&self.hot.orders.key(leg)?)?,
        };
        registry.figures_at(at)
    }

    /// A test's [`Self::number_of_key`] of the order named `order_client_id`.
    ///
    /// How often: never outside a test.
    #[cfg(test)]
    pub(crate) fn number_of_name(
        &self,
        engine: Option<usize>,
        order_client_id: &OrderClientId,
    ) -> Option<OrderCoreId> {
        match engine {
            Some(e) => self.hot.orders.id_on(e, order_client_id),
            None => self.hot.orders.id_of(order_client_id),
        }
    }

    /// The number of engine `engine`'s order keyed `key` (`None`: the one order of that key), for a key that reaches a
    /// store keyed by number from outside it (a modify's, a cancel's, a venue's): asked by the key, no text; `None` for an
    /// order the core never numbered, which no such store holds.
    ///
    /// How often: once per order a modify, a contingency, a restore, a held release or an emulated order asks by its
    /// key, and once per fill whose engine captured no number; never per plain order.
    pub(crate) fn number_of_key(
        &self,
        engine: Option<usize>,
        key: OrderIdKey,
    ) -> Option<OrderCoreId> {
        match engine {
            Some(e) => self.hot.orders.id_on_key(e, key),
            None => self.hot.orders.id_of_key(key),
        }
    }

    /// `apply_intent_routed` with the numbers of the orders it lowered ([`Self::number_lowered`], one per order it
    /// returns), for a store that keeps them by number: the lowering fills a buffer of its own, the outer one is put
    /// back after.
    ///
    /// How often: once per numbered intent a modify, a conditional, an emulated order or the close watchdog applies;
    /// never on the backtest path.
    pub(crate) fn apply_intent_numbered(
        &mut self,
        intent: vike_model::OrderIntent,
        now: i64,
        cancel_intent: vike_model::OrderCancelIntent,
        route: super::EngineRoute,
    ) -> (Vec<OrderClientId>, Vec<OrderCoreId>) {
        let outer = self.hot.lowered.replace(Vec::new());
        let names = self.apply_intent_routed(intent, now, cancel_intent, route);
        let numbers = std::mem::replace(&mut self.hot.lowered, outer).unwrap_or_default();
        (names, numbers.into_iter().flatten().collect())
    }

    /// **The number a store keeps engine `engine`'s order keyed `key` by** (plan D's N4′), `key` and `number` what a walk
    /// of that engine's registry read off its row: that number while it names an order, else the one the core holds
    /// for the key, else one numbered now under the key and bound to the registry (an adopted or restored order no
    /// lowering numbered). Nothing parsed. Cold: a sweep's or a store's, never the fold's.
    ///
    /// How often: once per order the order watchdog and the delivery window walk; never on the backtest path.
    pub(crate) fn number_of_walked(
        &mut self,
        engine: usize,
        key: OrderIdKey,
        number: Option<OrderCoreId>,
    ) -> OrderCoreId {
        match number {
            Some(n) if self.hot.orders.get(n).is_some() => n,
            _ => self.intern_order_key(Some(engine), key, &OrderClientId::default()),
        }
    }

    /// The status of the order numbered `order` in its engine's registry (`None`: no registry holds it): a store's
    /// self-cleaning prune reads it.
    ///
    /// How often: once per order a watchdog, a conditional or the cold order lane asks the status of; never per plain
    /// order.
    pub(crate) fn status_of_number(&self, order: OrderCoreId) -> Option<vike_model::OrderStatus> {
        self.figures_of_number(order).map(|mo| mo.status)
    }

    /// The order `slot` names when it is still numbered, else the number of engine `engine`'s order `order_client_id`
    /// (`None`: the one order of that name; a stale number, or an order its engine held without one): the per-order
    /// path asks by number and pays a hash only on the fallback.
    ///
    /// How often: once per LIVE fill `ingest.rs` resolves; never on the backtest path.
    #[inline]
    pub(crate) fn order_of(
        &self,
        slot: Option<OrderCoreId>,
        engine: Option<usize>,
        order_client_id: &OrderIdKey,
    ) -> Option<OrderCoreId> {
        match slot {
            Some(s) if self.hot.orders.get(s).is_some() => Some(s),
            _ => self.number_of_key(engine, *order_client_id),
        }
    }

    /// The number of a name the core just minted for engine `engine` under `key`: no registry holds it yet, so none is
    /// asked, and nothing is parsed ([`CoreOrders::insert_minted`]).
    ///
    /// How often: once per order [`Self::number_lowered`] numbers with a text; never per plain order.
    #[inline]
    pub(crate) fn intern_minted(
        &mut self,
        engine: usize,
        order_client_id: &OrderClientId,
        key: OrderIdKey,
    ) -> OrderCoreId {
        self.hot.orders.insert_minted(engine, order_client_id, key)
    }

    /// Free `id`'s facts when no role keeps them, and tell every registry the number is gone (an order a registry
    /// keeps is named by its order client id from then on). Whether it freed them.
    ///
    /// How often: once per order a prune frees off a registry that kept it (`hot/order_events.rs`'s else arm), once per
    /// replaced order's old number, per modify and per unmount; a backtest's prune frees by number.
    pub(crate) fn release_order(&mut self, id: OrderCoreId) -> bool {
        if !self.hot.orders.release(id) {
            return false;
        }
        for i in 0..=self.hot.extra_engines.len() {
            self.engine_mut(i).registry.unbind(id);
        }
        true
    }

    /// The mount that minted engine `engine`'s order keyed `key` (`None`: THE order keyed so, none when several engines
    /// hold one), a cold reader's one hash: asked by the key, nothing rendered or parsed.
    ///
    /// How often: once per closed trade, execution report, publish, reconcile or close-watchdog read of a key's mount;
    /// never per plain order.
    pub(crate) fn mount_of_key_on(&self, engine: Option<usize>, key: OrderIdKey) -> Option<usize> {
        self.number_of_key(engine, key).and_then(|id| self.hot.orders.mount(id))
    }

    /// A test's [`Self::mount_of_key_on`] of THE order named `order_client_id`: the text is keyed where the test holds it.
    ///
    /// How often: never outside a test.
    #[cfg(test)]
    pub(crate) fn mount_of_name(&self, order_client_id: &OrderClientId) -> Option<usize> {
        self.mount_of_name_on(None, order_client_id)
    }

    /// A test's [`Self::mount_of_key_on`] of engine `engine`'s order named `order_client_id`.
    ///
    /// How often: never outside a test.
    #[cfg(test)]
    pub(crate) fn mount_of_name_on(
        &self,
        engine: Option<usize>,
        order_client_id: &OrderClientId,
    ) -> Option<usize> {
        self.number_of_name(engine, order_client_id).and_then(|id| self.hot.orders.mount(id))
    }

    /// A test's engine row of THE order named `order_client_id` (none when several engines hold one).
    ///
    /// How often: never outside a test.
    #[cfg(test)]
    pub(crate) fn row_of_name(&self, order_client_id: &OrderClientId) -> Option<usize> {
        let id = self.number_of_name(None, order_client_id)?;
        self.hot.orders.get(id).and_then(|f| f.row)
    }

    /// A test's [`Self::set_mount_of_key`] of the order named `order_client_id`, its text parsed here.
    ///
    /// How often: never outside a test.
    #[cfg(test)]
    pub(crate) fn set_mount_of_name(
        &mut self,
        order_client_id: &OrderClientId,
        mount: usize,
    ) -> OrderCoreId {
        let id = self.intern_order(None, order_client_id);
        if let Some(f) = self.hot.orders.get_mut(id) {
            f.mount = Some(mount);
        }
        id
    }

    /// File the order keyed `key` as mount `mount`'s (a restore seed, keyed where it came in: nothing parsed), by its
    /// key alone: filed under no engine when the core numbered it on none, so the first engine that numbers it takes
    /// it. Its number.
    ///
    /// How often: once per order the assembly or a runtime mount files under its mount; never per plain order.
    pub(crate) fn set_mount_of_key(&mut self, key: OrderIdKey, mount: usize) -> OrderCoreId {
        let id = self.intern_order_key(None, key, &OrderClientId::default());
        if let Some(f) = self.hot.orders.get_mut(id) {
            f.mount = Some(mount);
        }
        id
    }

    /// File the REFUSAL id `refusal_id` the core just minted as mount `mount`'s: [`Self::set_mount_of_key`] of a name
    /// no registry holds (a refusal names no order), numbered with no question by name
    /// ([`CoreOrders::insert_minted_refusal`]), so a refusal on a history core builds no index (plan D's N2). Its
    /// number; `key` is the one its mint built ([`Self::mint_refusal_id`]), [`Self::key_of_leg`]'s from then on.
    ///
    /// How often: once per refused order a broker drain or a rebalance files under its mount; never on the backtest
    /// path.
    pub(crate) fn set_mount_of_refusal(
        &mut self,
        (refusal_id, key): (&OrderClientId, OrderIdKey),
        mount: usize,
    ) -> OrderCoreId {
        let id = self.hot.orders.insert_minted_refusal(refusal_id, key);
        if let Some(f) = self.hot.orders.get_mut(id) {
            f.mount = Some(mount);
        }
        id
    }

    /// Give the order `id` the engine row `engine` (it routes back by it) and record the engine it went to.
    ///
    /// How often: once per row the cold order lane, [`Self::set_row_of_name`] or [`Self::set_row_of_key`] writes; never
    /// per plain order.
    #[inline]
    pub(crate) fn set_row(&mut self, id: OrderCoreId, engine: usize) {
        if let Some(f) = self.hot.orders.get_mut(id) {
            f.row = Some(engine);
            f.engine = Some(engine);
        }
    }

    /// [`Self::set_row`] by name (a cold seed): engine `engine`'s order `order_client_id`.
    ///
    /// How often: once per named order the assembly files a row for; never on the backtest path.
    pub(crate) fn set_row_of_name(
        &mut self,
        order_client_id: &OrderClientId,
        engine: usize,
    ) -> OrderCoreId {
        let id = self.intern_order(Some(engine), order_client_id);
        self.set_row(id, engine);
        id
    }

    /// [`Self::set_row_of_name`] of engine `engine`'s order keyed `key` (a request's, a store's, a restored line's
    /// keyed where it came in): nothing parsed.
    ///
    /// How often: once per order a restore, a late join, a held release or a submit that is not plain files a row for;
    /// never per plain order.
    pub(crate) fn set_row_of_key(&mut self, key: OrderIdKey, engine: usize) -> OrderCoreId {
        let id = self.intern_order_key(Some(engine), key, &OrderClientId::default());
        self.set_row(id, engine);
        id
    }

    /// Record the engine order `id` was sent to, and its row when the engine needs one (`order_client_id_row_needed`).
    ///
    /// How often: once per order [`Self::number_lowered`] numbers; never per plain order.
    #[inline]
    pub(crate) fn note_order_engine(&mut self, id: OrderCoreId, engine: usize) {
        let row = self.order_client_id_row_needed(engine);
        if let Some(f) = self.hot.orders.get_mut(id) {
            f.engine = Some(engine);
            if row {
                f.row = Some(engine);
            }
        }
    }

    /// Whether the core's numbers and every registry agree (the INV of the numeric-id spec): each registry order that
    /// carries a number is the order the core's number names, under the same name. A registry order WITHOUT a number
    /// is read by name on every path (the fallback answers what the old maps did), so it is no breach. Debug builds
    /// ask it at the end of every dispatch.
    ///
    /// How often: once per prune of the ended orders in a debug build (`hot/order_events.rs`); never in a release
    /// build.
    #[cfg(debug_assertions)]
    pub(crate) fn debug_check_order_ids(&self) {
        // The walk is O(registry) per delivery: a core holding more orders than a scenario test does (a large
        // journal's refold) skips it, or the check alone would make that refold quadratic.
        const CHECKED_UP_TO: usize = 512;
        if (0..=self.hot.extra_engines.len()).map(|i| self.engine(i).registry.len()).sum::<usize>()
            > CHECKED_UP_TO
        {
            return;
        }
        for i in 0..=self.hot.extra_engines.len() {
            let registry = &self.engine(i).registry;
            // positions, not a count: a history core's freed orders leave holes (`OrderRegistry::span`)
            for at in 0..registry.span() {
                let Some(key) = registry.key_at(at) else { continue };
                let Some(id) = registry.handle(at).and_then(|h| h.order_core_id) else { continue };
                let name = &registry.sessions().render(key);
                assert_eq!(
                    registry.position_of(id),
                    Some(at),
                    "engine {i}: {name}'s number finds it"
                );
                assert_eq!(
                    self.hot.orders.name(id).as_deref(),
                    Some(name),
                    "engine {i}: {name}'s number is the core's"
                );
            }
        }
    }
}

/// What the white-box tests read where they read the maps the facts replaced.
#[cfg(test)]
impl<C: vike_execution::ExecutionClient> super::CoreThread<C> {
    /// The order client id mount `mount`'s strategy id `id` names now.
    ///
    /// How often: never outside a test.
    pub(crate) fn id_named(&self, mount: usize, id: OrderStrategyId) -> Option<String> {
        let order = self.hot.orders.id_order(mount, id)?;
        self.hot.orders.name(order).map(|name| name.as_str().to_string())
    }

    /// File `order_client_id` under mount `mount`'s strategy id `id`, as a mint files it.
    ///
    /// How often: never outside a test.
    pub(crate) fn file_id_named(
        &mut self,
        mount: usize,
        id: OrderStrategyId,
        order_client_id: &str,
    ) {
        let order = self.intern_order(None, &OrderClientId::new(order_client_id));
        if let Some(f) = self.hot.orders.get_mut(order) {
            f.mount = Some(mount);
        }
        if let Some(old) = self.hot.orders.file_id(order, mount, id) {
            self.release_order(old);
        }
    }

    /// THE number of the order named `name` (`None`: none, or several engines'): a test asks a store kept by number by
    /// the name it knows.
    ///
    /// How often: never outside a test.
    pub(crate) fn number_named(&self, name: impl AsRef<str>) -> Option<OrderCoreId> {
        self.hot.orders.id_of(&OrderClientId::new(name.as_ref()))
    }

    /// The number of `name`, numbered on no engine in particular when the core holds none: a test planting an order in a
    /// store kept by number.
    ///
    /// How often: never outside a test.
    pub(crate) fn numbered(&mut self, name: impl AsRef<str>) -> OrderCoreId {
        self.intern_order(None, &OrderClientId::new(name.as_ref()))
    }

    /// Whether the order named `name` is a HELD leg (`held_orders`).
    ///
    /// How often: never outside a test.
    pub(crate) fn held_named(&self, name: impl AsRef<str>) -> bool {
        self.number_named(name).is_some_and(|n| self.cold.held_orders.contains_key(n))
    }

    /// Whether the order named `name` is a leg of the contingency book.
    ///
    /// How often: never outside a test.
    pub(crate) fn book_named(&self, name: impl AsRef<str>) -> bool {
        self.number_named(name).is_some_and(|n| self.cold.contingency.contains(n))
    }

    /// Whether the order named `name` is a held (unarmed) leg of the contingency book.
    ///
    /// How often: never outside a test.
    pub(crate) fn book_held_named(&self, name: impl AsRef<str>) -> bool {
        self.number_named(name).is_some_and(|n| self.cold.contingency.is_held(n))
    }

    /// When the stuck-order ladder confirmed the order named `name` (`confirm_issued_ms`).
    ///
    /// How often: never outside a test.
    pub(crate) fn confirm_named(&self, name: impl AsRef<str>) -> Option<i64> {
        self.number_named(name).and_then(|n| self.cold.confirm_issued_ms.get(n))
    }

    /// How many orders are filed under an id.
    ///
    /// How often: never outside a test.
    pub(crate) fn ids_count(&self) -> usize {
        self.hot.orders.ids_len()
    }

    /// The names of the orders a mount minted, sorted (the old mount map's keys).
    ///
    /// How often: never outside a test.
    pub(crate) fn mounted_names(&self) -> Vec<String> {
        self.hot.orders.names_where(|f| f.mount.is_some()).into_iter().map(String::from).collect()
    }

    /// How many orders have an engine row (the old row map's `len`).
    ///
    /// How often: never outside a test.
    pub(crate) fn rowed_orders(&self) -> usize {
        self.hot.orders.names_where(|f| f.row.is_some()).len()
    }
}
