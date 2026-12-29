//! [`OrderRegistry`]: every order an engine holds, in registration order and found by its KEY
//! ([`vike_model::orders::client_id::OrderIdKey`], decision 0317), and an index of the LIVE ones
//! ([`vike_model::OrderStatus::is_live`]).
//!
//! A live engine's registry never evicts an ENDED order (decision 0207: it refuses a reused order client id the engine
//! holds answered or finished), so it only grows with uptime, while the walks that run per publish and per
//! submit (the margin and exposure of the orders in flight, the reduce-only cover, the cash book's orders
//! out) count only the live ones. [`OrderRegistry::live`] walks those at the cost of the live ones alone.
//!
//! **A history core's registry frees its FINISHED orders** ([`OrderRegistry::free_finished`], the opt-in the
//! backtest stepper `vike_core::history::CoreStepper` turns on and no live engine does): the core hands it each order
//! at the tail of the dispatch that saw it end ([`OrderRegistry::free_finished_order`]; a history core keeps no linger,
//! `vike_core`'s `assemble_core`), and **the id goes with the record: a freed id is NOT kept spent** (the owner's «yes»
//! of 2026-12-15, decision 0207's amendment of that day). [`OrderRegistry::status_of`] and [`OrderRegistry::holds`]
//! answer the orders held, so they no longer refuse a freed id brought again. No backtest brings an explicit id (a
//! strategy's every id is minted, decision 0313), and a freed id of the core's own minted space is still refused at
//! the entry of every verb (`vike_core`'s `refuse_minted_space_ids`): only a refusal's words differ. The spent-id table
//! this replaced cost 92 instructions an order (`core 1000000`: -4.77 instr/bar without it, F0 of 2026-12-15). What a
//! freed order no longer answers is its record (its request, fills, lineage); a backtest's verbs name orders by their
//! tags, which a terminal retires first. A reader that names orders by position starts over when
//! [`OrderRegistry::frees`] moved (`vike_core`'s published order windows): see "A free moves no order" below.
//!
//! **A free moves no order** (the tick study's T8, 2026-11-30): the orders sit at their registry positions in
//! registration order, a key index over them (the `IndexMap` layout: an index of positions, each order keeping its
//! key), and a freed order leaves a HOLE at its position, so a free costs the same at one order held
//! as at ten thousand. The holes are closed together once they are as many as the orders held (and at least
//! `COMPACT_HOLES`): every order moves down over the holes before it, in order, so each free pays for a constant share
//! of one pass. Every read answers what the shifting registry answered: [`OrderRegistry::len`] counts the orders held,
//! and [`OrderRegistry::iter`], [`OrderRegistry::live`] and every walk yield them in registration order, holes skipped
//! (`crates/vike-execution/tests/integration/order_registry_no_shift_property_tests.rs` compares it with the shifting
//! one step by step). Only the position NUMBERS differ: a position is a handle, valid until the next free, and
//! [`OrderRegistry::span`] (one past the last position) bounds them where [`OrderRegistry::len`] did; a position whose
//! order was freed answers nothing ([`OrderRegistry::get_index`], [`OrderRegistry::write_stamp`]). A live engine frees
//! nothing, so its registry holds no hole and its span is its length.
//!
//! **The name index** (`NameIndex`) is BY KEY (decision 0317 as amended 2026-12-02, plan D's N3′ and N5″-5): an order is
//! filed under its [`OrderIdKey`], numbers only, read under the registry's session table ([`OrderRegistry::sessions`]),
//! and found by an ARRAY INDEX, never by a hash (`KeyIndex`): a few dense windows of numbers (one per run a generator
//! mints, a restored session's, the foreign ids'), a binary search over them, one index, and the slot's short chain of
//! the keys that share a number (a group's legs, a replacement's `R<n>`). Every read and write names an order by its
//! key: the request carries it (the core's mint built it with the text, a venue's answer comes with the key the gateway
//! reader parsed), so a registration parses and renders nothing. A text is parsed into its key where it comes in (an
//! operator's id, a reconcile report, a restore), never here.
//!
//! **A registry that frees its finished orders**, the history stepper's ([`OrderRegistry::free_finished`]), files no
//! key until it is asked by one: the stepper numbers every order and asks no key on a run (measured over the bar,
//! portfolio and tick benches, 2026-12-02: 5,184 registrations per 100k bars, zero asks by name), so a registration
//! there is found by its NUMBER (one order, one number: a held number is its order's re-registration) and files
//! nothing. The first ask by key, or the first registration with no number, files every order held under its key, and
//! from then on it registers as a live registry does.
//!
//! **The index cannot be bypassed**: the orders are private, the reads are the methods here that the `IndexMap` this
//! replaced lent through `Deref` (each named as it was: `get`, `get_index`, `get_index_of`, `contains_key`, `len`,
//! `is_empty`, `iter`, `keys`, `values`, indexing by key; no write), and every write is a method here that keeps the
//! indices in step: [`OrderRegistry::insert`] (a re-insert over an ended order's key makes it live again),
//! [`OrderRegistry::get_mut`], [`OrderRegistry::shift_remove`], [`OrderRegistry::clear`] and `collect` (the snapshot
//! rebuild, which files each restored order under its key). The walks yield each order's key, the one it was
//! registered under.
//!
//! The index is the ascending registry positions of every live order, plus the one order
//! [`OrderRegistry::get_mut`] lent out last whatever its caller wrote to it: a SUPERSET of the live set,
//! settled (an order that ended is dropped) at the next write, when the borrow is over. [`OrderRegistry::live`]
//! re-tests each status, so it yields exactly what `iter().filter(|(_, o)| o.status.is_live())` does, in
//! the same order, and every sum over it is bit-identical to the full walk's
//! (`crates/vike-execution/tests/integration/order_registry_live_index_property_tests.rs`).
//!
//! **Every write stamps its order** ([`OrderRegistry::write_stamp`]): a reader that keeps something built from an
//! order between two reads (the core's published order list, `crates/vike-core/src/snapshot/order_window.rs`) asks
//! whether the order was written since instead of comparing it. A stamp names the registry too (each construction and
//! clone draws its own), so a registry put in another's place never matches a stamp of the one it replaced. A
//! `get_mut` stamps at the lend, whether or not its caller writes: a stamp that moved means "maybe changed".
//!
//! **Every order also carries its HANDLE** ([`OrderHandle`], [`OrderRegistry::handle`]): the core's number for it
//! ([`crate::OrderCoreId`], when the core numbered it), its venue and its symbol copied from the request's typed
//! fields at registration, so the fold names the order to the core by number and reads no name. Each order
//! keeps the key it was registered under; the engine snapshot and its state hash read its text through the session
//! table, so they are what they were. [`OrderRegistry::position_of`] finds
//! an order by its number: one `Vec` index by the id's slot and one compare of the handle (the generation check).
//!
//! **Each record lives in its own box** (`Box<OrderRecord>`, what the reads by record hand out), and a flat row's
//! request in its own (below): a registration, the closing of the holes and the free itself move a pointer, never the
//! record (about 730 B). A freed order's box is kept, its finished record still in it, for the next registration
//! ([`OrderRegistry::boxed`], at most `SPARE_BOXES`), so neither costs an allocation (an order's venue and symbol are
//! typed, so they cost none either); the spare boxes are storage, not orders (no clone, snapshot or comparison sees
//! them). Closing the holes refiles each moved order in the id index, the number
//! index and the live index in place (`OrderRegistry::compact`; the key index, when filed, is refiled from the keys)
//! instead of rebuilding them from every record; a debug build rebuilds and compares.
//!
//! **A flat row** (plan D's N7, 2026-12-05): a history core's numbered order, registered by its number on a registry
//! that frees its finished orders and files no name ([`OrderRegistry::takes_flat`]), is kept FLAT instead of as a
//! record: the request in the box the core's drain wrote it in, and the status, filled quantity and running VWAP the
//! paper book's typed answers move ([`OrderRegistry::take_flat_book_step`], [`OrderRegistry::take_flat_book_fill`]:
//! the one transition table, [`vike_model::LifecycleStep::takes_from`], and the one running VWAP,
//! [`OrderRecord::running_fill`]). Its registration builds no record, reads its key off its request, and its free hands
//! the request box to the next
//! registration ([`OrderRegistry::insert_flat`]). The walks read a row and a record
//! alike, as [`OrderFigures`] ([`OrderRegistry::live`], [`OrderRegistry::figures_at`]). A read BY RECORD (`get`,
//! `get_index`, `iter`: a published list, a snapshot, an operator's ask) builds the record the row is ([`OrderRecord::new`]
//! of its request, the steps it took written in) and keeps it until the row's next write; a WRITE by record
//! ([`OrderRegistry::get_index_mut`]: a cancel, an expiry, a modify, a refusal, any answer the book writes as an event)
//! turns the row into that record for good, out of line. A live engine registers no flat row.
//! `crates/vike-execution/tests/integration/order_registry_flat_row_property_tests.rs` holds a flat registry against the
//! same registry holding records, step by step.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use vike_marketdata::Symbol;
use vike_model::orders::client_id::{OrderIdKey, OrderSessionsNew, OrderSessionsRender};
use vike_model::{OrderRecord, OrderRequest, OrderStatus, Venue};

use crate::OrderCoreId;

mod read;
mod write;

/// No position: an empty slot, the end of a chain.
const NO_POSITION: u32 = u32::MAX;

/// How far past a window's end a number may fall and still extend it (empty slots between), else it opens a window.
const WINDOW_GAP: u64 = 4096;

/// A run of numbers `[lo, lo + slots.len())` and, at each, the first registry position filed at that number.
#[derive(Clone)]
struct Window {
    lo: u64,
    slots: Vec<u32>,
}

/// **The key index of a registry that keeps its orders** (decision 0317 as amended 2026-12-02: no hash of the key): a few
/// dense WINDOWS of numbers, sorted by their first number, each slot the first position filed at that number, and each
/// position's key and the next position filed at the same number (a group's legs and a replacement's `R<n>` share a
/// number, so a chain is one to three long). A find is a binary search over the windows (a session's, a restored
/// one's, the foreign ids'), one index and a walk of the slot's chain comparing keys.
#[derive(Clone, Default)]
struct KeyIndex {
    windows: Vec<Window>,
    /// Per registry position, its key and the next position at its number ([`NO_POSITION`]: none); a hole's is stale
    /// and in no chain.
    keys: Vec<(OrderIdKey, u32)>,
    filed: usize,
}

impl KeyIndex {
    /// The window holding `number`, if any.
    fn window(&self, number: u64) -> Option<usize> {
        let w = self.windows.partition_point(|w| w.lo <= number).checked_sub(1)?;
        let window = &self.windows[w];
        (number - window.lo < window.slots.len() as u64).then_some(w)
    }

    /// The first position filed at `number`.
    fn head(&self, number: u64) -> u32 {
        self.window(number)
            .map_or(NO_POSITION, |w| self.windows[w].slots[(number - self.windows[w].lo) as usize])
    }

    /// The position filed under `key`.
    fn find(&self, key: OrderIdKey) -> Option<usize> {
        let mut at = self.head(key.number());
        while at != NO_POSITION {
            let (filed, next) = *self.keys.get(at as usize)?;
            if filed == key {
                return Some(at as usize);
            }
            at = next;
        }
        None
    }

    /// The slot of `number`, a window opened or grown for it.
    fn slot_mut(&mut self, number: u64) -> &mut u32 {
        let w = match self.window(number) {
            Some(w) => w,
            None => {
                let before = self.windows.partition_point(|w| w.lo <= number);
                let next_lo = self.windows.get(before).map_or(u64::MAX, |w| w.lo);
                let grows = before.checked_sub(1).filter(|&w| {
                    let end = self.windows[w].lo + self.windows[w].slots.len() as u64;
                    number - end <= WINDOW_GAP && number < next_lo
                });
                match grows {
                    Some(w) => {
                        let len = (number - self.windows[w].lo) as usize + 1;
                        let slots = &mut self.windows[w].slots;
                        // the usual growth is one slot: rustc 1.101 lowers `resize` to a libc `memset` call
                        if len == slots.len() + 1 {
                            slots.push(NO_POSITION);
                        } else {
                            slots.resize(len, NO_POSITION);
                        }
                        w
                    }
                    None => {
                        self.windows
                            .insert(before, Window { lo: number, slots: vec![NO_POSITION] });
                        before
                    }
                }
            }
        };
        let window = &mut self.windows[w];
        &mut window.slots[(number - window.lo) as usize]
    }

    /// File position `at` under `key` (not filed yet).
    fn file(&mut self, key: OrderIdKey, at: usize) {
        let next = std::mem::replace(self.slot_mut(key.number()), at as u32);
        if self.keys.len() <= at {
            self.keys.resize(at + 1, (key, NO_POSITION));
        }
        self.keys[at] = (key, next);
        self.filed += 1;
    }

    /// Take position `at` out of its chain.
    fn unfile(&mut self, at: usize) {
        let Some(&(key, next)) = self.keys.get(at) else { return };
        let number = key.number();
        let Some(w) = self.window(number) else { return };
        let i = (number - self.windows[w].lo) as usize;
        if self.windows[w].slots[i] == at as u32 {
            self.windows[w].slots[i] = next;
        } else {
            let mut p = self.windows[w].slots[i];
            while p != NO_POSITION {
                let link = self.keys[p as usize].1;
                if link == at as u32 {
                    self.keys[p as usize].1 = next;
                    break;
                }
                p = link;
            }
        }
        self.keys[at].1 = NO_POSITION;
        self.filed -= 1;
    }

    fn clear(&mut self) {
        self.windows.clear();
        self.keys.clear();
        self.filed = 0;
    }
}

/// The name index (the module doc): every order `entries` holds (never a hole's), filed under its key ([`KeyIndex`]).
#[derive(Clone)]
enum NameIndex {
    /// A registry that keeps its orders: filed from its first registration.
    Key(KeyIndex),
    /// A registry that frees its finished orders: filed from the first ask by key or the first registration with no
    /// number (until then its orders are found by their numbers). A `OnceLock`, as that first ask may be a shared one.
    Lazy(OnceLock<KeyIndex>),
}

/// What the fold tells the core about one registered order besides its record: its number and its interned names.
#[derive(Clone, Copy, Debug)]
pub struct OrderHandle {
    /// The core's number for the order, `None` until a core numbered it (an engine with no core, an order a reconcile
    /// pass adopted before the core bound it).
    pub order_core_id: Option<OrderCoreId>,
    /// `request.venue`.
    pub venue: Venue,
    /// `request.symbol`.
    pub symbol: Symbol,
}

impl OrderHandle {
    /// `request`'s handle under `id`. `names` is its `(venue, symbol)` as the caller already holds them (a debug build
    /// asserts they are the order's own).
    fn of(
        request: &OrderRequest,
        id: Option<OrderCoreId>,
        names: Option<(Venue, Symbol)>,
    ) -> OrderHandle {
        debug_assert!(
            names.is_none_or(|n| n == (request.venue, request.symbol)),
            "an order's kept names are not its own venue and symbol"
        );
        OrderHandle { order_core_id: id, venue: request.venue, symbol: request.symbol }
    }
}

/// **A history core's numbered order, FLAT** (the module doc's "A flat row"): the request in the box it was
/// written in, and the three figures its typed steps move.
struct FlatRow {
    request: Box<OrderRequest>,
    status: OrderStatus,
    filled_qty: f64,
    average_fill_price: f64,
    /// The registration's clock (`OrderRecord::created_ms`).
    created_ms: i64,
    /// The record a read by record built from the row (a cold read: the published list, a reconcile, an operator's
    /// ask), dropped at the row's next write, so it is never older than the row.
    record: OnceLock<Box<OrderRecord>>,
}

impl FlatRow {
    /// The record the row is: what [`OrderRecord::new`] of its request and the steps it took would have made. A flat
    /// row takes no step but `Submitted`, `Accepted` and its fills, none of which names a venue order id
    /// (`OrderRecord::take_book_step`), so it has none.
    fn record_of(&self, request: OrderRequest) -> OrderRecord {
        let mut record = OrderRecord::new(request);
        self.figures_into(&mut record);
        record
    }

    /// The row's figures written over `record`'s, as [`Self::record_of`] makes them: so a renewed freed box
    /// ([`renew_record`]) holding the row's request becomes, in place, the record the row is.
    fn figures_into(&self, record: &mut OrderRecord) {
        record.status = self.status;
        record.filled_qty = self.filled_qty;
        record.average_fill_price = self.average_fill_price;
        record.created_ms = Some(self.created_ms);
    }

    /// Drop the record a read built (the row is being written): a row no read asked holds none and is left as it is,
    /// with no call into the record's drop.
    #[inline]
    fn drop_record(&mut self) {
        if self.record.get().is_some() {
            self.record.take();
        }
    }
}

#[cfg(debug_assertions)]
thread_local! {
    /// How many orders this thread's registries registered flat ([`flat_rows_on_this_thread`]).
    static FLAT_ROWS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// **How many orders this thread's registries registered as FLAT rows** (debug builds only; the module doc's "A flat
/// row"): a test's proof that a history session took the flat path.
#[cfg(debug_assertions)]
pub fn flat_rows_on_this_thread() -> u64 {
    FLAT_ROWS.with(std::cell::Cell::get)
}

impl Clone for FlatRow {
    fn clone(&self) -> Self {
        FlatRow {
            request: self.request.clone(),
            status: self.status,
            filled_qty: self.filled_qty,
            average_fill_price: self.average_fill_price,
            created_ms: self.created_ms,
            // a cache of the row, not state
            record: OnceLock::new(),
        }
    }
}

/// **What the walks read of one order** (the module doc's "A flat row"): its request, status and fills, off its record
/// or a history core's flat row alike, building no record.
#[derive(Clone, Copy, Debug)]
pub struct OrderFigures<'a> {
    pub request: &'a OrderRequest,
    pub status: OrderStatus,
    pub filled_qty: f64,
    pub average_fill_price: f64,
    /// `OrderRecord::lifetime_unknown`; a flat row's lifetime is known (its registration saw the order).
    pub lifetime_unknown: bool,
}

/// One registry position's order: its record in its own box, or a history core's flat row.
#[derive(Clone)]
enum Row {
    /// The record in its own box (the module doc): an insert, the closing of the holes and a free move a pointer.
    Record(Box<OrderRecord>),
    Flat(FlatRow),
}

impl Row {
    #[inline]
    fn status(&self) -> OrderStatus {
        match self {
            Row::Record(order) => order.status,
            Row::Flat(flat) => flat.status,
        }
    }

    #[inline]
    fn figures(&self) -> OrderFigures<'_> {
        match self {
            Row::Record(order) => OrderFigures {
                request: &order.request,
                status: order.status,
                filled_qty: order.filled_qty,
                average_fill_price: order.average_fill_price,
                lifetime_unknown: order.lifetime_unknown,
            },
            Row::Flat(flat) => OrderFigures {
                request: &flat.request,
                status: flat.status,
                filled_qty: flat.filled_qty,
                average_fill_price: flat.average_fill_price,
                lifetime_unknown: false,
            },
        }
    }

    /// The order's record: a flat row's built at the first such read and kept until the row's next write.
    #[expect(
        clippy::borrowed_box,
        reason = "the reads hand out the `&Box` the `IndexMap` this replaced lent"
    )]
    fn record(&self) -> &Box<OrderRecord> {
        match self {
            Row::Record(order) => order,
            Row::Flat(flat) => {
                flat.record.get_or_init(|| Box::new(flat.record_of((*flat.request).clone())))
            }
        }
    }

    /// The row as a record in its box, and a flat row's request box, spare (its text the next registration's to
    /// overwrite).
    fn into_record(self) -> (Box<OrderRecord>, Option<Box<OrderRequest>>) {
        match self {
            Row::Record(order) => (order, None),
            Row::Flat(mut flat) => match flat.record.take() {
                Some(record) => (record, Some(flat.request)),
                None => {
                    let request = std::mem::take(&mut *flat.request);
                    (Box::new(flat.record_of(request)), Some(flat.request))
                }
            },
        }
    }
}

/// One registry position's order (the module doc).
#[derive(Clone)]
struct Entry {
    /// The key it was registered under: what the name index files it under and what the walks yield.
    key: OrderIdKey,
    order: Row,
    handle: OrderHandle,
    /// The value of `writes` at the order's last write ([`OrderRegistry::write_stamp`]).
    written: u64,
}

/// How many holes a registry holds at least before it closes them ([`OrderRegistry::compact`]), whatever it holds.
const COMPACT_HOLES: usize = 8;

/// The engine's orders and the index of its live ones (the module doc), under the session table their keys are read
/// under. Reads are the `IndexMap`'s, by key, on its [`OrderRegistryOrders`] (its `Deref`): every walk and write but a
/// key's text, NOT generic, so no crate that names an engine compiles them again (the registry's codegen stays where it
/// was before the table had a type, F0). `S` is the table: the engine's client's (`ExecutionClient::Sessions`), so a
/// hot render on it is a direct call; `dyn OrderSessionsRender` for a cold copy that crosses a thread
/// ([`OrderRegistry::into_face`]).
pub struct OrderRegistry<S: ?Sized> {
    /// Its orders, read with no table.
    orders: OrderRegistryOrders,
    /// The session table its keys are read under (decision 0317 as amended 2026-12-02): its own until its engine is
    /// handed the core's ([`Self::share_sessions`]), shared by a clone. A new one starts under
    /// [`OrderSessionsNew::new_order_sessions`] (the process's test table under `vike-order-sessions/test-support`).
    sessions: Arc<S>,
}

/// **An [`OrderRegistry`]'s orders, with no table**: what its `Deref` lends, the registry's every read and write by key,
/// by position and by number.
pub struct OrderRegistryOrders {
    /// Whether this registry frees its finished orders ([`Self::free_finished`]): `false` on every other, which frees
    /// nothing.
    frees_finished: bool,
    /// How many orders this registry has freed ([`Self::frees`]).
    frees: u64,
    /// Every order at its registry position, in registration order; `None`, a freed order's hole until the next
    /// [`Self::compact`].
    entries: Vec<Option<Entry>>,
    /// The name index (the module doc).
    index: NameIndex,
    /// How many holes `entries` holds.
    holes: usize,
    /// Ascending positions in `entries`: every live order's, and possibly `lent`'s.
    live: Vec<usize>,
    /// The position [`Self::get_mut`] lent out last, still in `live` until the next write settles it.
    lent: Option<usize>,
    /// How many writes this registry has taken.
    writes: u64,
    /// Which registry this is: drawn from `next_identity` at each construction and clone.
    identity: u64,
    /// Per [`OrderCoreId::slot`], the position + 1 of the order bound to that slot here (0: none). Checked against
    /// the entry's handle on every read, so a slot the core reused for another order never answers for this one.
    at_of: Vec<u32>,
    /// The boxes of the last orders freed (at most [`SPARE_BOXES`]), each still holding its finished record: the next
    /// registrations take them ([`Self::boxed`]), so a free and a registration cost no allocation. Not state.
    #[expect(
        clippy::vec_box,
        reason = "the boxes are what is kept: each one goes back into `entries` as it is"
    )]
    spare: Vec<Box<OrderRecord>>,
    /// The request boxes of the last flat rows freed (at most [`SPARE_BOXES`]): a flat registration hands one back for
    /// the box it takes ([`Self::insert_flat`]). Not state.
    #[expect(
        clippy::vec_box,
        reason = "the boxes are what is kept: each one goes back to a caller as it is"
    )]
    spare_requests: Vec<Box<OrderRequest>>,
}

impl<S: ?Sized> std::ops::Deref for OrderRegistry<S> {
    type Target = OrderRegistryOrders;

    #[inline]
    fn deref(&self) -> &OrderRegistryOrders {
        &self.orders
    }
}

impl<S: ?Sized> std::ops::DerefMut for OrderRegistry<S> {
    #[inline]
    fn deref_mut(&mut self) -> &mut OrderRegistryOrders {
        &mut self.orders
    }
}

/// How many freed boxes a registry keeps for the next registrations ([`OrderRegistry::spare`]).
const SPARE_BOXES: usize = 8;

/// `record`, a freed order's box, made in place what [`OrderRecord::new`] of the request it now holds makes: every
/// field but `request` back to `new`'s, the request not moved. Each field named, so one `OrderRecord` gains does not
/// compile until it is here.
fn renew_record(record: &mut OrderRecord) {
    let OrderRecord {
        request: _,
        status,
        venue_order_id,
        filled_qty,
        average_fill_price,
        created_ms,
        deferred_events,
        replaces,
        lifetime_unknown,
        combo_leg_fills,
    } = record;
    *status = OrderStatus::Initialized;
    *venue_order_id = None;
    *filled_qty = 0.0;
    *average_fill_price = 0.0;
    *created_ms = None;
    *deferred_events = Vec::new();
    *replaces = None;
    *lifetime_unknown = false;
    *combo_leg_fills = Vec::new();
}

/// Put `at` in or out of the ascending `live` positions. The last position comes out by `pop`: `Vec::remove` shifts
/// the tail behind it even when there is none (`Vec::insert` at the end already shifts nothing).
fn mark(live: &mut Vec<usize>, at: usize, is_live: bool) {
    match (live.binary_search(&at), is_live) {
        (Err(slot), true) => live.insert(slot, at),
        (Ok(slot), false) if slot + 1 == live.len() => {
            live.pop();
        }
        (Ok(slot), false) => {
            live.remove(slot);
        }
        _ => {}
    }
}

/// A registry identity no other construction or clone in this process has drawn.
fn next_identity() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl<S: OrderSessionsNew> Default for OrderRegistry<S> {
    fn default() -> Self {
        OrderRegistry { orders: OrderRegistryOrders::new(), sessions: S::new_order_sessions() }
    }
}

impl OrderRegistryOrders {
    /// No order yet.
    fn new() -> Self {
        OrderRegistryOrders {
            frees_finished: false,
            frees: 0,
            entries: Vec::new(),
            index: NameIndex::Key(KeyIndex::default()),
            holes: 0,
            live: Vec::new(),
            lent: None,
            writes: 0,
            identity: next_identity(),
            at_of: Vec::new(),
            spare: Vec::new(),
            spare_requests: Vec::new(),
        }
    }
}

impl<S: OrderSessionsRender> OrderRegistry<S> {
    /// This registry read under its table's render face alone: a copy that crosses to a thread which names no table
    /// type (a reconcile pass's [`crate::recon::ReconcileLocalState`]). The same keys, the same table.
    pub fn into_face(self) -> OrderRegistry<dyn OrderSessionsRender> {
        OrderRegistry { orders: self.orders, sessions: self.sessions }
    }
}

/// A copy with its own identity, of the same table: a key it answers stays one of the same table's.
impl<S: ?Sized> Clone for OrderRegistry<S> {
    fn clone(&self) -> Self {
        OrderRegistry { orders: self.orders.clone(), sessions: Arc::clone(&self.sessions) }
    }
}

/// A copy with its own identity: the two take writes apart from here, so no stamp of one may match the other's.
impl Clone for OrderRegistryOrders {
    fn clone(&self) -> Self {
        OrderRegistryOrders {
            frees_finished: self.frees_finished,
            frees: self.frees,
            entries: self.entries.clone(),
            index: self.index.clone(),
            holes: self.holes,
            live: self.live.clone(),
            lent: self.lent,
            writes: self.writes,
            identity: next_identity(),
            at_of: self.at_of.clone(),
            // spare boxes are this registry's storage, not its orders
            spare: Vec::new(),
            spare_requests: Vec::new(),
        }
    }
}

/// `IndexMap`'s indexing by key: the order keyed `key`, a panic when there is none, as `IndexMap`'s was (only tests
/// index a registry; production code asks [`OrderRegistryOrders::get`]).
impl std::ops::Index<&OrderIdKey> for OrderRegistryOrders {
    type Output = Box<OrderRecord>;

    fn index(&self, key: &OrderIdKey) -> &Box<OrderRecord> {
        // a key it does not hold is an empty slice's first element: the out-of-range panic
        self.get(key).as_slice()[0]
    }
}

/// A new key goes last and a repeated one keeps its first place with its last record (`IndexMap`'s `collect`), each
/// stamped by its position.
impl<S: OrderSessionsNew> FromIterator<(OrderIdKey, OrderRecord)> for OrderRegistry<S> {
    fn from_iter<I: IntoIterator<Item = (OrderIdKey, OrderRecord)>>(orders: I) -> Self {
        let mut registry = OrderRegistry::default();
        for (key, order) in orders {
            registry.insert_boxed_as(key, Box::new(order), None, None);
        }
        registry.writes = registry.entries.len() as u64;
        for (n, e) in registry.entries.iter_mut().flatten().enumerate() {
            e.written = n as u64 + 1;
        }
        registry
    }
}

/// The orders alone, in any order (`IndexMap`'s equality): the indices are derived from them. Two registries of two
/// tables match their orders by their ids' text, since a key means the same only under one table (tests compare so).
impl<S: OrderSessionsRender + ?Sized> PartialEq for OrderRegistry<S> {
    fn eq(&self, other: &Self) -> bool {
        if self.len() != other.len() {
            return false;
        }
        if Arc::ptr_eq(&self.sessions, &other.sessions) {
            return self.iter().all(|(key, order)| other.get(&key) == Some(order));
        }
        let theirs: std::collections::HashMap<_, _> =
            other.iter().map(|(key, order)| (other.sessions.render(key), order)).collect();
        self.iter().all(|(key, order)| theirs.get(&self.sessions.render(key)) == Some(&order))
    }
}

/// The orders alone, by their ids' text, printed as the `IndexMap` always was.
impl<S: OrderSessionsRender + ?Sized> std::fmt::Debug for OrderRegistry<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_map()
            .entries(self.iter().map(|(key, order)| (self.sessions.render(key), order)))
            .finish()
    }
}

#[cfg(test)]
mod tests;
