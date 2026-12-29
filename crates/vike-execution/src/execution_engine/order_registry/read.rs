//! The registry's reads: the sessions it shares, its key index, and the lookups and walks by key,
//! by position and by number.

use std::sync::Arc;
use vike_model::orders::client_id::{OrderIdKey, OrderSessionsRender};
use vike_model::{OrderRecord, OrderStatus};

use crate::OrderCoreId;

use super::{
    Entry, KeyIndex, NameIndex, OrderFigures, OrderHandle, OrderRegistry, OrderRegistryOrders, Row,
};

impl<S: OrderSessionsRender + ?Sized> OrderRegistry<S> {
    /// The session table its keys are read under: a key it answers is one of this table's.
    pub fn sessions(&self) -> &Arc<S> {
        &self.sessions
    }

    /// Read its keys under `sessions` from here on (the core's one table, shared with whoever parses and renders). A
    /// registry takes its table before it holds an order: a key means the same only under the table that gave it, so no
    /// order is filed again under another's (the compile fence's P8). Every caller shares on a fresh registry
    /// (`vike_core`'s `assemble_core`, its account change, `Engine::from_snapshot`) or hands the table it holds.
    /// Cold: once per engine built.
    ///
    /// # Panics
    /// Handed another table while it holds an order.
    pub fn share_sessions(&mut self, sessions: Arc<S>) {
        if Arc::ptr_eq(&self.sessions, &sessions) {
            return;
        }
        assert!(
            self.orders.is_empty(),
            "a registry takes its table before it holds an order: a key means the same only under one table"
        );
        self.sessions = sessions;
    }
}

impl OrderRegistryOrders {
    /// Every order held filed under its key: a fresh key index of the positions.
    pub(super) fn build_key_index(&self) -> KeyIndex {
        let mut index = KeyIndex::default();
        for (at, e) in self.entries.iter().enumerate() {
            if let Some(e) = e {
                index.file(e.key, at);
            }
        }
        index
    }

    /// The name index refiled from the keys in place, when it is filed (a freeing registry's never asked stays so).
    pub(super) fn refile(&mut self) {
        let index = match &mut self.index {
            NameIndex::Key(index) => index,
            NameIndex::Lazy(index) => match index.get_mut() {
                Some(index) => index,
                None => return,
            },
        };
        index.clear();
        for (at, e) in self.entries.iter().enumerate() {
            if let Some(e) = e {
                index.file(e.key, at);
            }
        }
    }

    /// The name index to write, when it is filed.
    pub(super) fn index_mut(&mut self) -> Option<&mut KeyIndex> {
        match &mut self.index {
            NameIndex::Key(index) => Some(index),
            NameIndex::Lazy(index) => index.get_mut(),
        }
    }

    /// The LIVE orders in registry order: `iter().filter(|(_, o)| o.status.is_live())`'s orders, at the cost of the
    /// live ones only, each read as its [`OrderFigures`] (a history core's flat row builds no record and renders no
    /// name: [`Self::key_at`] of a [`Self::live_positions`] position keys one).
    pub fn live(&self) -> impl Iterator<Item = OrderFigures<'_>> {
        self.live_positions().filter_map(|at| self.entry(at)).map(|e| e.order.figures())
    }

    /// [`Self::live`]'s orders as their RECORDS, with the core's number of each ([`OrderHandle::order_core_id`], `None`
    /// while no core numbered it): the live core's sweeps keep what they remember of an order by its number (a history
    /// core runs none: a flat row read here builds its record, the module doc's "A flat row").
    pub fn live_numbered(
        &self,
    ) -> impl Iterator<Item = (Option<OrderCoreId>, OrderIdKey, &OrderRecord)> {
        self.live_positions()
            .filter_map(|at| self.entry(at))
            .map(|e| (e.handle.order_core_id, e.key, &**e.order.record()))
    }

    /// The core's number of the order keyed `key`, `None` when it holds none or no core numbered it.
    pub fn number_of(&self, key: &OrderIdKey) -> Option<OrderCoreId> {
        self.find(key).and_then(|at| self.entry(at)).and_then(|e| e.handle.order_core_id)
    }

    /// When the order at registry position `at` was last written, as `(registry, write)`: equal at two reads only if
    /// the same registry holds it and nothing wrote it in between (the module doc). `None` past the end and at a hole.
    pub fn write_stamp(&self, at: usize) -> Option<(u64, u64)> {
        self.entry(at).map(|e| (self.identity, e.written))
    }

    /// The registry positions of [`Self::live`]'s orders, ascending ([`Self::get_index`] names each).
    pub fn live_positions(&self) -> impl Iterator<Item = usize> {
        self.live
            .iter()
            .copied()
            .filter(|&at| self.entry(at).is_some_and(|e| e.order.status().is_live()))
    }

    /// The order at registry position `at`: `None` past the end and at a hole.
    #[inline]
    pub(super) fn entry(&self, at: usize) -> Option<&Entry> {
        self.entries.get(at)?.as_ref()
    }

    /// The registry position of the order keyed `key` (`IndexMap::get_index_of`): none at once while no order is held;
    /// on a freeing registry not filed yet, one order compared, else the first ask files them all.
    #[inline]
    pub(super) fn find(&self, key: &OrderIdKey) -> Option<usize> {
        match (&self.index, self.entries.as_slice()) {
            (_, []) => None,
            (NameIndex::Key(index), _) => index.find(*key),
            (NameIndex::Lazy(index), [only]) if index.get().is_none() => {
                only.as_ref().is_some_and(|e| e.key == *key).then_some(0)
            }
            (NameIndex::Lazy(index), _) => index.get_or_init(|| self.build_key_index()).find(*key),
        }
    }

    /// How many orders this registry holds (`IndexMap::len`): its holes are no orders.
    pub fn len(&self) -> usize {
        self.entries.len() - self.holes
    }

    /// Whether it holds no order (`IndexMap::is_empty`).
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// One past its last registry position: every position is below it, a hole's too (the module doc). Equal to
    /// [`Self::len`] on a registry that never freed an order.
    pub fn span(&self) -> usize {
        self.entries.len()
    }

    /// `(registry, writes taken)`: equal at two reads only if the same registry holds the orders and none was
    /// written, registered or lent in between ([`Self::write_stamp`] of every order at once). A free or a removal moves
    /// [`Self::frees`] or [`Self::span`] instead.
    pub fn writes(&self) -> (u64, u64) {
        (self.identity, self.writes)
    }

    /// The order keyed `key` (`IndexMap::get`).
    #[expect(
        clippy::borrowed_box,
        reason = "the `IndexMap` this replaced lent `&Box`, and its callers read through it as they did"
    )]
    pub fn get(&self, key: &OrderIdKey) -> Option<&Box<OrderRecord>> {
        self.find(key).and_then(|at| self.entry(at)).map(|e| e.order.record())
    }

    /// The key and the order at registry position `at` (`IndexMap::get_index`): `None` past the end and at a hole.
    #[expect(
        clippy::borrowed_box,
        reason = "the `IndexMap` this replaced lent `&Box`, and its callers read through it as they did"
    )]
    #[inline]
    pub fn get_index(&self, at: usize) -> Option<(OrderIdKey, &Box<OrderRecord>)> {
        self.entry(at).map(|e| (e.key, e.order.record()))
    }

    /// The registry position of the order keyed `key` (`IndexMap::get_index_of`).
    #[inline]
    pub fn get_index_of(&self, key: &OrderIdKey) -> Option<usize> {
        self.find(key)
    }

    /// Whether it holds an order keyed `key` (`IndexMap::contains_key`); a freed id answers no.
    pub fn contains_key(&self, key: &OrderIdKey) -> bool {
        self.find(key).is_some()
    }

    /// Every order with its key, in registration order (`IndexMap::iter`).
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = (OrderIdKey, &Box<OrderRecord>)> {
        self.entries.iter().filter_map(|e| e.as_ref().map(|e| (e.key, e.order.record())))
    }

    /// Every order's key, in registration order (`IndexMap::keys`).
    pub fn keys(&self) -> impl DoubleEndedIterator<Item = OrderIdKey> {
        self.entries.iter().filter_map(|e| e.as_ref().map(|e| e.key))
    }

    /// Every order, in registration order (`IndexMap::values`).
    pub fn values(&self) -> impl DoubleEndedIterator<Item = &Box<OrderRecord>> {
        self.iter().map(|(_, order)| order)
    }

    /// The [`OrderFigures`] of the order at registry position `at` (what [`Self::get_index`]'s record holds of them,
    /// building none): `None` past the end and at a hole.
    #[inline]
    pub fn figures_at(&self, at: usize) -> Option<OrderFigures<'_>> {
        self.entry(at).map(|e| e.order.figures())
    }

    /// The key of the order at registry position `at` (what [`Self::get_index`] pairs with its record), building no
    /// record: `None` past the end and at a hole.
    #[inline]
    pub fn key_at(&self, at: usize) -> Option<OrderIdKey> {
        self.entry(at).map(|e| e.key)
    }

    /// Whether the order at registry position `at` is a plain one a book's typed fill wrap folds on (no combo leg,
    /// nothing kept for a lost answer): `false` past the end and at a hole.
    #[inline]
    pub fn plain_at(&self, at: usize) -> bool {
        self.entry(at).is_some_and(|e| match &e.order {
            Row::Record(order) => {
                order.request.combo_legs.is_empty() && order.deferred_events.is_empty()
            }
            Row::Flat(flat) => flat.request.combo_legs.is_empty(),
        })
    }

    /// The handle of the order at registry position `at`: its number and its interned venue and symbol.
    #[inline]
    pub fn handle(&self, at: usize) -> Option<&OrderHandle> {
        self.entry(at).map(|e| &e.handle)
    }

    /// The registry position of the order the core numbered `id`, `None` when this registry holds no order under it
    /// (another engine's, a freed one, a stale id): one index by the id's slot and one compare.
    #[inline]
    pub fn position_of(&self, id: OrderCoreId) -> Option<usize> {
        let at = (*self.at_of.get(id.index())? as usize).checked_sub(1)?;
        (self.entry(at)?.handle.order_core_id == Some(id)).then_some(at)
    }

    /// The status of the order numbered `id`, as [`Self::status_of`] answers for its name while this registry holds
    /// it. `None` for an order it does not hold by that number (the caller asks by name then).
    #[inline]
    pub fn status_by_core_id(&self, id: OrderCoreId) -> Option<OrderStatus> {
        self.position_of(id).and_then(|at| self.entry(at)).map(|e| e.order.status())
    }

    /// Whether this registry frees finished orders ([`Self::free_finished`]).
    pub fn frees_finished(&self) -> bool {
        self.frees_finished
    }

    /// **Whether every order this registry holds is held under its number** (a freeing registry not filed by name, the
    /// module doc's "The name index"): then a number it does not hold names no order it holds, whatever the name (one
    /// order, one number), so a question by number needs no name. Plan D's N2: a history core asks nothing by name.
    pub fn finds_by_number_alone(&self) -> bool {
        matches!(&self.index, NameIndex::Lazy(index) if index.get().is_none())
    }

    /// Whether this freeing registry has filed its orders by key (asked by key once, or handed an order with no
    /// number): a history core's never is (plan D's N2). Tests ask it.
    pub fn filed_by_key(&self) -> bool {
        matches!(&self.index, NameIndex::Lazy(index) if index.get().is_some())
    }

    /// The status of the order keyed `key` this registry holds: what the id-reuse checks read. A freed order's id is
    /// not kept (the module doc), so it answers `None`.
    pub fn status_of(&self, key: &OrderIdKey) -> Option<OrderStatus> {
        // read off its row (a flat one builds no record)
        self.find(key).and_then(|at| self.entry(at)).map(|e| e.order.status())
    }

    /// Whether this registry holds an order keyed `key` (`contains_key`, read off its row).
    pub fn holds(&self, key: &OrderIdKey) -> bool {
        self.status_of(key).is_some()
    }

    /// How many orders this registry has freed: equal at two reads only if no position moved in between (a position
    /// moves only at a free, the module doc).
    pub fn frees(&self) -> u64 {
        self.frees
    }
}
