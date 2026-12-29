//! HOT: runs on every order and fill of a usual run (`CoreHot::orders`).
//! **The core's per-order facts, by number** ([`CoreOrders`]): what the core keeps about an order it lowered (the
//! mount that minted it, the engine row it routes back by, the engine it was sent to, the id its strategy holds for it
//! and the rebalance it is a child of), keyed by its [`OrderCoreId`] in one slab, with the ONE index from the order
//! client id's KEY to that number and the ONE index from a mount's strategy ids to it.
//!
//! The role is three files: this page (its contract, the facts and their container [`CoreOrders`], whose
//! per-order reads and writes stay here whole), `crates/vike-core/src/runtime/hot/order_facts.rs` (the two doors a
//! usual run pays: `number_lowered_key`, every order's number, and `fill_facts`, every fill's facts) and
//! `crates/vike-core/src/runtime/cold/order_facts.rs` (every other door: a text's or a key's number, a row's or a
//! mount's filing, the white-box tests' reads).
//!
//! **One string, one conversion.** The order client id is stored once, in [`OrderFacts::name`]; the name index is a
//! raw `hashbrown::HashTable` of `(key, number)` pairs (decision 0317 as amended 2026-12-12: the core asks no order by
//! its text), each order filed under its `OrderIdKey` in the core's one session table (the hash an entry is filed under
//! is kept with the facts, so taking it out or moving it hashes nothing again). A name becomes its key and its number
//! once where it enters the core (a mint, an explicit id past its check, a restore seed) and the per-order path reads
//! the facts by number from then on: no lookup by name, no string compare. A verb that carries a key asks by it
//! ([`CoreOrders::id_of_key`]); a text that comes in is keyed by its HOST before the core sees it: the core holds the
//! session table's render face alone, so no read of a text into a key compiles here (decision 0317 as amended
//! 2026-12-29; a test asks by the text through the test table, `CoreOrders::id_of` or `CoreThread::key_lookup`). The keyed `RandomState` (SipHash) is the index's hasher, as every
//! map this replaced had.
//!
//! **A strategy names its order by its id, never by text** (decision 0313): [`OrderFacts::strategy_id`] is the
//! `vike_model::OrderStrategyId` its placing verb returned, and the id index ([`CoreOrders::id_order`]) finds the order
//! a modify or a cancel names by `(mount, id)`: per mount, a window over the ids it minted last, indexed by the id
//! itself ([`MountIds`]: a mount's ids rise and its orders mostly end soon), and a table by number for the few
//! outside it, so the order path hashes nothing. An order is filed there at its mint and taken out at its
//! terminal ([`CoreOrders::retire_id`]), so a modify of an ended order names nothing, as the simulator answers it; its
//! facts keep the id, so a late fill or event is still stamped with it, one load, no lookup.
//!
//! **An order is its engine's name** (decision 0207's amendment of 2026-11-28): the same order client id on two
//! engines (two accounts) is two orders under two numbers. An entry is hashed by its key and filed under its engine
//! ([`OrderFacts::engine`]); a reader that knows the engine asks by the pair ([`CoreOrders::id_on_key`]), and the key
//! alone names an order only while one engine holds it ([`CoreOrders::id_of_key`]).
//!
//! **The name index is built at its first question by key** ([`CoreOrders::id_of_key`] and everything that asks through
//! it: a venue's report, an operator's verb by name, an explicit id, a restore seed). Until then every name the core
//! holds is a mint of its own generator, unique by construction, so a mint ([`CoreOrders::insert_minted`]) files and
//! hashes nothing and its release removes nothing: a core that never asks by name (a backtest's) pays no index at all.
//! Once built, the index is kept, and a mint is interned as before, so "one name, one number" answers exactly as
//! it did: a refold re-mints the ids its restore already numbered, and that lookup is what makes the re-minted order
//! the restored one.
//!
//! **Lifetimes are the maps' it replaced.** EVERY order a lowering sends is numbered (`CoreThread::number_lowered`,
//! plan D's N4′: the stores that link or track orders keep them by number), and an order that came in another way (an
//! adopted or restored one) where a store first needs it. Its facts are freed at the point that
//! clears its LAST role ([`CoreOrders::release`]: no mount, no engine row, not filed under an id): the terminal prune
//! past its linger, an unmount. An id kept anywhere after that answers "absent" (the slab's generation check), exactly
//! as a missed lookup by name did.
//!
//! **A history core's plain order keeps its KEY, not its text** (decision 0270's amendment of 2026-12-08): its mint
//! draws no text, so its facts hold an EMPTY name and its key ([`CoreOrders::insert_minted_key`]), and every reader
//! that asks for its name gets the text rendered from the key by the core's one session table ([`CoreOrders::name`]),
//! the same bytes its mint would have drawn. **So does every order a LIVE core mints** under a v2 session (a plain
//! order, a combo, every leg of a group, a denial's re-mint: `CoreThread::mint_order_client_id`'s doc): the live core
//! mints no text, and a text mint (a v1 session's, a history core's other orders) is filed by the key its mint built
//! with it, never parsed again ([`CoreOrders::insert_minted`]). A text that comes in (an explicit id, a restore, a
//! refusal id) keeps its text.
//!
//! **Every order's KEY is filed where it is numbered** (decision 0317: a text becomes a number once, where it enters):
//! each birth of an order's facts files the key beside them ([`CoreOrders::intern_key`], [`CoreOrders::insert_minted`],
//! [`CoreOrders::insert_minted_key`], [`CoreOrders::insert_minted_refusal`]): a mint's, the key its mint built; an
//! explicit id's, the key its door keyed; a restored or seeded order's, its text parsed once there; a store's own key
//! where one numbers an order it holds by key. So a reader by number (`CoreThread::key_of_leg`) reads the key and
//! never parses the name its facts render.
//!
//! **Slot order decides nothing.** Iterating the facts is [`CoreOrders::keys_where`]'s alone, which returns the
//! matching keys SORTED by their text (debug builds walk the slab backwards, `vike_execution::OrderSlab::each`), and
//! [`CoreOrders::mount_ids`] and [`CoreOrders::retain_ids`], whose callers sort or do not depend on the order.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{BuildHasher, BuildHasherDefault, RandomState};
use std::sync::Arc;

use hashbrown::HashTable;
use vike_execution::{OrderCoreId, OrderSlab};
use vike_marketdata::WordHash;
use vike_model::orders::client_id::{OrderIdKey, OrderSessionsRender};
use vike_model::{OrderClientId, OrderStrategyId};

use super::core_thread::RARE_FILED_REBALANCE;

/// How many of a mount's latest ids its window spans ([`MountIds`]): an order still working after this many later
/// ids moves to the table beside the window. A power of two: an id's slot is its low bits.
const ID_WINDOW: usize = 1024;

/// **One mount's ids, to its orders** (the id index, decision 0313). A mount mints its ids rising and most of its
/// orders end soon after, so the ids it minted last sit in a WINDOW `[base, end)` of at most [`ID_WINDOW`] ids, each
/// in the ring slot its low bits name: a filing writes a slot, a retirement clears it and moves `base` past the
/// cleared front. The few outside it (a restored id below it, an order that outlived [`ID_WINDOW`] later ids) sit in
/// a table by number. No hash, no shift and no allocation on the order path while ids rise and orders end.
///
/// Invariant: every slot outside `[base, end)` is empty, so a slot inside it holds only its own id's order.
#[derive(Default)]
struct MountIds {
    /// The lowest id the window may hold.
    base: u64,
    /// One past the highest id the window holds; `base == end`: the window is empty.
    end: u64,
    /// [`ID_WINDOW`] slots, allocated at the mount's first filing.
    slots: Box<[Option<OrderCoreId>]>,
    /// The filed ids outside the window.
    far: HashMap<u64, OrderCoreId, BuildHasherDefault<WordHash>>,
    /// How many ids are filed (window and table).
    len: usize,
}

impl MountIds {
    #[inline]
    fn slot(id: u64) -> usize {
        (id as usize) & (ID_WINDOW - 1)
    }

    /// The order `id` names.
    #[inline]
    fn get(&self, id: u64) -> Option<OrderCoreId> {
        if id >= self.base && id < self.end {
            self.slots[Self::slot(id)]
        } else if self.far.is_empty() {
            None
        } else {
            self.far.get(&id).copied()
        }
    }

    /// File `order` under `id`: the order filed there before, if any.
    #[inline]
    fn insert(&mut self, id: u64, order: OrderCoreId) -> Option<OrderCoreId> {
        if !self.far.is_empty()
            && let Some(held) = self.far.get_mut(&id)
        {
            return Some(std::mem::replace(held, order));
        }
        if self.base == self.end {
            // the window is empty: it starts at `id`
            if self.slots.is_empty() {
                self.slots = vec![None; ID_WINDOW].into_boxed_slice();
            }
            (self.base, self.end) = (id, id);
        }
        if id < self.base {
            // below the window: a restored id
            self.far.insert(id, order);
            self.len += 1;
            return None;
        }
        if id >= self.base + ID_WINDOW as u64 {
            self.advance_base(id + 1 - ID_WINDOW as u64);
        }
        let old = self.slots[Self::slot(id)].replace(order);
        self.end = self.end.max(id + 1);
        if old.is_none() {
            self.len += 1;
        }
        old
    }

    /// Move the window's base up to `base`: the ids it passes that are still filed move to the table.
    #[cold]
    #[inline(never)]
    fn advance_base(&mut self, base: u64) {
        for id in self.base..base.min(self.end) {
            if let Some(order) = self.slots[Self::slot(id)].take() {
                self.far.insert(id, order);
            }
        }
        self.base = base;
        self.end = self.end.max(base);
        self.trim_front();
    }

    /// Move `base` past the cleared front of the window.
    #[inline]
    fn trim_front(&mut self) {
        while self.base < self.end && self.slots[Self::slot(self.base)].is_none() {
            self.base += 1;
        }
    }

    /// Take `id` out, when it names `order`.
    #[inline]
    fn remove(&mut self, id: u64, order: OrderCoreId) {
        if id >= self.base && id < self.end {
            let slot = &mut self.slots[Self::slot(id)];
            if *slot == Some(order) {
                *slot = None;
                self.len -= 1;
                self.trim_front();
            }
        } else if !self.far.is_empty() {
            self.remove_far(id, order);
        }
    }

    /// [`Self::remove`] of an id off the window (a restored id, an order that outlived it): out of line, so the hash
    /// probe's registers are not saved and restored on every retirement in the window (`CoreOrders::retire_id` paid +4
    /// instructions an order for them, callgrind of `core_stepper` 2026-12-13).
    #[cold]
    #[inline(never)]
    fn remove_far(&mut self, id: u64, order: OrderCoreId) {
        if self.far.get(&id) == Some(&order) {
            self.far.remove(&id);
            self.len -= 1;
        }
    }

    /// Every filed id and its order, in no order.
    fn iter(&self) -> impl Iterator<Item = (u64, OrderCoreId)> + '_ {
        let window = (self.base..self.end).filter_map(|id| Some((id, self.slots[Self::slot(id)]?)));
        window.chain(self.far.iter().map(|(&id, &o)| (id, o)))
    }
}

/// What the core keeps about one order (the module doc).
#[derive(Debug)]
pub(crate) struct OrderFacts {
    /// The order client id: the core's one copy, for its readers by number (a note, a published row). EMPTY for an
    /// order filed by its key alone (a history core's plain order, a live core's every mint): its key renders it
    /// ([`CoreOrders::name`]).
    name: OrderClientId,
    /// The mount that minted it (what `order_client_id_mount` held).
    pub(crate) mount: Option<usize>,
    /// The engine row its lifecycle routes back by (what `order_client_id_venue` held): `Some` exactly when
    /// `CoreThread::order_client_id_row_needed` said so.
    pub(crate) row: Option<usize>,
    /// The engine it was submitted or held on, always set by the lowering that numbered it, and the engine its name is
    /// filed under: one order client id on two engines (two accounts, decision 0207's point 5) is two orders, so a
    /// question by key on an engine finds that engine's ([`CoreOrders::id_on_key`]). `None` (a seed by name alone, a
    /// refusal id) answers a question on any engine, and the first engine that numbers the name takes it.
    pub(crate) engine: Option<usize>,
    /// The id its mount's strategy holds for it (decision 0313): what its placing verb returned, or the id its
    /// ownership line restored. Kept past its terminal, so a late event or fill is still stamped with it; `None` for
    /// an order no placing verb of a strategy made (an inherent verb's, an operator's).
    pub(crate) strategy_id: Option<OrderStrategyId>,
    /// The id of the rebalance it is a child of (`vike_model::RebalanceRequest::id`), stamped on its events and fills
    /// beside [`Self::strategy_id`]; `None` for every other order. Private: [`CoreOrders::file_rebalance`] is the one
    /// code that writes an id here, and it tells the core's word (`RARE_FILED_REBALANCE`) in the same statement, so the
    /// word is never clear while an order carries one. Read by [`Self::rebalance`].
    rebalance: Option<OrderStrategyId>,
    /// The mount it is filed under in the id index ([`CoreOrders::id_order`]), with [`Self::strategy_id`]: from its
    /// mint to its terminal ([`CoreOrders::retire_id`]). `None` while not filed.
    filed: Option<usize>,
    /// The hash its name index entry was filed under: taken once, where the entry is filed, and read again to take it
    /// out or move it, never computed again. `0` for a mint while the name index is not built: the build writes it (a
    /// `Cell`, as the build runs behind a `&self` question).
    name_hash: Cell<u64>,
}

impl OrderFacts {
    fn new(name: OrderClientId, name_hash: u64, engine: Option<usize>) -> OrderFacts {
        OrderFacts {
            name,
            mount: None,
            row: None,
            engine,
            strategy_id: None,
            rebalance: None,
            filed: None,
            name_hash: Cell::new(name_hash),
        }
    }

    /// No role keeps it: [`CoreOrders::release`] may free it.
    fn unreferenced(&self) -> bool {
        self.mount.is_none() && self.row.is_none() && self.filed.is_none()
    }

    /// The id of the rebalance it is a child of (the field's doc).
    ///
    /// How often: once per modify of a mount's order, and in a debug build's check of the word; never per fill or event
    /// (those read [`CoreOrders::strategy_ids`], past the word's test).
    pub(crate) fn rebalance(&self) -> Option<OrderStrategyId> {
        self.rebalance
    }
}

/// **What the fill lane reads off a delivered fill's order** (`CoreThread::fill_facts`), copied out of its facts in ONE
/// read by its number: the mount that minted it, the engine it sits on (its row, else the engine its lowering sent it
/// to) and the id its strategy holds for it. Each was written at its birth and is moved only by a writer of its facts
/// (a remap of its row, a re-filing of its id, the prune), so the one read answers what the reads it replaced did. NOT
/// here: its rebalance's id, which only a core that filed a rebalance child reads (`RARE_ORDER_KINDS`,
/// [`CoreOrders::strategy_ids`]).
/// What a fill reads that can move between an order's birth and its fill is not here and is read per fill: its mount's
/// route (`account_change.rs`'s `add_engine_hot` re-binds a mount to a new engine), its series' id (none until the
/// series' first bar, `series.rs`'s `resolve_unfiled_mount_series`), its bar length (a trade-count slot's, every count
/// bar: `strategy_drive.rs`'s `set_count_width`) and whether an engine keeps its venue (an engine joins late).
#[derive(Clone, Copy, Default)]
pub(crate) struct FillFacts {
    pub(crate) mount: Option<usize>,
    pub(crate) engine: Option<usize>,
    pub(crate) strategy_id: Option<OrderStrategyId>,
}

/// The slab of [`OrderFacts`], its name index and its id index (the module doc).
#[derive(Default)]
pub(crate) struct CoreOrders {
    slab: OrderSlab<OrderFacts>,
    /// The name index, each order under its KEY, built at the first question ([`Self::index`]); until then a mint files
    /// nothing here. A `RefCell`, as that first question may be a `&self` one.
    names: RefCell<HashTable<(OrderIdKey, OrderCoreId)>>,
    /// Whether [`Self::names`] holds every numbered order (built once, kept from then on).
    indexed: Cell<bool>,
    /// The id index: every order a mount's strategy can still address, by mount and strategy id ([`MountIds`]).
    ids: Vec<MountIds>,
    hasher: RandomState,
    /// Each order's KEY (decision 0317 as amended 2026-12-02) by its slot, with the number it was filed for: filed at
    /// the birth of its facts (the module doc), so every reader by number reads it and no name is parsed again: what a
    /// live core's registration files the order under and a later lowering of it (a held leg's release) hands its
    /// engine, and what an order minted with no text is named from ([`Self::insert_minted_key`]). Beside the facts, not
    /// in them, so the facts, moved at every mint and free, stay as small as before. A freed slot's key answers no
    /// number once its facts are gone ([`Self::key`]), and the slot's next birth files over it.
    keys: Vec<Option<(OrderCoreId, OrderIdKey)>>,
    /// The core's one session table ([`Self::new`]) by its render face (decision 0317's amendment of 2026-12-28): what
    /// renders the name of an order that has no text ([`Self::text`]), out of line. `None` in a `Default` one, which
    /// renders none (a unit test's: [`Self::new`] lends one). Boxed, a thin pointer: this struct is `CoreHot`'s, whose
    /// size fence (`runtime/core_thread.rs`) holds main's layout, and a render here is cold.
    sessions: Option<Box<Arc<dyn OrderSessionsRender>>>,
}

impl CoreOrders {
    /// The facts of the orders of the core whose one session table is `sessions` (the table every engine's registry
    /// keys its orders under), held by its render face.
    pub(crate) fn new(sessions: Arc<dyn OrderSessionsRender>) -> CoreOrders {
        CoreOrders { sessions: Some(Box::new(sessions)), ..CoreOrders::default() }
    }

    /// A unit test's door by name ([`Self::id_of`], [`Self::intern`]) reads its text through the process's test table,
    /// the table every unit test's core keys under: the core keys every name where it enters, so it holds no read face.
    /// A test whose facts hold ANOTHER table fails here, rather than read its names in a table its keys are not of.
    #[cfg(test)]
    fn reader(&self) -> Arc<dyn vike_model::orders::client_id::OrderSessionsRead> {
        let table = vike_order_sessions::test_support::table();
        let held = self.sessions.as_deref().map(|s| Arc::as_ptr(s).cast::<()>());
        assert!(
            held.is_none_or(|held| std::ptr::eq(held, Arc::as_ptr(&table).cast::<()>())),
            "these facts hold a table that is not the process's test table: a test's name door reads the test table"
        );
        table
    }

    /// The number of THE order named `name`, whatever engine holds it: `None` when the core numbered none, and when it
    /// numbered several (one id on two engines, which a reader that knows its engine asks by [`Self::id_on`]). The text
    /// is LOOKED UP in the core's table, never parsed into it ([`Self::key_of_text`]); nothing on a core holding no
    /// order (whose index is not built by the question). A test's: the core asks by key ([`Self::id_of_key`]).
    #[cfg(test)]
    pub(crate) fn id_of(&self, name: &OrderClientId) -> Option<OrderCoreId> {
        self.id_of_key(self.key_of_text(name)?)
    }

    /// The number of THE order keyed `key`, whatever engine holds it (`None` when the core numbered none, and when it
    /// numbered several), asked by the key a verb carries: one hash.
    pub(crate) fn id_of_key(&self, key: OrderIdKey) -> Option<OrderCoreId> {
        if self.slab.is_empty() {
            return None;
        }
        self.find(None, key, self.key_hash(key))
    }

    /// A test's [`Self::id_on_key`] of the order named `name`.
    #[cfg(test)]
    pub(crate) fn id_on(&self, engine: usize, name: &OrderClientId) -> Option<OrderCoreId> {
        self.id_on_key(engine, self.key_of_text(name)?)
    }

    /// The number of engine `engine`'s order keyed `key` (or of one filed under no engine yet: [`OrderFacts::engine`]).
    pub(crate) fn id_on_key(&self, engine: usize, key: OrderIdKey) -> Option<OrderCoreId> {
        if self.slab.is_empty() {
            return None;
        }
        self.find(Some(engine), key, self.key_hash(key))
    }

    /// The key of `name` when an order the core holds may carry it: the table's key of a text it holds, `None` for a
    /// text the table never held (no order carries it). The first question builds the index, which keys every held
    /// order's text in the table, so a held order's text is always found. Nothing on a core holding no order.
    #[cfg(test)]
    fn key_of_text(&self, name: &OrderClientId) -> Option<OrderIdKey> {
        if self.slab.is_empty() {
            return None;
        }
        drop(self.index());
        self.reader().lookup(name.as_str())
    }

    /// The hash `key` is filed under in the name index: of the WHOLE key, so orders that share a number and a session
    /// row (the legs of one list, a modify's replacements) sit under hashes of their own and a question probes its own
    /// order, not every leg (F0 of 2026-12-27: `sampled-core 100000 group` walked about 1.5 legs a find). The suffix
    /// rides in the number's top 24 bits, so the hasher reads 12 bytes as before; two keys that meet there only share
    /// a hash, which the key compare settles.
    ///
    /// How often: once per question by key, per order interned or renamed, and per order the index's build files.
    #[inline]
    fn key_hash(&self, key: OrderIdKey) -> u64 {
        let s = key.suffix();
        let suffix =
            u64::from(s.intent) | (u64::from(s.role) << 8) | (u64::from(s.generation) << 16);
        self.hasher.hash_one((key.number() ^ (suffix << 40), key.session()))
    }

    /// [`Self::id_of_key`] (`engine` `None`) and [`Self::id_on_key`] under `key`'s hash, taken by the caller. The index
    /// is hashed by the key alone, so the orders of one id on several engines sit under one hash.
    ///
    /// The walk is `HashTable::find`'s probe, compiled here, its closure answering `true` where the walk ends (on
    /// `engine` the order filed there, with none the second order named), so the live orders named are met in
    /// `iter_hash`'s order. `iter_hash` steps through hashbrown's own `RawIterHashIndices::next`, which no attribute
    /// keeps in line here: a build left it out (F0 of 2026-12-27, `sampled-core 100000 group` +260 instructions a
    /// placed order, `arms` +56).
    ///
    /// How often: once per order a core whose name index is built mints or interns ([`Self::intern_key`]), and once per
    /// question by key ([`Self::id_of_key`], [`Self::id_on_key`]); never on a core that asked nothing by key.
    fn find(&self, engine: Option<usize>, key: OrderIdKey, hash: u64) -> Option<OrderCoreId> {
        let slab = &self.slab;
        let index = self.index();
        // the first live order named (with no `engine`) and the first filed under no engine (on one)
        let (mut first, mut unfiled) = (None, None);
        let end = index.find(hash, |&(filed, id)| {
            filed == key
                && slab.get(id).is_some_and(|f| match (engine, f.engine) {
                    (None, _) => first.replace(id).is_some(),
                    (Some(e), Some(on)) => on == e,
                    (Some(_), None) => {
                        unfiled = unfiled.or(Some(id));
                        false
                    }
                })
        });
        match engine {
            // a second order named ended the walk: the key names several
            None => first.filter(|_| end.is_none()),
            Some(_) => end.map(|&(_, id)| id).or(unfiled),
        }
    }

    /// The name index, built at its first question.
    #[inline]
    fn index(&self) -> std::cell::Ref<'_, HashTable<(OrderIdKey, OrderCoreId)>> {
        if !self.indexed.get() {
            self.build_index();
        }
        self.names.borrow()
    }

    /// File every numbered order under its key, the one filed beside it where it was numbered (the module doc), so
    /// nothing is parsed. The first question. Cold, once.
    #[cold]
    #[inline(never)]
    fn build_index(&self) {
        let slab = &self.slab;
        let mut names = self.names.borrow_mut();
        names.clear();
        for (id, f) in slab.each() {
            let key = self.key(id);
            debug_assert!(key.is_some(), "an order numbered with no key filed: {id:?}");
            // never reached (every birth files its key); a release build leaves such an order out of the index
            let Some(key) = key else { continue };
            let hash = self.key_hash(key);
            f.name_hash.set(hash);
            names.insert_unique(hash, (key, id), |&(_, i)| name_hash_of(slab, i));
        }
        self.indexed.set(true);
    }

    /// The number of `name` on `engine` (`None`: on no engine in particular), minted when the core has none for it yet
    /// (one order, one number: a known order keeps its number, which is what makes every former lookup by name meet
    /// the same facts). An order filed under no engine is taken by the first `engine` that interns it. The name is
    /// keyed once (THE parse, where it enters), and the key hashed once, for the lookup and the filing. The unit tests'
    /// door: the core keys a name itself (`CoreThread::intern_order`) and interns it by [`Self::intern_key`].
    #[cfg(test)]
    pub(crate) fn intern(&mut self, engine: Option<usize>, name: &OrderClientId) -> OrderCoreId {
        let key = self.reader().parse(name.as_str());
        self.intern_key(engine, key, name)
    }

    /// `Self::intern` of the order keyed `key`, `name` its text (EMPTY for an order filed by its key alone, whose name
    /// its key renders).
    pub(crate) fn intern_key(
        &mut self,
        engine: Option<usize>,
        key: OrderIdKey,
        name: &OrderClientId,
    ) -> OrderCoreId {
        let hash = self.key_hash(key);
        if let Some(id) = self.find(engine, key, hash) {
            if let Some(f) = self.slab.get_mut(id)
                && f.engine.is_none()
            {
                f.engine = engine;
            }
            return id;
        }
        let id = self.slab.insert(OrderFacts::new(name.clone(), hash, engine));
        let CoreOrders { slab, names, .. } = self;
        names.get_mut().insert_unique(hash, (key, id), |&(_, i)| name_hash_of(slab, i));
        self.set_key(id, key);
        id
    }

    /// The number of a REFUSAL id the core just minted (`CoreThread::mint_refusal_id`, a name no engine holds),
    /// `key` its key, filed under no engine: [`Self::insert_minted`]'s rule, so a core that never asks by name files
    /// and hashes nothing for it, and one whose index is built interns it by its key.
    pub(crate) fn insert_minted_refusal(
        &mut self,
        name: &OrderClientId,
        key: OrderIdKey,
    ) -> OrderCoreId {
        if !self.indexed.get() {
            #[cfg(debug_assertions)]
            self.debug_check_minted_is_new(name);
            let id = self.slab.insert(OrderFacts::new(name.clone(), 0, None));
            self.set_key(id, key);
            return id;
        }
        self.intern_key(None, key, name)
    }

    /// The number of a name the core's generator just minted (the module doc), `key` the key its mint built from the
    /// same words. While the index is not built every name the core holds is a mint of that generator, unique by
    /// construction, so nothing is asked or filed; a debug build checks the name is new
    /// ([`Self::debug_check_minted_is_new`]). Once a name came in another way (each such way asks by name, which builds
    /// the index), a mint is interned by its key ([`Self::intern_key`], no parse): the same answers as before the index
    /// was lazy, the refold's re-mint of a restored order included.
    ///
    /// `#[cold] #[inline(never)]` (R5 of `crates/vike-core/CLAUDE.md`): never imported by ThinLTO, so whether `name` is CAPTURED
    /// is rustc's own word here, never what this codegen unit's inlining of `OrderClientId::clone` let LLVM infer.
    /// Inferred uncaptured, `CoreThread::number_lowered`'s `&name` stopped escaping, and `lower_submit_as` kept the
    /// name's fields in registers across every exit of a PLAIN submit that never reaches this text mint (F0
    /// 2026-12-27: `core 1000000` +570k, +12 instructions a submit).
    ///
    /// How often: once per order minted WITH text (a held release, a linked or emulated order, a combo's leg, a refold's
    /// re-mint); never per plain order, which mints none.
    #[cold]
    #[inline(never)]
    pub(crate) fn insert_minted(
        &mut self,
        engine: usize,
        name: &OrderClientId,
        key: OrderIdKey,
    ) -> OrderCoreId {
        if !self.indexed.get() {
            #[cfg(debug_assertions)]
            self.debug_check_minted_is_new(name);
            let id = self.slab.insert(OrderFacts::new(name.clone(), 0, Some(engine)));
            self.set_key(id, key);
            return id;
        }
        debug_assert!(
            self.sessions.as_ref().is_none_or(|s| s.render(key) == *name),
            "a mint's key is its text's"
        );
        self.intern_key(Some(engine), key, name)
    }

    /// The number of a plain order a history core's generator just minted with NO text, by its `key` (decision 0270's
    /// amendment of 2026-12-08): [`Self::insert_minted`]'s rule, the key filed beside the facts ([`Self::set_key`]) and
    /// its name rendered from it where it is read ([`Self::name`]). Once the index is built (a question came), it is
    /// interned by its key, as a text mint is by its text's.
    ///
    /// The facts its lowering writes next go in with the ONE insert: the engine and its row when `row`
    /// (`CoreThread::order_client_id_row_needed`), not by further finds of the order (F0 2026-12-15, with
    /// [`Self::own_and_file`]: core full -1.09 instr/bar, xv-core -10.19/step).
    pub(crate) fn insert_minted_key(
        &mut self,
        engine: usize,
        key: OrderIdKey,
        row: bool,
    ) -> OrderCoreId {
        let id = if self.indexed.get() {
            let id = self.intern_key(Some(engine), key, &OrderClientId::default());
            if let Some(f) = self.slab.get_mut(id) {
                f.engine = Some(engine);
                if row {
                    f.row = Some(engine);
                }
            }
            id
        } else {
            #[cfg(debug_assertions)]
            if let Some(sessions) = &self.sessions {
                self.debug_check_minted_is_new(&sessions.render(key));
            }
            let mut facts = OrderFacts::new(OrderClientId::default(), 0, Some(engine));
            facts.row = row.then_some(engine);
            self.slab.insert(facts)
        };
        self.set_key(id, key);
        id
    }

    /// `id`'s name, `f` its facts: its text, or, for an order minted with none, the text its key renders.
    #[inline]
    fn text<'a>(&'a self, id: OrderCoreId, f: &'a OrderFacts) -> Cow<'a, OrderClientId> {
        if !f.name.is_empty() {
            return Cow::Borrowed(&f.name);
        }
        self.rendered(id).map_or(Cow::Borrowed(&f.name), Cow::Owned)
    }

    /// The text `id`'s filed key renders ([`Self::text`]): `None` for an order with no key (an empty name it was given).
    #[cold]
    #[inline(never)]
    fn rendered(&self, id: OrderCoreId) -> Option<OrderClientId> {
        Some(self.sessions.as_ref()?.render(self.key(id)?))
    }

    /// **The guard of the unbuilt index**: a mint the core already holds under that name means a name came in
    /// without asking by name (a path that wrote a name past [`Self::intern`] and [`Self::id_of_key`]), and the mint would
    /// take a second number for it. A walk of the facts, so a core holding more than a scenario test does skips it, as
    /// `CoreThread::debug_check_order_ids` does.
    #[cfg(debug_assertions)]
    fn debug_check_minted_is_new(&self, name: &OrderClientId) {
        const CHECKED_UP_TO: usize = 512;
        if self.slab.len() > CHECKED_UP_TO {
            return;
        }
        assert!(
            self.slab.each().all(|(id, f)| *self.text(id, f) != *name),
            "a mint the core already holds while its name index is unbuilt: {name} came in without a question by name"
        );
    }

    /// The facts of `id`, `None` once freed (a stale id).
    #[inline]
    pub(crate) fn get(&self, id: OrderCoreId) -> Option<&OrderFacts> {
        self.slab.get(id)
    }

    /// [`Self::get`], mutably. The name is not to be written through it ([`Self::rename`] keeps the index).
    #[inline]
    pub(crate) fn get_mut(&mut self, id: OrderCoreId) -> Option<&mut OrderFacts> {
        self.slab.get_mut(id)
    }

    /// The key filed for `id` at its birth ([`Self::set_key`]): `None` for a number freed since ([`Self::release`]:
    /// its key goes with its facts, asked here rather than cleared there, off the release every order takes).
    pub(crate) fn key(&self, id: OrderCoreId) -> Option<OrderIdKey> {
        match self.keys.get(id.index()) {
            Some(Some((filed, key))) if *filed == id && self.slab.get(id).is_some() => Some(*key),
            _ => None,
        }
    }

    /// File `key` as the key of `id`: at its birth (the module doc), and at a rename.
    fn set_key(&mut self, id: OrderCoreId, key: OrderIdKey) {
        let slot = id.index();
        if self.keys.len() <= slot {
            self.keys.resize(slot + 1, None);
        }
        self.keys[slot] = Some((id, key));
    }

    /// The facts of THE order keyed `key` ([`Self::id_of_key`]: `None` when several engines hold one), a cold reader's
    /// one hash.
    pub(crate) fn of_key(&self, key: OrderIdKey) -> Option<&OrderFacts> {
        self.id_of_key(key).and_then(|id| self.slab.get(id))
    }

    /// The mount that minted `id`.
    #[inline]
    pub(crate) fn mount(&self, id: OrderCoreId) -> Option<usize> {
        self.slab.get(id).and_then(|f| f.mount)
    }

    /// The order client id `id` names: its text, borrowed, or for a history core's plain order (minted with none) the
    /// text its key renders, so a reader that asks pays the render ([`Self::insert_minted_key`]). `None`: a stale id.
    #[inline]
    pub(crate) fn name(&self, id: OrderCoreId) -> Option<Cow<'_, OrderClientId>> {
        self.slab.get(id).map(|f| self.text(id, f))
    }

    /// Give `id` the id keyed `key` (a denial streak's re-mint): the same order, the same number, its index moved to the
    /// new key, which is filed beside its facts ([`Self::set_key`]) and renders its name from then on: no text is kept
    /// and none is parsed.
    pub(crate) fn rename(&mut self, id: OrderCoreId, key: OrderIdKey) {
        let Some(old) = self.slab.get(id).map(|f| f.name_hash.get()) else { return };
        if self.indexed.get() {
            let hash = self.key_hash(key);
            let CoreOrders { slab, names, .. } = self;
            let names = names.get_mut();
            if let Ok(entry) = names.find_entry(old, |&(_, i)| i == id) {
                entry.remove();
            }
            if let Some(f) = slab.get_mut(id) {
                f.name_hash.set(hash);
            }
            names.insert_unique(hash, (key, id), |&(_, i)| name_hash_of(slab, i));
        }
        if let Some(f) = self.slab.get_mut(id) {
            f.name.clear();
        }
        self.set_key(id, key);
    }

    /// Free `id`'s facts and its name when no role keeps them (the module doc's lifetimes): whether it freed them. The
    /// facts are dropped where they lie, never moved out (`vike_execution::OrderSlab::remove`).
    /// `#[inline]`: its two callers (`release_order`, the terminal prune) take it in line, as main's codegen did; left to
    /// the inliner it went out of line in batch #4416 (callgrind: +10 instr per order on every trading row).
    #[inline]
    pub(crate) fn release(&mut self, id: OrderCoreId) -> bool {
        if !self.slab.get(id).is_some_and(OrderFacts::unreferenced) {
            return false;
        }
        let CoreOrders { slab, names, indexed, .. } = self;
        if indexed.get()
            && let Ok(entry) = names.get_mut().find_entry(name_hash_of(slab, id), |&(_, i)| i == id)
        {
            entry.remove();
        }
        // its key goes with its facts: a freed number answers none ([`Self::key`] asks the facts)
        slab.remove(id)
    }

    /// The strategy's ids `(order, rebalance)` order `id` carries: what its events and fills are stamped with, one load.
    #[inline]
    pub(crate) fn strategy_ids(
        &self,
        id: Option<OrderCoreId>,
    ) -> (Option<OrderStrategyId>, Option<OrderStrategyId>) {
        id.and_then(|id| self.slab.get(id)).map_or((None, None), |f| (f.strategy_id, f.rebalance))
    }

    /// How many orders the core holds facts for.
    pub(crate) fn len(&self) -> usize {
        self.slab.len()
    }

    /// The KEYS of every order whose facts `keep`, in their TEXTS' order: the one walk of the facts (slot order decides
    /// nothing), each key the one filed at its birth, so nothing is parsed. Sorted by the text each renders, never by
    /// the key: a foreign id's number is its place in the table, which a live core and its replay may fill in
    /// different orders, while the text is the same in both (a batch a walk feeds is one order in both).
    pub(crate) fn keys_where(&self, mut keep: impl FnMut(&OrderFacts) -> bool) -> Vec<OrderIdKey> {
        let mut found: Vec<(Cow<'_, OrderClientId>, OrderIdKey)> = self
            .slab
            .each()
            .filter(|(_, f)| keep(f))
            .filter_map(|(id, f)| {
                let key = self.key(id);
                debug_assert!(key.is_some(), "an order numbered with no key filed: {id:?}");
                Some((self.text(id, f), key?))
            })
            .collect();
        found.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        found.into_iter().map(|(_, key)| key).collect()
    }

    /// The names of every order whose facts `keep`, SORTED ([`Self::keys_where`]'s order): what a test reads.
    #[cfg(test)]
    pub(crate) fn names_where(
        &self,
        mut keep: impl FnMut(&OrderFacts) -> bool,
    ) -> Vec<OrderClientId> {
        let mut names: Vec<OrderClientId> = self
            .slab
            .each()
            .filter(|(_, f)| keep(f))
            .map(|(id, f)| self.text(id, f).into_owned())
            .collect();
        names.sort_unstable();
        names
    }

    /// Every numbered order with its facts, for a cold walk whose result does not depend on the order (a remap of
    /// every row from one engine to another, a debug check).
    pub(crate) fn ids(&self) -> Vec<OrderCoreId> {
        self.slab.ids()
    }

    /// Whether the name index was built (a question by name came): a history core's never is (plan D's N2), so a debug
    /// check that would ask by name holds back while it is not (its question would build it,
    /// `hot/routing.rs`'s `engine_of_fill`).
    pub(crate) fn names_indexed(&self) -> bool {
        self.indexed.get()
    }

    /// Whether `id`'s facts keep a text (an order minted with none renders its name from its key). Debug test builds
    /// only, as its readers (the parse-counting tests).
    #[cfg(all(test, debug_assertions))]
    pub(crate) fn keeps_text(&self, id: OrderCoreId) -> bool {
        self.slab.get(id).is_some_and(|f| !f.name.is_empty())
    }

    // ---- the id index (decision 0313) ----

    /// Whether no order is filed under an id.
    #[cfg(test)]
    pub(crate) fn ids_is_empty(&self) -> bool {
        self.ids_len() == 0
    }

    /// How many orders are filed under an id.
    #[cfg(test)]
    pub(crate) fn ids_len(&self) -> usize {
        self.ids.iter().map(|m| m.len).sum()
    }

    /// The order mount `mount`'s strategy names `id` now: a subtraction and an index while the id is in the mount's
    /// window ([`MountIds`]). `None` for an id that names no order of the mount (never placed, refused, ended).
    #[inline]
    pub(crate) fn id_order(&self, mount: usize, id: OrderStrategyId) -> Option<OrderCoreId> {
        self.ids.get(mount)?.get(id.get())
    }

    /// File order `order` under mount `mount`'s `id` (its mint, a replacement keeping its predecessor's id, a
    /// restore), a child of no rebalance until [`Self::file_rebalance`] says one: an order filed there before, if any
    /// (a restore's older line of the same id, the order a cancel-then-new replaces), is taken out and stops carrying
    /// the id (its end is not the strategy's order's: the id names the newer one now), and is handed back for
    /// [`Self::release`]. An order is filed under one id: a second filing moves it.
    pub(crate) fn file_id(
        &mut self,
        order: OrderCoreId,
        mount: usize,
        id: OrderStrategyId,
    ) -> Option<OrderCoreId> {
        // an order filed under another id moves (a second filing); a fresh mint's order is filed nowhere yet
        if self.slab.get(order).is_some_and(|f| f.filed.is_some()) {
            self.retire_id(order);
        }
        if self.ids.len() <= mount {
            self.ids.resize_with(mount + 1, MountIds::default);
        }
        let old = self.ids[mount].insert(id.get(), order).filter(|&o| o != order);
        if let Some(old) = old
            && let Some(f) = self.slab.get_mut(old)
        {
            (f.filed, f.strategy_id, f.rebalance) = (None, None, None);
        }
        if let Some(f) = self.slab.get_mut(order) {
            f.strategy_id = Some(id);
            f.rebalance = None;
            f.filed = Some(mount);
        } else {
            // a stale number names no order: nothing stays filed under it
            self.ids[mount].remove(id.get(), order);
        }
        old
    }

    /// **Order `order` is a child of rebalance `rebalance`**: written in its facts, and the core's word told
    /// (`RARE_FILED_REBALANCE`, never cleared). The ONE code that writes an id there, after the filing that names the
    /// order ([`Self::file_id`], [`Self::own_and_file`], each of which writes none). Nothing for a stale number.
    ///
    /// How often: once per rebalance child placed, restored or re-filed by a modify; never in a run with no rebalance.
    #[cold]
    #[inline(never)]
    pub(crate) fn file_rebalance(
        &mut self,
        rare: &mut u64,
        order: OrderCoreId,
        rebalance: OrderStrategyId,
    ) {
        if let Some(f) = self.slab.get_mut(order) {
            f.rebalance = Some(rebalance);
            *rare |= RARE_FILED_REBALANCE;
        }
    }

    /// **Order `order` is mount `mount`'s, and filed under `id`** (when the placing verb minted one), a child of no
    /// rebalance until [`Self::file_rebalance`] says one: `CoreThread::own_order`'s two writes in ONE find of its facts,
    /// [`Self::file_id`]'s rule otherwise (an order filed under another id moves; the order the id named before is taken
    /// out and handed back for [`Self::release`]). A stale number takes [`Self::file_id`]'s answer for it, as before.
    pub(crate) fn own_and_file(
        &mut self,
        order: OrderCoreId,
        mount: usize,
        id: Option<OrderStrategyId>,
    ) -> Option<OrderCoreId> {
        {
            let CoreOrders { slab, ids, .. } = &mut *self;
            if let Some(f) = slab.get_mut(order) {
                f.mount = Some(mount);
                let id = id?;
                // a second filing moves it (`retire_id`'s take); a fresh mint's order is filed nowhere yet
                if let (Some(m), Some(was)) = (f.filed.take(), f.strategy_id)
                    && let Some(window) = ids.get_mut(m)
                {
                    window.remove(was.get(), order);
                }
                (f.strategy_id, f.rebalance, f.filed) = (Some(id), None, Some(mount));
                if ids.len() <= mount {
                    ids.resize_with(mount + 1, MountIds::default);
                }
                let old = ids[mount].insert(id.get(), order).filter(|&o| o != order);
                if let Some(old) = old
                    && let Some(g) = slab.get_mut(old)
                {
                    (g.filed, g.strategy_id, g.rebalance) = (None, None, None);
                }
                return old;
            }
        }
        id.and_then(|id| self.file_id(order, mount, id))
    }

    /// Take order `order` out of the id index (its terminal, an unmount): its facts keep the id, so what is still
    /// heard of it (a late fill) carries it, but no modify or cancel names it any more. Nothing for an order not filed.
    /// Whether the core holds facts for `order` (filed or not): what its terminal's note asks
    /// (`CoreThread::note_terminal_order_client_id`), so an end reads its facts once.
    #[inline]
    pub(crate) fn retire_id(&mut self, order: OrderCoreId) -> bool {
        let Some(f) = self.slab.get_mut(order) else { return false };
        let (Some(mount), Some(id)) = (f.filed.take(), f.strategy_id) else { return true };
        if let Some(m) = self.ids.get_mut(mount) {
            m.remove(id.get(), order);
        }
        true
    }

    /// Every order mount `mount` files under an id now: the id and the order's number, in no order. A rebalance's read
    /// of the mount's working orders on a leg (`crates/vike-core/src/runtime/cold/rebalance.rs`, which sorts them by id);
    /// cold.
    pub(crate) fn mount_ids(
        &self,
        mount: usize,
    ) -> impl Iterator<Item = (OrderStrategyId, OrderCoreId)> + '_ {
        self.ids
            .get(mount)
            .into_iter()
            .flat_map(MountIds::iter)
            .filter_map(|(id, o)| Some((OrderStrategyId::new(id)?, o)))
    }

    /// Take every order of mount `mount` out of the id index (its unmount): the orders handed back for
    /// [`Self::release`].
    pub(crate) fn retain_ids(&mut self, mount: usize) -> Vec<OrderCoreId> {
        let Some(m) = self.ids.get_mut(mount) else { return Vec::new() };
        let dropped: Vec<OrderCoreId> = std::mem::take(m).iter().map(|(_, o)| o).collect();
        for &o in &dropped {
            if let Some(f) = self.slab.get_mut(o) {
                f.filed = None;
            }
        }
        dropped
    }
}

/// The hash `id`'s name is filed under (a removal, a rehash of the name table), `0` for a stale id (never reached: the
/// tables hold live ids only).
fn name_hash_of(slab: &OrderSlab<OrderFacts>, id: OrderCoreId) -> u64 {
    slab.get(id).map_or(0, |f| f.name_hash.get())
}

#[cfg(test)]
#[path = "order_facts_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "tests/order_key_filed.rs"]
mod order_key_filed_tests;

#[cfg(test)]
#[path = "tests/order_sessions_fence.rs"]
mod order_sessions_fence_tests;
