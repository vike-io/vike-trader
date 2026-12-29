//! The registry's writes: insert (boxed and flat), bind a number, free a finished order, remove,
//! and the compaction that keeps positions dense.

use std::sync::OnceLock;
use vike_marketdata::Symbol;
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{ContractValue, LifecycleStep, OrderRecord, OrderRequest, OrderStatus, Venue};

use crate::OrderCoreId;

#[cfg(debug_assertions)]
use super::FLAT_ROWS;

use super::{
    COMPACT_HOLES, Entry, FlatRow, NameIndex, OrderHandle, OrderRegistryOrders, Row, SPARE_BOXES,
    mark, renew_record,
};

impl OrderRegistryOrders {
    /// `IndexMap::insert`: a new key goes last, an existing one keeps its place and takes `order`, live or not.
    pub fn insert(&mut self, key: OrderIdKey, order: OrderRecord) -> Option<OrderRecord> {
        self.insert_full(key, order).1
    }

    /// [`Self::insert`] with the order's registry position (`IndexMap::insert_full`).
    pub fn insert_full(
        &mut self,
        key: OrderIdKey,
        order: OrderRecord,
    ) -> (usize, Option<OrderRecord>) {
        self.insert_full_as(key, order, None)
    }

    /// [`Self::insert_full`] of an order the core numbered `id`. A re-insert over an existing key keeps the order's
    /// place and, given no id, the number its handle had (one name, one order).
    pub fn insert_full_as(
        &mut self,
        key: OrderIdKey,
        order: OrderRecord,
        id: Option<OrderCoreId>,
    ) -> (usize, Option<OrderRecord>) {
        let (at, old) = self.insert_boxed_as(key, Box::new(order), id, None);
        (at, old.map(|o| *o))
    }

    /// The record of the order `request` holds, in a box: a freed order's ([`Self::spare`]), else a new one. The order
    /// is moved out of `request`, which is left `OrderRequest::default()` by a new box and holds the freed order's
    /// request after a freed one (the two exchanged where they lie, nothing copied out and back: the caller overwrites
    /// or drops what it is left).
    pub fn boxed(&mut self, request: &mut OrderRequest) -> Box<OrderRecord> {
        match self.spare.pop() {
            Some(mut spare) => {
                std::mem::swap(request, &mut spare.request);
                renew_record(&mut spare);
                spare
            }
            None => Box::new(OrderRecord::new(std::mem::take(request))),
        }
    }

    /// **Whether the order the core numbered `number` registers as a FLAT row** (the module doc's "A flat row"): on a
    /// registry that frees its finished orders and finds them by number alone, holding none under `number`.
    #[inline]
    pub fn takes_flat(&self, number: OrderCoreId) -> bool {
        self.frees_finished && self.finds_by_number_alone() && self.position_of(number).is_none()
    }

    /// Register `request`, the order the core numbered `number`, as a flat row ([`Self::takes_flat`] said it may),
    /// its registration stamped `created_ms`: the row keeps the box itself, and the caller is handed a freed row's box
    /// for its next order (the old order in it for the caller to overwrite), else a new one. Its registry position, as [`Self::insert_boxed_as`] answers it.
    pub fn insert_flat(
        &mut self,
        request: Box<OrderRequest>,
        number: OrderCoreId,
        names: Option<(Venue, Symbol)>,
        created_ms: i64,
    ) -> (usize, Box<OrderRequest>) {
        debug_assert!(self.takes_flat(number), "a flat registration is a new number's");
        #[cfg(debug_assertions)]
        FLAT_ROWS.with(|rows| rows.set(rows.get() + 1));
        self.settle();
        let handle = OrderHandle::of(&request, Some(number), names);
        let key = request.order_client_id;
        let status = OrderStatus::Initialized;
        let order = Row::Flat(FlatRow {
            request,
            status,
            filled_qty: 0.0,
            average_fill_price: 0.0,
            created_ms,
            record: OnceLock::new(),
        });
        let at = self.entries.len();
        self.entries.push(Some(Entry { key, order, handle, written: 0 }));
        mark(&mut self.live, at, status.is_live());
        self.stamp(at);
        self.set_at_of(number, at);
        (at, self.spare_requests.pop().unwrap_or_default())
    }

    /// **A paper book's typed `Submitted` or `Accepted` on the FLAT row at `at`** (`OrderRecord::take_book_step`'s rule,
    /// the one transition table): `None` when the row at `at` is no flat one (the caller lends its record), else
    /// whether the table took the step, the row as it was when not. A written row is stamped. `#[inline]`: the engine's
    /// book fold (another crate) takes it in its own frame.
    #[inline]
    pub fn take_flat_book_step(&mut self, at: usize, step: LifecycleStep) -> Option<bool> {
        let e = self.entries.get_mut(at)?.as_mut()?;
        let Row::Flat(flat) = &mut e.order else { return None };
        let to = match step {
            LifecycleStep::Submitted | LifecycleStep::Accepted => step.takes_from(flat.status),
            _ => None,
        };
        let Some(to) = to else { return Some(false) };
        flat.status = to;
        flat.drop_record();
        self.writes += 1;
        e.written = self.writes;
        if !to.is_live() {
            mark(&mut self.live, at, false);
        }
        Some(true)
    }

    /// **A born order's typed `Submitted`, and its `Accepted` when `accepted`, on the row at `at`, in ONE write**
    /// (`crate::Engine::fold_book_born`): what the general fold of each step in turn writes there, for the one row the
    /// table takes both from, a row still `Initialized` as its registration left it. A FLAT row writes as
    /// [`Self::take_flat_book_step`] does; a row kept as a RECORD is [`Self::take_record_book_born`]'s. `None`, nothing
    /// written, for any other row; else the row's handle and key. `#[inline]`: as [`Self::take_flat_book_step`].
    ///
    /// How often: once per drained submit a history core's book answered by return.
    #[inline]
    pub fn take_book_born(
        &mut self,
        at: usize,
        accepted: bool,
    ) -> Option<(OrderHandle, OrderIdKey)> {
        let e = self.entries.get_mut(at)?.as_mut()?;
        let Row::Flat(flat) = &mut e.order else {
            return self.take_record_book_born(at, accepted);
        };
        if flat.status != OrderStatus::Initialized {
            return None;
        }
        // the table's targets (`LifecycleStep::takes_from`), both live: the live index keeps the row
        flat.status = if accepted { OrderStatus::Accepted } else { OrderStatus::Submitted };
        flat.drop_record();
        // a write a step, as the steps one by one count them
        self.writes += 1 + u64::from(accepted);
        e.written = self.writes;
        Some((e.handle, e.key))
    }

    /// [`Self::take_book_born`] of a row kept as a RECORD (a registry filed by key registers its orders so), still
    /// `Initialized` and holding no kept event (else its steps take the event road): written as
    /// `OrderRecord::take_book_step` of each step through [`Self::get_index_mut`] writes it, the lend before settled,
    /// the row marked live and lent. `None`, nothing written, for any other row. `#[inline(never)]`: a flat row's
    /// caller (every birth of a registry not filed by key) carries none of it; callgrind 2026-12-27 against it in
    /// line, `sampled-core 100000 market` -0.63/bar and `exits` -1.14/bar (`arms` +0.82/bar).
    ///
    /// How often: once per born order of a registry filed by key (its births after a verb by text, a bracket or an
    /// order list).
    #[inline(never)]
    fn take_record_book_born(
        &mut self,
        at: usize,
        accepted: bool,
    ) -> Option<(OrderHandle, OrderIdKey)> {
        let e = self.entries.get_mut(at)?.as_mut()?;
        let Row::Record(order) = &mut e.order else { return None };
        if order.status != OrderStatus::Initialized || !order.deferred_events.is_empty() {
            return None;
        }
        order.status = if accepted { OrderStatus::Accepted } else { OrderStatus::Submitted };
        self.writes += 1 + u64::from(accepted);
        e.written = self.writes;
        let taken = (e.handle, e.key);
        // as `get_index_mut` leaves a record after its steps
        self.settle();
        mark(&mut self.live, at, true);
        self.lent = Some(at);
        Some(taken)
    }

    /// (debug builds) The row at `at` as a born fold leaves it (`crate::Engine::fold_book_born`'s twin): its status,
    /// its write stamp, the registry's write count, whether the live index holds it, whether it holds a built record (a
    /// row kept as one always does), the lent position. `None` for a record holding a kept event, which the one write
    /// does not take.
    #[cfg(debug_assertions)]
    pub(crate) fn born_row_state(
        &self,
        at: usize,
    ) -> Option<(OrderStatus, u64, u64, bool, bool, Option<usize>)> {
        let e = self.entries.get(at)?.as_ref()?;
        let (status, built) = match &e.order {
            Row::Flat(flat) => (flat.status, flat.record.get().is_some()),
            Row::Record(order) if order.deferred_events.is_empty() => (order.status, true),
            Row::Record(_) => return None,
        };
        let live = self.live.binary_search(&at).is_ok();
        Some((status, e.written, self.writes, live, built, self.lent))
    }

    /// (debug builds) The row at `at` put back as [`Self::born_row_state`] read it: its status, its stamp, the
    /// registry's write count, its live mark and the lent position. A record the steps dropped stays dropped: the one
    /// write drops it too.
    #[cfg(debug_assertions)]
    pub(crate) fn put_born_row_back(
        &mut self,
        at: usize,
        (status, written, writes, live, _, lent): (
            OrderStatus,
            u64,
            u64,
            bool,
            bool,
            Option<usize>,
        ),
    ) {
        if let Some(Some(e)) = self.entries.get_mut(at) {
            match &mut e.order {
                Row::Flat(flat) => flat.status = status,
                Row::Record(order) => order.status = status,
            }
            e.written = written;
            self.writes = writes;
            mark(&mut self.live, at, live);
            self.lent = lent;
        }
    }

    /// **A paper book's typed fill wrap on the FLAT row at `at`** (`OrderRecord::take_book_fill`'s rule): its `qty` at
    /// `price`, valued by `value`, accumulated by the one running VWAP (`OrderRecord::running_fill`). `None` when the
    /// row at `at` is no flat one, else whether the table took the step, the row as it was when not. `#[inline]`: as
    /// [`Self::take_flat_book_step`]. ⚠ Asked only of a row [`Self::plain_at`] said is plain: a combo's wrap takes the
    /// event road, and that one test is the caller's (`Engine::fold_book_wrap`), not asked again per fill here (a debug
    /// build asserts it).
    #[inline]
    pub fn take_flat_book_fill(
        &mut self,
        at: usize,
        step: LifecycleStep,
        qty: f64,
        price: f64,
        value: ContractValue,
    ) -> Option<bool> {
        let e = self.entries.get_mut(at)?.as_mut()?;
        let Row::Flat(flat) = &mut e.order else { return None };
        debug_assert!(flat.request.combo_legs.is_empty(), "a combo's wrap is no flat row's fill");
        let to = match step {
            LifecycleStep::Filled | LifecycleStep::PartiallyFilled => step.takes_from(flat.status),
            _ => None,
        };
        let Some(to) = to else { return Some(false) };
        (flat.filled_qty, flat.average_fill_price) =
            OrderRecord::running_fill(flat.filled_qty, flat.average_fill_price, qty, price, value);
        flat.status = to;
        flat.drop_record();
        self.writes += 1;
        e.written = self.writes;
        if !to.is_live() {
            mark(&mut self.live, at, false);
        }
        Some(true)
    }

    /// **A modify's new terms written on the order at `at` where it lies** (`crate::Engine::modify_order_numbered_plain`,
    /// a history core's plain modify): its size where `qty` is `Some`, and its limit and its trigger where `prices`
    /// (`vike_model::modified_prices`' answer) holds them, exactly what `OrderRecord::apply_valued` writes of the
    /// `OrderModified` that names them, which changes no status. A FLAT row stays flat (the module doc's "A flat row"),
    /// the record a read built from it dropped; a record is written in place. Nothing else moves: the order's status,
    /// fills and live mark are as they were. Stamped, as every write. `false`, nothing written, for no order at `at`.
    ///
    /// How often: once per modify a history core makes in place.
    #[inline]
    pub fn modify_terms_at(
        &mut self,
        at: usize,
        qty: Option<f64>,
        (limit, trigger): (Option<f64>, Option<f64>),
    ) -> bool {
        let Some(e) = self.entries.get_mut(at).and_then(Option::as_mut) else { return false };
        let request = match &mut e.order {
            Row::Flat(flat) => {
                flat.drop_record();
                &mut *flat.request
            }
            Row::Record(record) => &mut record.request,
        };
        if let Some(q) = qty {
            request.qty = q;
        }
        if let Some(p) = limit {
            request.price = Some(p);
        }
        if let Some(t) = trigger {
            request.trigger_price = Some(t);
        }
        self.writes += 1;
        e.written = self.writes;
        true
    }

    /// [`Self::insert_full_as`] of a record already in its box (the engine's registration builds it there). `names` is
    /// the order's `(venue, symbol)` as its caller holds them interned, which its handle takes as they are (`None`:
    /// interned from the record).
    pub fn insert_boxed_as(
        &mut self,
        key: OrderIdKey,
        order: Box<OrderRecord>,
        id: Option<OrderCoreId>,
        names: Option<(Venue, Symbol)>,
    ) -> (usize, Option<Box<OrderRecord>>) {
        // a freeing registry not filed yet finds a numbered order by its number; one with none files them all first
        if let NameIndex::Lazy(index) = &self.index
            && index.get().is_none()
        {
            match id {
                Some(number) => return self.insert_boxed_by_number(key, order, number, names),
                None => self.index = NameIndex::Lazy(OnceLock::from(self.build_key_index())),
            }
        }
        self.settle();
        let is_live = order.status.is_live();
        let handle = OrderHandle::of(&order.request, id, names);
        let (at, old, numbered) = self.insert_key(key, order, handle, id);
        mark(&mut self.live, at, is_live);
        self.stamp(at);
        if let Some(id) = numbered {
            self.set_at_of(id, at);
        }
        (at, old)
    }

    /// [`Self::insert_boxed_as`] of the order numbered `number` on a freeing registry not filed yet (the module doc): one
    /// number, one order, so a held number is the re-registration of its order, and no key is filed.
    fn insert_boxed_by_number(
        &mut self,
        key: OrderIdKey,
        order: Box<OrderRecord>,
        number: OrderCoreId,
        names: Option<(Venue, Symbol)>,
    ) -> (usize, Option<Box<OrderRecord>>) {
        self.settle();
        let is_live = order.status.is_live();
        let handle = OrderHandle::of(&order.request, Some(number), names);
        let held = self.position_of(number);
        let (at, old) = match held.and_then(|at| Some((at, self.entries[at].as_mut()?))) {
            Some((at, e)) => {
                debug_assert_eq!(e.key, key, "one number names one order");
                e.handle = handle;
                let (old, spare) =
                    std::mem::replace(&mut e.order, Row::Record(order)).into_record();
                self.keep_spare_request(spare);
                (at, Some(old))
            }
            None => {
                let at = self.entries.len();
                let order = Row::Record(order);
                self.entries.push(Some(Entry { key, order, handle, written: 0 }));
                (at, None)
            }
        };
        mark(&mut self.live, at, is_live);
        self.stamp(at);
        self.set_at_of(number, at);
        (at, old)
    }

    /// [`Self::insert_boxed_as`]'s filing under `key` in the filed name index: its position, the record it replaced and
    /// its number.
    fn insert_key(
        &mut self,
        key: OrderIdKey,
        order: Box<OrderRecord>,
        handle: OrderHandle,
        id: Option<OrderCoreId>,
    ) -> (usize, Option<Box<OrderRecord>>, Option<OrderCoreId>) {
        match self.index_mut().and_then(|index| index.find(key)) {
            Some(at) => match self.entries[at].as_mut() {
                Some(e) => {
                    let (old, spare) =
                        std::mem::replace(&mut e.order, Row::Record(order)).into_record();
                    let kept = e.handle.order_core_id;
                    e.handle = OrderHandle { order_core_id: id.or(kept), ..handle };
                    let numbered = e.handle.order_core_id;
                    if id.is_some()
                        && kept != id
                        && let Some(kept) = kept
                    {
                        self.clear_at_of(kept, at);
                    }
                    self.keep_spare_request(spare);
                    (at, Some(old), numbered)
                }
                // never: the name index names held orders only; a hole it named takes the order as new
                None => {
                    self.holes = self.holes.saturating_sub(1);
                    let order = Row::Record(order);
                    self.entries[at] = Some(Entry { key, order, handle, written: 0 });
                    (at, None, id)
                }
            },
            None => {
                let at = self.entries.len();
                if let Some(index) = self.index_mut() {
                    index.file(key, at);
                }
                let order = Row::Record(order);
                self.entries.push(Some(Entry { key, order, handle, written: 0 }));
                (at, None, id)
            }
        }
    }

    /// Number the order at registry position `at` `id` (the core numbered a name this registry already held: an
    /// adopted or restored order). The handle's previous number, if any, stops naming it.
    pub fn bind(&mut self, at: usize, id: OrderCoreId) {
        let Some(e) = self.entries.get_mut(at).and_then(Option::as_mut) else { return };
        let previous = e.handle.order_core_id.replace(id);
        if let Some(previous) = previous
            && previous != id
        {
            self.clear_at_of(previous, at);
        }
        self.set_at_of(id, at);
    }

    /// Stop numbering the order the core numbered `id` (its number was freed): it stays, named by its order client id.
    /// `#[inline]`: a number this registry holds no order under (one it freed already) is one test, no call.
    #[inline]
    pub fn unbind(&mut self, id: OrderCoreId) {
        if let Some(at) = self.position_of(id) {
            self.unbind_at(id, at);
        }
    }

    /// [`Self::unbind`] of the order at `at`.
    #[inline(never)]
    fn unbind_at(&mut self, id: OrderCoreId, at: usize) {
        if let Some(e) = self.entries[at].as_mut() {
            e.handle.order_core_id = None;
        }
        self.clear_at_of(id, at);
        // An order held with no number is found by its key from now on, as one registered with none: a freeing
        // registry's index not filed yet is filed here, or a later registration under its key and a new number
        // would file it twice.
        if let NameIndex::Lazy(index) = &self.index
            && index.get().is_none()
        {
            self.index = NameIndex::Lazy(OnceLock::from(self.build_key_index()));
        }
    }

    fn set_at_of(&mut self, id: OrderCoreId, at: usize) {
        let slot = id.index();
        if self.at_of.len() <= slot {
            self.at_of.resize(slot + 1, 0);
        }
        // shortcut: a registry position past u32 would need 2^32 orders in one registry
        self.at_of[slot] = at as u32 + 1;
    }

    fn clear_at_of(&mut self, id: OrderCoreId, at: usize) {
        if let Some(p) = self.at_of.get_mut(id.index())
            && *p as usize == at + 1
        {
            *p = 0;
        }
    }

    /// `IndexMap::get_mut`. The order stays indexed whatever the caller writes, until the next write.
    pub fn get_mut(&mut self, key: &OrderIdKey) -> Option<&mut OrderRecord> {
        self.settle();
        let at = self.find(key)?;
        self.get_index_mut(at)
    }

    /// [`Self::get_mut`] by registry position ([`Self::get_index_of`] names it): the fold's integer handle, so one
    /// hash of the order client id serves every read and write of an event. A flat row lent so becomes its record for
    /// good (the module doc's "A flat row").
    pub fn get_index_mut(&mut self, at: usize) -> Option<&mut OrderRecord> {
        self.settle();
        self.unflatten(at);
        let e = self.entries.get_mut(at)?.as_mut()?;
        mark(&mut self.live, at, true);
        self.lent = Some(at);
        self.writes += 1;
        e.written = self.writes;
        match &mut e.order {
            Row::Record(order) => Some(order),
            // never: unflattened above
            Row::Flat(_) => None,
        }
    }

    /// The flat row at `at`, if any, turned into its record for good; its request box kept spare.
    #[cold]
    #[inline(never)]
    fn unflatten(&mut self, at: usize) {
        let Some(e) = self.entries.get_mut(at).and_then(Option::as_mut) else { return };
        let Row::Flat(flat) = &mut e.order else { return };
        let record = match flat.record.take() {
            Some(record) => record,
            // a freed record's box when there is one, its spent request left in the flat row's box for the next
            // registration: the two requests exchanged where they lie, the record renewed in place
            None => match self.spare.pop() {
                Some(mut spare) => {
                    std::mem::swap(&mut spare.request, &mut *flat.request);
                    renew_record(&mut spare);
                    flat.figures_into(&mut spare);
                    spare
                }
                None => {
                    let request = std::mem::take(&mut *flat.request);
                    Box::new(flat.record_of(request))
                }
            },
        };
        if let Row::Flat(flat) = std::mem::replace(&mut e.order, Row::Record(record)) {
            self.keep_spare_request(Some(flat.request));
        }
    }

    /// Keep `spare`, a flat row's request box, for a flat registration ([`Self::insert_flat`]), up to
    /// [`SPARE_BOXES`]. `#[inline]`: a push, in its caller's frame.
    #[inline]
    fn keep_spare_request(&mut self, spare: Option<Box<OrderRequest>>) {
        if let Some(spare) = spare
            && self.spare_requests.len() < SPARE_BOXES
        {
            self.spare_requests.push(spare);
        }
    }

    /// **Free finished orders from here on** (the module doc): the history stepper's opt-in, never a live engine's. The
    /// name index is filed only when asked from here on (the module doc's "The name index"), and stays filed when it
    /// holds orders already.
    pub fn free_finished(&mut self) {
        self.frees_finished = true;
        if let NameIndex::Key(index) = &mut self.index {
            // an empty registry files nothing until asked by key; one holding orders keeps them filed (an unnumbered
            // one has no number to be found by)
            let index = std::mem::take(index);
            let index = if self.is_empty() { OnceLock::new() } else { OnceLock::from(index) };
            self.index = NameIndex::Lazy(index);
        }
    }

    /// Free `order_client_id`'s order when this registry frees finished orders and the order has finished: the record
    /// goes and its id with it, no longer held ([`Self::status_of`]; the module doc). Its position becomes a hole, and
    /// the holes close when they are as many as the orders held ([`Self::frees`] counts each free). Whether it freed one.
    pub fn free_finished_order(&mut self, key: &OrderIdKey) -> bool {
        if !self.frees_finished {
            return false;
        }
        let Some(at) = self.find(key) else {
            return false;
        };
        self.free_finished_at(at)
    }

    /// [`Self::free_finished_order`] of the order the core numbered `id`: the same free, found by number.
    pub fn free_finished_core_id(&mut self, id: OrderCoreId) -> bool {
        if !self.frees_finished {
            return false;
        }
        match self.position_of(id) {
            Some(at) => self.free_finished_at(at),
            None => false,
        }
    }

    fn free_finished_at(&mut self, at: usize) -> bool {
        if !self.entry(at).is_some_and(|e| e.order.status().is_terminal()) {
            return false;
        }
        self.settle();
        // Taken apart at once, and its row's box handed back at once: nothing of the entry is held across a call, so
        // the build keeps no drop state of a half-moved entry on this per-order path. The shape was a spill or two a
        // freed order once the crates around it moved (callgrind of `crates/vike-bench/benches/core_stepper.rs`'s
        // `core 1000000`, 51 879 freed orders: +42 528 instructions over main as written before, -177 903 as written
        // here).
        let Some(Entry { order, handle, .. }) = self.entries[at].take() else {
            return false;
        };
        if let Some(index) = self.index_mut() {
            index.unfile(at);
        }
        self.holes += 1;
        if let Some(id) = handle.order_core_id {
            self.clear_at_of(id, at);
        }
        debug_assert!(
            self.live.binary_search(&at).is_err(),
            "a finished order holds no live position"
        );
        match order {
            Row::Record(order) => {
                if self.spare.len() < SPARE_BOXES {
                    self.spare.push(order);
                }
            }
            Row::Flat(flat) => self.keep_spare_request(Some(flat.request)),
        }
        self.frees += 1;
        if self.holes >= self.len().max(COMPACT_HOLES) {
            self.compact();
        }
        true
    }

    /// `IndexMap::shift_remove`: every later order moves up a place, the holes closed with it (no core removes an
    /// order; a test does).
    pub fn shift_remove(&mut self, key: &OrderIdKey) -> Option<OrderRecord> {
        self.settle();
        let at = self.find(key)?;
        let removed = self.entries[at].take()?;
        if let Some(index) = self.index_mut() {
            index.unfile(at);
        }
        if let Some(id) = removed.handle.order_core_id {
            self.clear_at_of(id, at);
        }
        if let Ok(slot) = self.live.binary_search(&at) {
            self.live.remove(slot);
        }
        self.holes += 1;
        self.compact();
        let (order, spare) = removed.order.into_record();
        self.keep_spare_request(spare);
        Some(*order)
    }

    /// `IndexMap::clear`.
    pub fn clear(&mut self) {
        self.entries.clear();
        if let Some(index) = self.index_mut() {
            index.clear();
        }
        self.holes = 0;
        self.lent = None;
        self.live.clear();
        self.at_of.iter_mut().for_each(|p| *p = 0);
    }

    /// Stamp a write of the order at `at`.
    fn stamp(&mut self, at: usize) {
        self.writes += 1;
        if let Some(e) = self.entries.get_mut(at).and_then(Option::as_mut) {
            e.written = self.writes;
        }
    }

    /// Drop the order [`Self::get_mut`] lent out from the index if it is no longer live: its borrow is over.
    /// `#[inline]`: nothing lent (every registration and free of a history book) is one test, no call.
    #[inline]
    fn settle(&mut self) {
        if let Some(at) = self.lent.take() {
            self.settle_lent(at);
        }
    }

    /// [`Self::settle`] of the order lent at `at`.
    #[inline(never)]
    fn settle_lent(&mut self, at: usize) {
        let is_live = self.entry(at).is_some_and(|e| e.order.status().is_live());
        mark(&mut self.live, at, is_live);
    }

    /// Close every hole (the module doc; the lend settled): each order moves down over the holes before it, in order,
    /// and its place in the number index and the live index moves with it, in place; the name index, when filed, is
    /// refiled from the keys. One pass over the positions. A debug build checks the indices against a full rebuild.
    fn compact(&mut self) {
        debug_assert!(self.lent.is_none(), "the lend is settled first");
        let mut to = 0;
        let mut live = 0;
        for from in 0..self.entries.len() {
            let Some(e) = &self.entries[from] else { continue };
            if from != to {
                if let Some(id) = e.handle.order_core_id {
                    self.set_at_of(id, to);
                }
                // every position in `to..from` is a hole: the order lands on one
                self.entries.swap(from, to);
            }
            // the live index holds held positions only, ascending: it moves in the same pass
            if self.live.get(live) == Some(&from) {
                self.live[live] = to;
                live += 1;
            }
            to += 1;
        }
        self.entries.truncate(to);
        self.holes = 0;
        self.refile();
        #[cfg(debug_assertions)]
        self.debug_check_indices();
    }

    /// The indices as a rebuild from the orders would make them (debug builds, after [`Self::compact`]).
    #[cfg(debug_assertions)]
    fn debug_check_indices(&self) {
        let live: Vec<usize> = (0..self.entries.len())
            .filter(|&at| self.entry(at).is_some_and(|e| e.order.status().is_live()))
            .collect();
        debug_assert_eq!(live, self.live, "the moved live index is the rebuilt one");
        let filed = match &self.index {
            NameIndex::Key(index) => Some(index.filed),
            NameIndex::Lazy(index) => index.get().map(|i| i.filed),
        };
        for (at, e) in self.entries.iter().enumerate() {
            let Some(e) = e else { continue };
            if filed.is_some() {
                debug_assert_eq!(self.find(&e.key), Some(at), "the name index finds each order");
            }
            if let Some(id) = e.handle.order_core_id {
                debug_assert_eq!(
                    self.position_of(id),
                    Some(at),
                    "the number index finds each order"
                );
            }
        }
        if let Some(filed) = filed {
            debug_assert_eq!(filed, self.len(), "the name index holds every order, no hole");
        }
    }
}
