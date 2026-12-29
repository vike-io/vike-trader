//! HOT: `CoreHot` and the rare word, on every step of a usual run, not `CoreCold`; kept whole: no split without an F0.
//! The single-writer `CoreThread` state, and the held reconcile-alert record it keeps.

use super::*;

/// One mount's declared legs as its published row names them (`vike_execution::MountView::legs`): `(venue,
/// symbol)`, `None` for a mount that declares none. Named for clippy's `type_complexity`.
pub(crate) type MountLegRow = Option<Arc<[(String, String)]>>;

/// A core-held arm HELD from firing (`CoreCold::stop_holds`): RESTORED and waiting for its account's first reconcile
/// pass, or crossed while its account's trade link is down.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OrderEmulationStopWait {
    /// The engine whose first pass, or whose account's trade link coming up, releases it.
    pub(crate) engine: usize,
    /// The core clock (ms) at which the hold LAPSES, set lazily at the first crossing it holds back
    /// (`None` until then): the first pass is not coming for an account with no reconcile leg. Read only under
    /// [`OrderEmulationStopWaitEnd::PassOrLapse`].
    pub(crate) until: Option<i64>,
    /// The FIRST crossing of it, put back unsent: the restore walk's (R28, seeded at the restore, `restored_crossing`), else
    /// the first fire a one-price check (a tick, a paper quote, a mark) made of it while held. It is sent the moment the
    /// hold ends, at the pass, the lapse or the link's return (decision 0199's amendment of 2026-12-09, ruling Б). A
    /// restored hold never records a closed bar's own crossing: its prices may predate the hold. Not journaled.
    pub(crate) crossed: Option<crate::emulator::OrderEmulationFire>,
    /// What ends the hold.
    pub(crate) end: OrderEmulationStopWaitEnd,
}

/// What ends an [`OrderEmulationStopWait`] (`core_held.rs`'s module doc has the holds).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OrderEmulationStopWaitEnd {
    /// A restored reduce-only stop: any reconcile pass of its engine, or the LAPSE ([`OrderEmulationStopWait::until`]).
    PassOrLapse,
    /// A restored OPENING arm held while its account owes its first reconcile pass (decision 0246's amendment of
    /// 2026-12-20): only a pass that ends that wait; it never lapses.
    Pass,
    /// A core-held reduce-only stop that crossed while its account's trade link was down (the owner's «yes» of
    /// 2026-12-27, RISK-8 Q3): that link's up transition; no pass releases it and it never lapses.
    TradeLinkUp,
}

/// The close a core-held stop sent when it fired, kept until the cold sweep has judged how it ended
/// (`CoreCold::fired_stops`): the terms the stop is re-armed with when the close was refused or filled
/// only in part.
#[derive(Clone, Debug)]
pub(crate) struct OrderEmulationStopClose {
    /// The key of the stop's arm id (spent at the fire).
    pub(crate) arm: OrderIdKey,
    /// The book the stop fired on.
    pub(crate) key: vike_model::InstrumentKey,
    pub(crate) side: i32,
    /// The ARMED quantity (not the capped quantity the fire sent).
    pub(crate) qty: f64,
    /// The arm's terms as it rested (its kind, trigger, limit, trail): what a re-arm arms again.
    pub(crate) armed: crate::emulator::OrderEmulationArm,
    pub(crate) engine: usize,
    /// The mount whose strategy armed the stop (`OrderEmulationArmRoute::mount`), so a re-arm stays that strategy's.
    pub(crate) mount: Option<usize>,
    /// The strategy id its mount placed it under (`OrderEmulationArmRoute::id`), so a re-arm's close is filed under it
    /// too.
    pub(crate) id: Option<vike_model::OrderStrategyId>,
    /// The numbers of the close's orders (empty when it was refused before it was registered): its events reach the
    /// watch by number (`CoreThread::note_fired_stop_end`), and the sweep reads their records by number.
    pub(crate) closes: Vec<OrderCoreId>,
    pub(crate) rearms: u8,
    /// The engine clock (ms) of the fire.
    pub(crate) at_ms: i64,
    /// How the venue ended the close unfilled (its `OrderRejected` or `OrderCanceled`), once heard
    /// (`CoreThread::note_fired_stop_end`), as `core_held.rs`'s `RefusalShape`: the number of its error and cause. The
    /// sweep gives up when a re-armed stop's close ends the same way again.
    pub(crate) ended_with: Option<super::core_held::RefusalShape>,
    /// The key of the operator's explicit id the stop was armed under (`OrderEmulationArmRoute::named`), which a
    /// re-arm is tied to again, so `cancel <it>` keeps reaching the stop; `None` for a stop armed with no id.
    pub(crate) named: Option<OrderIdKey>,
}

impl OrderEmulationStopClose {
    /// Whether the id whose key is `key` names this fired stop: its arm id, or the operator's id it was armed under.
    pub(crate) fn names(&self, key: OrderIdKey) -> bool {
        self.arm == key || self.named == Some(key)
    }
}

/// **The core's mount slots** ([`CoreHot::mount_ids`]): each slot's [`MountId`], append-only and index-aligned with
/// `mounts` as the slots are. A mount's id is interned (`vike_model::MountId`) ONCE, at the door its text arrives by (an
/// assembled or runtime mount, an operator's command, a journal row the core keeps), and every lookup after that
/// compares numbers; a journal, a file and a person read its text, [`MountId::name`].
#[derive(Debug)]
pub(crate) struct MountIds {
    slots: Vec<MountId>,
}

impl MountIds {
    /// The table of a core whose slots carry `names`, in slot order.
    pub(crate) fn of_slots(names: &[String]) -> MountIds {
        MountIds { slots: names.iter().map(MountId::from).collect() }
    }

    /// A new slot of `name`'s id (an assembled or a runtime mount); its id.
    pub(crate) fn push(&mut self, name: &str) -> MountId {
        let id = MountId::new(name);
        self.slots.push(id);
        id
    }

    /// Slot `slot`'s id. Panics past the slots, as an index does.
    pub(crate) fn slot(&self, slot: usize) -> MountId {
        self.slots[slot]
    }

    /// Slot `slot`'s id, `None` past the slots.
    pub(crate) fn get(&self, slot: usize) -> Option<MountId> {
        self.slots.get(slot).copied()
    }

    /// Slot `slot`'s text, empty past the slots.
    pub(crate) fn text(&self, slot: usize) -> &'static str {
        self.get(slot).map_or("", MountId::name)
    }

    /// Slot `slot`'s text, `None` past the slots.
    pub(crate) fn get_name(&self, slot: usize) -> Option<&'static str> {
        self.get(slot).map(MountId::name)
    }

    /// Slot `slot`'s text. Panics past the slots, as an index does.
    pub(crate) fn slot_name(&self, slot: usize) -> &'static str {
        self.slot(slot).name()
    }

    /// The first LIVE slot (its entry in `mounts` not taken) that carries `id`.
    pub(crate) fn live_slot<T>(&self, id: MountId, mounts: &[Option<T>]) -> Option<usize> {
        self.slots.iter().zip(mounts).position(|(&s, m)| s == id && m.is_some())
    }

    /// Slot `slot`'s id while it is LIVE (its entry in `mounts` not taken), `None` past the slots and for a mount that
    /// ended: what a published row names as its order's minting mount (`OrderView::mount`, the per-owner closing law's
    /// reading). How often: once per published order row rebuilt and per held or emulated view built whose order a
    /// mount minted.
    pub(crate) fn live_id<T>(&self, slot: usize, mounts: &[Option<T>]) -> Option<MountId> {
        mounts.get(slot)?.as_ref()?;
        self.get(slot)
    }

    /// The first LIVE slot whose id's text is `name` (an operator's command, a reply): the text looked up once.
    pub(crate) fn live_slot_of<T>(&self, name: &str, mounts: &[Option<T>]) -> Option<usize> {
        self.live_slot(MountId::find(name)?, mounts)
    }

    /// The first slot that carries `id`.
    pub(crate) fn position(&self, id: MountId) -> Option<usize> {
        self.slots.iter().position(|&s| s == id)
    }

    /// The first slot whose id's text is `name`: the text looked up once, the slots compared by number.
    #[cfg(test)]
    pub(crate) fn position_of(&self, name: &str) -> Option<usize> {
        MountId::find(name).and_then(|id| self.position(id))
    }

    /// How many slots.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.slots.len()
    }

    /// Every slot's id, in slot order.
    pub(crate) fn slots(&self) -> &[MountId] {
        &self.slots
    }

    /// Every slot's text, in slot order: a test's view of the slots.
    #[cfg(test)]
    pub(crate) fn names(&self) -> Vec<&'static str> {
        self.slots.iter().map(|&id| id.name()).collect()
    }
}

/// **A core table keyed by [`MountId`]**: a plain array indexed by the id's number, no hashing. Numbers are dense from 0,
/// only grow (a runtime mount, a journal row, a command meets a new text at run time) and are never reused, so the
/// array grows on insert to the highest number it holds and keeps `None` for a number it holds nothing for. Iterates in
/// number order: an output read in the ids' TEXT order sorts by the text there, as it did over a map.
#[derive(Debug, Clone)]
pub(crate) struct MountTable<T> {
    rows: Vec<Option<(MountId, T)>>,
}

impl<T> Default for MountTable<T> {
    fn default() -> Self {
        MountTable { rows: Vec::new() }
    }
}

impl<T> MountTable<T> {
    /// `id`'s row.
    pub(crate) fn get(&self, id: MountId) -> Option<&T> {
        self.rows.get(id.number() as usize)?.as_ref().map(|(_, row)| row)
    }

    /// `id`'s row, to change in place.
    pub(crate) fn get_mut(&mut self, id: MountId) -> Option<&mut T> {
        self.rows.get_mut(id.number() as usize)?.as_mut().map(|(_, row)| row)
    }

    /// Whether the table holds a row for `id`.
    pub(crate) fn contains_key(&self, id: MountId) -> bool {
        self.get(id).is_some()
    }

    /// `id`'s row, taken out.
    pub(crate) fn remove(&mut self, id: MountId) -> Option<T> {
        self.rows.get_mut(id.number() as usize)?.take().map(|(_, row)| row)
    }

    /// `id`'s row, a default one put in first when it holds none.
    pub(crate) fn get_or_default(&mut self, id: MountId) -> &mut T
    where
        T: Default,
    {
        let at = id.number() as usize;
        if self.rows.len() <= at {
            self.rows.resize_with(at + 1, || None);
        }
        &mut self.rows[at].get_or_insert_with(|| (id, T::default())).1
    }

    /// Every row with its id, in number order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (MountId, &T)> {
        self.rows.iter().flatten().map(|(id, row)| (*id, row))
    }

    /// Every id the table holds a row for, in number order.
    pub(crate) fn keys(&self) -> impl Iterator<Item = MountId> + '_ {
        self.iter().map(|(id, _)| id)
    }

    /// Keep only the rows `keep` says yes to.
    pub(crate) fn retain(&mut self, mut keep: impl FnMut(MountId, &mut T) -> bool) {
        for row in &mut self.rows {
            if row.as_mut().is_some_and(|(id, r)| !keep(*id, r)) {
                *row = None;
            }
        }
    }

    /// Whether the table holds no row.
    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.rows.iter().all(Option::is_none)
    }
}

/// Collected as a map collects: a later row of the same id replaces the earlier one.
impl<T> FromIterator<(MountId, T)> for MountTable<T> {
    fn from_iter<I: IntoIterator<Item = (MountId, T)>>(rows: I) -> Self {
        let mut table = MountTable::default();
        for (id, row) in rows {
            let at = id.number() as usize;
            if table.rows.len() <= at {
                table.rows.resize_with(at + 1, || None);
            }
            table.rows[at] = Some((id, row));
        }
        table
    }
}

/// The core's fault ([`CoreCold::fault`]): its cause, decided on by its variant, and what failed after it, each a
/// flag its words add. Rendered only where a person reads it (the published snapshot's `fault`, a line, a log).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Fault {
    pub(crate) cause: super::refusals::FaultCore,
    /// The safe state's cancel-all sweep panicked too (`CoreThread::enter_safe_state`).
    pub(crate) sweep_panicked: bool,
    /// The halt's `Snapshot` could not be journaled (`CoreThread::journal_panic_halt`).
    pub(crate) snapshot_lost: bool,
}

impl Fault {
    /// A fault of `cause`, nothing failed after it yet.
    pub(crate) fn of(cause: super::refusals::FaultCore) -> Self {
        Fault { cause, sweep_panicked: false, snapshot_lost: false }
    }

    /// Whether this is the journal fence's own fault (`journal_stall.rs`): the one a stall's lift clears.
    pub(crate) fn is_journal_fence(&self) -> bool {
        use super::refusals::FaultCore;
        matches!(self.cause, FaultCore::JournalStall { .. } | FaultCore::JournalHeld { .. })
    }

    /// The snapshot's `error`, what its `fault` words say: the cause's code (`error_enum!`'s `checked_error()`), or,
    /// once a flag adds words of its own (its `Display`, below), the liveness note naming the cause and the flags
    /// (`NoteCoreFault`), so a halted core whose sweep panicked still says its fault where the wire carries the code
    /// alone (protocol 6). Its words kept by value (`CoreSnapshot::error`): a halted core's last snapshot is held for new
    /// observers. Cold: only a faulted core asks.
    #[cold]
    pub(crate) fn error(&self) -> Option<vike_errors::KeptError> {
        let code = if self.sweep_panicked || self.snapshot_lost {
            super::notes::liveness_notes::NoteCoreFault::of(self).checked_error()
        } else {
            self.cause.checked_error()
        };
        code.map(vike_errors::KeptError::from)
    }
}

#[cfg(test)]
impl<C: ExecutionClient> CoreThread<C> {
    /// The fault's words, as the snapshot publishes them (white-box tests).
    pub(crate) fn fault_words(&self) -> Option<String> {
        self.cold.fault.as_ref().map(ToString::to_string)
    }
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.cause)?;
        if self.sweep_panicked {
            f.write_str(" (cancel-all sweep also panicked)")?;
        }
        if self.snapshot_lost {
            f.write_str(" (its Snapshot could not be journaled)")?;
        }
        Ok(())
    }
}

/// What [`CoreCold::account_holds`] remembers about one held engine (`Command::HoldAccount`): the state
/// the engine would hold WITHOUT the hold, so releasing it lifts exactly what it set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AccountHold {
    /// The engine's state absent the hold: its state when the hold was set, then whatever a node-wide
    /// `SetTradingState` or an account-scoped `SetAccountTradingState` asked since.
    pub(crate) free: TradingState,
}

/// What one drained callback frees of its mount's resting orders for the mount's LEVERAGE cap ([`CoreCold::leverage_freed`]):
/// by key, the orders its cancels end (with their held children) and the orders its size-only decreases shrink, each
/// with the size it rests at after, and whether it mass-cancels. `mount` names the mount whose drain wrote it, so a
/// nested drain of another mount reads none of it.
#[derive(Default)]
pub(crate) struct LeverageFreed {
    pub(crate) mount: Option<usize>,
    pub(crate) cancelled: Vec<OrderIdKey>,
    pub(crate) shrunk: Vec<(OrderIdKey, f64)>,
    pub(crate) mass: bool,
}

/// How the LEVERAGE judge keys a row of a mount's ledger: `None` its own row, else a leg's instrument and account
/// (`vike_execution::MountAttributionRow`'s `key` and `account`; an order's: its key as sent), compared as values.
pub(crate) type LeverageRowKey =
    Option<(vike_model::InstrumentKey, Option<vike_model::accounts::account_keys::AccountLabel>)>;

/// One row of a verb the leverage cap judges, as its caller hands it at an index: the engine it trades on, the
/// instrument as sent and the `(from, to)` range of the verb's legs there.
pub(crate) type LeverageVerbRow = (usize, vike_model::InstrumentKey, (usize, usize));

/// One row of a verb as the judge reads it (`LeverageScratch::verb`): its row's key, its contract value and the
/// `(from, to)` range of the verb's legs there.
pub(crate) type LeverageJudgedRow = (LeverageRowKey, vike_model::ContractValue, (usize, usize));

/// One candidate of a modify's unit (`LeverageVerb::candidates`): its link record, the order list it is a leg of, and its
/// leg's terms (side, what is left, its price).
#[derive(Clone, Copy)]
pub(crate) struct UnitCandidate {
    pub(crate) link: RestingPlaced,
    pub(crate) list: Option<OrderIdKey>,
    pub(crate) terms: (i32, f64, Option<f64>),
}

/// One order the leverage cap's gather placed on a row of a mount's book (`broker_drain.rs`'s `leverage_resting`), or
/// one leg of a modify's unit: the row and its leg's index there, its number, its keys (an arm's own and the order's it
/// was armed under), and the links its request keeps (its parent, and its linked keys as a `(from, to)` range of the
/// buffer beside it); a leg the core sent keeps none, the contingency book holds them.
#[derive(Clone, Copy)]
pub(crate) struct RestingPlaced {
    pub(crate) row: usize,
    pub(crate) leg: usize,
    pub(crate) id: Option<OrderCoreId>,
    pub(crate) keys: [Option<OrderIdKey>; 2],
    pub(crate) parent: Option<OrderIdKey>,
    pub(crate) linked: (usize, usize),
}

/// A pool of the leverage cap's legs: the legs in use, and the emptied ones kept with their `linked` room, so a leg
/// is refilled, never allocated, once the pool is warm.
#[derive(Default)]
pub(crate) struct LeverageLegs {
    pub(crate) spare: Vec<vike_risk::MountLeverageLeg>,
}

impl LeverageLegs {
    /// A leg of `side` · `quantity` at `price`, armed by `parent`, linked to `linked`, onto `legs`: its index there.
    pub(crate) fn push(
        &mut self,
        legs: &mut Vec<vike_risk::MountLeverageLeg>,
        (side, quantity, price): (i32, f64, Option<f64>),
        parent: Option<usize>,
        linked: &[usize],
    ) -> usize {
        let mut leg = self.spare.pop().unwrap_or_default();
        (leg.side, leg.quantity, leg.price, leg.parent) = (side, quantity, price, parent);
        leg.linked.clear();
        leg.linked.extend_from_slice(linked);
        legs.push(leg);
        legs.len() - 1
    }

    /// Every leg of `legs` back to the pool, `legs` emptied with its room kept.
    pub(crate) fn take_back(&mut self, legs: &mut Vec<vike_risk::MountLeverageLeg>) {
        self.spare.append(legs);
    }

    /// The room it holds: its legs' and their links'.
    #[cfg(test)]
    pub(crate) fn capacity(&self) -> usize {
        self.spare.capacity() + self.spare.iter().map(|l| l.linked.capacity()).sum::<usize>()
    }
}

/// **The leverage cap's working memory for the book a verb is judged against** (`CoreCold::leverage_scratch`, the
/// owner's rule: no allocation per order): the rows of the mount's book with their resting orders, what the gather
/// placed, the verb's rows and the judge's own memory. Emptied, never dropped, between verbs; grown to the largest
/// gather and never shrunk, so a capped mount's judged verb allocates nothing once warm.
#[derive(Default)]
pub(crate) struct LeverageScratch {
    pub(crate) rows: Vec<vike_risk::MountLeverageRow<LeverageRowKey>>,
    /// Emptied resting lists, their room kept for the next rows.
    pub(crate) spare_resting: Vec<Vec<vike_risk::MountLeverageLeg>>,
    pub(crate) legs: LeverageLegs,
    pub(crate) placed: Vec<RestingPlaced>,
    /// The links' keys the placed orders' requests keep (`RestingPlaced::linked` ranges of it).
    pub(crate) link_keys: Vec<OrderIdKey>,
    /// The orders left out whose held children go with them.
    pub(crate) gone: Vec<OrderIdKey>,
    /// The verb's rows as the judge reads them: key, contract value, the `(from, to)` range of its legs there.
    pub(crate) verb: Vec<LeverageJudgedRow>,
    pub(crate) judge: vike_risk::MountLeverageScratch,
}

impl LeverageScratch {
    /// Empty every buffer for the next verb, each row's resting legs back to the pool: nothing freed.
    pub(crate) fn reset(&mut self) {
        let Self { rows, spare_resting, legs, placed, link_keys, gone, verb, .. } = self;
        for row in rows.drain(..) {
            let mut resting = row.resting;
            legs.take_back(&mut resting);
            spare_resting.push(resting);
        }
        placed.clear();
        link_keys.clear();
        gone.clear();
        verb.clear();
    }

    /// A row of `key` holding `size` entered at `average_price`, marked at `price`, valued through `value`, nothing
    /// resting on it yet: its index.
    pub(crate) fn push_row(
        &mut self,
        key: LeverageRowKey,
        (size, average_price): (f64, f64),
        price: Option<f64>,
        value: vike_model::ContractValue,
    ) -> usize {
        let resting = self.spare_resting.pop().unwrap_or_default();
        self.rows.push(vike_risk::MountLeverageRow {
            key,
            size,
            average_price,
            price,
            value,
            resting,
        });
        self.rows.len() - 1
    }

    /// A resting leg (`vike_risk::mount_leverage_resting_leg`'s) onto row `row`, refilled from the pool with its
    /// links empty: its index there.
    pub(crate) fn push_resting(&mut self, row: usize, leg: &vike_risk::MountLeverageLeg) -> usize {
        self.legs.push(&mut self.rows[row].resting, (leg.side, leg.quantity, leg.price), None, &[])
    }

    /// The room it holds, every buffer's and every kept list's: what a test reads to prove it is reused.
    #[cfg(test)]
    pub(crate) fn capacity(&self) -> usize {
        let resting = |v: &Vec<vike_risk::MountLeverageLeg>| {
            v.capacity() + v.iter().map(|l| l.linked.capacity()).sum::<usize>()
        };
        self.rows.capacity()
            + self.rows.iter().map(|r| resting(&r.resting)).sum::<usize>()
            + self.spare_resting.capacity()
            + self.spare_resting.iter().map(resting).sum::<usize>()
            + self.legs.capacity()
            + self.placed.capacity()
            + self.link_keys.capacity()
            + self.gone.capacity()
            + self.verb.capacity()
            + self.judge.capacity()
    }
}

/// **The leverage cap's working memory for the verb's own legs** (`CoreCold::leverage_verb`): a bracket's, a list's, a
/// combo's (one row per leg, `names`), a modify's unit (`own` its orders, the candidates and the walk over them).
/// Emptied, never dropped, between verbs, as [`LeverageScratch`] is.
#[derive(Default)]
pub(crate) struct LeverageVerb {
    pub(crate) legs: Vec<vike_risk::MountLeverageLeg>,
    pub(crate) pool: LeverageLegs,
    /// A combo's rows: the name each leg is sent under and the `(from, to)` range of `legs` there.
    pub(crate) names: Vec<(vike_marketdata::Symbol, (usize, usize))>,
    /// The orders of a modify's unit, left out of the mount's resting orders.
    pub(crate) own: Vec<OrderCoreId>,
    /// A modify's candidates (the mount's resting orders), each with its list and its leg's terms.
    pub(crate) candidates: Vec<UnitCandidate>,
    pub(crate) link_keys: Vec<OrderIdKey>,
    pub(crate) member: Vec<bool>,
    pub(crate) frontier: Vec<usize>,
    /// The unit's legs' link records, by their index in `legs`.
    pub(crate) placed: Vec<RestingPlaced>,
}

impl LeverageVerb {
    /// Empty every buffer for the next verb, the legs back to the pool: nothing freed.
    pub(crate) fn reset(&mut self) {
        let Self { legs, pool, names, own, candidates, link_keys, member, frontier, placed } = self;
        pool.take_back(legs);
        names.clear();
        own.clear();
        candidates.clear();
        link_keys.clear();
        member.clear();
        frontier.clear();
        placed.clear();
    }

    /// A leg of the verb onto `legs`: its index.
    pub(crate) fn push(
        &mut self,
        terms: (i32, f64, Option<f64>),
        parent: Option<usize>,
        linked: &[usize],
    ) -> usize {
        self.pool.push(&mut self.legs, terms, parent, linked)
    }
}

/// What [`CoreCold::pending_owners`] holds for one mount id that has no slot yet: its ledger and the highest order id it
/// used (decision 0313), which its slot's counter resumes above at the bind. Its orders are [`CoreCold::restored_orders`]'
/// entries of that mount (`restore.rs`'s `OrderStageRestore::AwaitsMount`).
#[derive(Debug, Default)]
pub(crate) struct OrderOwnerPending {
    pub(crate) ledger: Option<MountAttribution>,
    pub(crate) ids_floor: Option<vike_model::OrderStrategyId>,
    /// The own row's instrument and account the file's last own line of the id states
    /// (`vike_execution::order_owners::OrderOwnerLoad::own`), else the `Snapshot`'s parked own row
    /// (`vike_journal::JournalSnapshotMountAttribution::parked`): what names the share's row with no mount of the id to
    /// name it, so a hand trade bounds a share no mount runs (a stopped strategy's, a profile mount's taken off the profile).
    pub(crate) own: Option<vike_execution::order_owners::ShareRowKey>,
    /// The file (or, with no line of the id, the `Snapshot`) marks the ledger PARKED: the operator's stop kept it
    /// ([`RARE_SHARES_PARKED`]).
    pub(crate) parked: bool,
}

/// The core-level counters of order RESTORE (the last three of `vike_execution::CoreCounters`),
/// copied into every published snapshot by `collect_counters`. Plain `u64`s on the fold thread; nothing here
/// is an engine fold, so nothing resets them but a new process.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RestoreCounters {
    /// Restored orders the first successful reconcile pass found still resting and adopted back
    /// into the engine registry (incremented by the reconcile adoption step, not by assemble).
    pub(crate) restored_orders_adopted: u64,
    /// Restored orders that pass found no longer at the venue and no fill for.
    pub(crate) restored_orders_gone: u64,
    /// Restored orders that pass found filled while the process was down.
    pub(crate) restored_orders_filled_while_down: u64,
}

/// [`CoreHot::order_client_id_terminal`]: the terminal orders' linger queue, append-ordered on the core clock,
/// with the time its head ages out kept beside it (`i64::MAX` while empty), so the per-message ask "is a prune due"
/// is one compare (`CoreThread::terminal_prune_due`). The head's time is written by the only two writes, a push to
/// an empty queue and a pop, so it cannot drift from the head.
#[derive(Debug)]
pub(crate) struct TerminalQueue {
    entries: VecDeque<(vike_execution::OrderCoreId, i64)>,
    /// When the head has lingered `linger_ms` (`ORDER_CLIENT_ID_PRUNE_LINGER_MS`), `i64::MAX` while empty.
    due: i64,
    linger_ms: i64,
}

impl TerminalQueue {
    /// An empty queue whose entries linger `linger_ms`.
    pub(crate) fn new(linger_ms: i64) -> Self {
        TerminalQueue { entries: VecDeque::new(), due: i64::MAX, linger_ms }
    }

    /// Queue an order with the core time it went terminal at.
    pub(crate) fn push_back(&mut self, entry: (vike_execution::OrderCoreId, i64)) {
        if self.entries.is_empty() {
            self.due = entry.1.saturating_add(self.linger_ms);
        }
        self.entries.push_back(entry);
    }

    /// [`Self::push_back`] of a REFUSAL id's entry (`deny_modify_by_id`, `tell_rebalance`) whose event still waits in an
    /// engine's buffer for the next delivery round: with no linger (a history core's queue) it is stamped a millisecond
    /// on, so the prune at the tail of the dispatch that minted it (a strategy's hook can refuse a modify in it) leaves
    /// the mount its event is routed by; the next dispatch delivers it before its own prune. A live queue's linger
    /// outlasts any such wait, so its stamp is the one given.
    pub(crate) fn push_back_undelivered(
        &mut self,
        (order, ts): (vike_execution::OrderCoreId, i64),
    ) {
        let ts = if self.linger_ms == 0 { ts.saturating_add(1) } else { ts };
        self.push_back((order, ts));
    }

    /// Take the head.
    pub(crate) fn pop_front(&mut self) -> Option<(vike_execution::OrderCoreId, i64)> {
        let head = self.entries.pop_front();
        self.due =
            self.entries.front().map_or(i64::MAX, |(_, ts)| ts.saturating_add(self.linger_ms));
        head
    }

    /// Whether the head has lingered its time at `now`: `now − head ≥ linger`, the prune's own rule. The empty
    /// queue (an idle core's every message) is asked first, one length test as `VecDeque::front` was.
    #[inline]
    pub(crate) fn due_at(&self, now: i64) -> bool {
        !self.entries.is_empty() && now >= self.due
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// The downcast `Ingest::Accounts` is opened with: a parcel of the core's own engine type, or nothing.
pub(crate) type EngineDoor<C> = fn(Box<dyn std::any::Any + Send>) -> Option<Engine<C>>;

/// The composition root's steps over journaled engines before they are restored
/// (`CoreConfig::restored_engine_steps`, opened by `late_join.rs`'s `open_restored_engine_steps`).
pub(crate) type RestoreSteps<C> = fn(&mut [vike_execution::EngineSnapshot], &[&Engine<C>]);

/// [`CoreThread::rare`]'s bit for [`CoreCold::held_orders`] (OTO children held until their parent fills).
pub(crate) const RARE_HELD_ORDERS: u64 = 1 << 0;
/// [`CoreThread::rare`]'s bit for [`CoreCold::held_releases`] (orders held until their release).
pub(crate) const RARE_HELD_RELEASES: u64 = 1 << 1;
/// [`CoreThread::rare`]'s bit for [`CoreCold::restored_orders`]' entries a pass found FILLED WHILE DOWN
/// (`OrderStageRestore::FilledWhileDown`, [`RareRestore`]): set until each leaves at its order's terminal prune.
pub(crate) const RARE_RESTORE_FILLED: u64 = 1 << 2;
/// [`CoreThread::rare`]'s bit for [`CoreCold::liquidation_order_client_ids`] (the forced closes in flight).
pub(crate) const RARE_LIQUIDATION: u64 = 1 << 3;
/// [`CoreThread::rare`]'s bit for [`CoreCold::paper_book_engines`] (a stated `paper` engine folds L2 books).
pub(crate) const RARE_PAPER_BOOKS: u64 = 1 << 4;
/// [`CoreThread::rare`]'s one bit that is no container's: set while a mount's strategy hears its orders' non-terminal
/// events (`vike_model::Strategy::hears_order_events` and `vike_model::StrategyHears::ORDER_UPDATES`, decision 0313),
/// written where the slots' strategies change (`CoreThread::rebuild_mount_numbers`, the plans' writer 1). Clear, an
/// `Accepted` has no hearer, and `CoreThread::dispatch_order_events` builds no delivery for it (its `keep_order_ends`).
pub(crate) const HEARS_ORDER_UPDATES: u64 = 1 << 5;
/// [`CoreThread::rare`]'s second gate bit: set while a mount's strategy hears no fill (`vike_model::StrategyHears::FILLS`),
/// written with [`HEARS_ORDER_UPDATES`]. A fill's delivery reads the slot's plan once a fill (`StepPlan::fills`, with its
/// route), so this bit is a debug build's check of it: clear, every live slot's plan hears its fills.
pub(crate) const DEAF_TO_FILLS: u64 = 1 << 6;
/// [`CoreThread::rare`]'s third gate bit: set while an engine's first reconcile pass is owed
/// (`trading_status.rs`'s `EngineStatus::first_pass_owed`, decision 0246 as amended 2026-12-20), written by
/// `CoreThread::refresh_status`, the one writer after every write of that flag. Clear (every core once its passes
/// landed, every history and paper core), each restart-window check below reads this bit alone.
pub(crate) const RARE_FIRST_PASS_OWED: u64 = 1 << 7;
/// [`CoreThread::rare`]'s bit for [`CoreCold::fault`] (the core is in its safe state).
pub(crate) const RARE_FAULT: u64 = 1 << 8;
/// [`CoreThread::rare`]'s bit for [`CoreCold::journal`] (a write-ahead journal is open, fixed at assembly).
pub(crate) const RARE_JOURNAL: u64 = 1 << 9;
/// [`CoreThread::rare`]'s bit for [`CoreCold::journal_fence_halt`] (the journal fence halts the node).
pub(crate) const RARE_JOURNAL_FENCE_HALT: u64 = 1 << 10;
/// [`CoreThread::rare`]'s bit for [`CoreCold::order_owners`] (an ownership file is written, fixed at assembly).
pub(crate) const RARE_ORDER_OWNERS: u64 = 1 << 11;
/// [`CoreThread::rare`]'s bit for [`CoreCold::closed_archive`] (the closed-trade archive is open).
pub(crate) const RARE_CLOSED_ARCHIVE: u64 = 1 << 12;
/// [`CoreThread::rare`]'s bit for [`CoreCold::deadman`] (the dead-man's switch is armed, fixed at assembly).
pub(crate) const RARE_DEADMAN: u64 = 1 << 13;
/// [`CoreThread::rare`]'s bit for [`CoreCold::restored_orders`]' entries NOT JUDGED yet (the orders a previous session
/// left resting: `Restored`, `AwaitsAccount`, `AwaitsMount`, `Unproven`, [`RareRestore`]). Bit 15 is free.
pub(crate) const RARE_RESTORED_ORDERS: u64 = 1 << 14;
/// [`CoreThread::rare`]'s bit for [`CoreCold::restored_orders`]' operator's orders a pass ADOPTED
/// (`OrderStageRestore::Adopted`, [`RareRestore`]).
pub(crate) const RARE_OPERATOR_STOPS: u64 = 1 << 16;
/// [`CoreThread::rare`]'s bit for [`CoreCold::fired_stops`] (core-held stops that fired, until their close is judged).
pub(crate) const RARE_FIRED_STOPS: u64 = 1 << 17;
/// [`CoreThread::rare`]'s bit for [`CoreCold::modifies`] (the cancel-then-new modifies in flight).
pub(crate) const RARE_MODIFIES: u64 = 1 << 18;
/// [`CoreThread::rare`]'s bit for [`CoreCold::contingency_races`] (a contingency fill's cancelled legs, watched).
pub(crate) const RARE_CONTINGENCY_RACES: u64 = 1 << 19;
/// [`CoreThread::rare`]'s bit for [`CoreCold::contingency`] (a linked group's legs in the book).
pub(crate) const RARE_CONTINGENCY: u64 = 1 << 20;
/// [`CoreThread::rare`]'s bit for [`CoreCold::emulated`]'s ARM side: a book filed in `order_emulation_arms` (never taken
/// out once filed), an arm's route in `cond_engine` or an operator's id spent on an arm (`RareEmulation::bits`).
pub(crate) const RARE_EMULATED_ARMS: u64 = 1 << 21;
/// [`CoreThread::rare`]'s bit for [`CoreCold::emulated`]'s WORKING parents (`OrderEmulationBook::working`).
pub(crate) const RARE_EMULATED_WORKING: u64 = 1 << 22;
/// [`CoreThread::rare`]'s bit for [`CoreCold::timers`] (an armed deadline timer).
pub(crate) const RARE_TIMERS: u64 = 1 << 23;
/// [`CoreThread::rare`]'s bit for [`CoreCold::open_moments`] (live moments waiting for their bars).
pub(crate) const RARE_OPEN_MOMENTS: u64 = 1 << 24;
/// [`CoreThread::rare`]'s bit for [`CoreCold::inputs`]: some mount input was opened on a series key, or some slot
/// reads inputs (the book's keys and its slots share it, `inputs.rs`'s `MountInputBook`).
pub(crate) const RARE_INPUTS: u64 = 1 << 25;
/// [`CoreThread::rare`]'s bit for [`CoreCold::mount_policy_due`] (mounts whose trading status changed this batch).
pub(crate) const RARE_MOUNT_POLICY_DUE: u64 = 1 << 26;
/// [`CoreThread::rare`]'s bit for [`CoreCold::retired_engines`] (the engines a stop left as tombstones).
pub(crate) const RARE_RETIRED_ENGINES: u64 = 1 << 27;
/// [`CoreThread::rare`]'s bit for [`CoreCold::placeholders`] (engines stopped from birth).
pub(crate) const RARE_PLACEHOLDERS: u64 = 1 << 28;
/// [`CoreThread::rare`]'s bit for [`CoreCold::admitted_fanout`] (labelled engines holding an admitted symbol).
pub(crate) const RARE_ADMITTED_FANOUT: u64 = 1 << 29;
/// [`CoreThread::rare`]'s bit for [`CoreCold::data_delays`] (a feed that labelled its delay).
pub(crate) const RARE_DATA_DELAYS: u64 = 1 << 30;
/// [`CoreThread::rare`]'s bit for [`CoreCold::closing_ids`] (a `fill = "close"` mount's bar step drains).
pub(crate) const RARE_CLOSING_IDS: u64 = 1 << 31;
/// [`CoreThread::rare`]'s bit for [`CoreCold::order_client_id_successor`] (a cancel-then-new modify's successor).
pub(crate) const RARE_SUCCESSOR: u64 = 1 << 32;
/// [`CoreThread::rare`]'s bit for [`CoreCold::placing_rebalance`] (a rebalance's children are being placed).
pub(crate) const RARE_PLACING_REBALANCE: u64 = 1 << 33;
/// [`CoreThread::rare`]'s bit for [`CoreCold::mount_budget`]: some slot's budget caps its leverage (`max_leverage`).
/// Not [`RARE_MOUNT_BUDGET`], which is whether some budget is ACTIVE (`vike_risk::budget::is_active`).
pub(crate) const RARE_MOUNT_LEVERAGE_CAP: u64 = 1 << 34;
/// The FLAG `works_orders`: the core works an order at its drain-loop boundary (an emulated parent, a rebalance, a
/// flatten's close that took something, on a history core an order held for its release). Set where a book gains one,
/// recomputed by `run_loop.rs`'s `drive_worked_orders`.
pub(crate) const RARE_WORKS_ORDERS: u64 = 1 << 35;
/// The FLAG `releasing`: the one `lower_submit` under way is a held order's release or a modify's replacement.
pub(crate) const RARE_RELEASING: u64 = 1 << 36;
/// The FLAG `multi_account`: two engines of this core share one exchange (`assemble.rs`'s `shares_a_venue`).
pub(crate) const RARE_MULTI_ACCOUNT: u64 = 1 << 37;
/// The FLAG `step_tail_due`: a bar step's end has work (`closing_ids` held, or [`CoreCold::bar_step_due`] marked).
pub(crate) const RARE_STEP_TAIL: u64 = 1 << 38;
/// The FLAG `moment_tail_due`: [`CoreCold::closes_held`] holds something for the moment's end.
pub(crate) const RARE_MOMENT_TAIL: u64 = 1 << 39;
/// The FLAG `tick_conditionals`: the tick lane checks the conditional books (`refresh_tick_conditionals`).
pub(crate) const RARE_TICK_CONDITIONALS: u64 = 1 << 40;
/// The FLAG `execution_reports`: this core journals what its OMS states after each fold.
pub(crate) const RARE_EXECUTION_REPORTS: u64 = 1 << 41;
/// The FLAG `status_tell_pending`: a status or the mount list may have moved since the last tell.
pub(crate) const RARE_STATUS_TELL: u64 = 1 << 42;
/// The FLAG `intake_work`: a moment's intake has work beyond stamping its bar (an input, an unstarted mount, a history
/// run's conversion series but in a segment every answer stands through, `CoreThread::run_intake_steps`, a lowered
/// combo's books to tell the close, a live mount's warm start still due, [`RARE_MOUNT_WARM_DUE`]).
pub(crate) const RARE_INTAKE_WORK: u64 = 1 << 43;
/// The FLAG `row_after_fold`: a fill's attribution row has more to do after its fold (an ownership file, a lot).
pub(crate) const RARE_ROW_AFTER_FOLD: u64 = 1 << 44;
/// The FLAG `assemble_moments`: some venue holds two series or some mount opened an input; never cleared.
pub(crate) const RARE_ASSEMBLE_MOMENTS: u64 = 1 << 45;
/// The FLAG `mount_snap_due`: a mount's policy or budget latch acted, the boundary writes a `Snapshot`.
pub(crate) const RARE_MOUNT_SNAP_DUE: u64 = 1 << 46;
/// The FLAG `any_mount_multi`: some mount declared extra symbols.
pub(crate) const RARE_MOUNT_MULTI: u64 = 1 << 47;
/// The FLAG `drains_late`: every buffered submission takes the drain's last judges (account rules, in-bar facts, a
/// mount still warming, `CoreThread::refresh_drains_late`).
pub(crate) const RARE_DRAINS_LATE: u64 = 1 << 48;
/// The FLAG `any_mount_ref`: some mount declared a leg on a venue other than its own.
pub(crate) const RARE_MOUNT_REF: u64 = 1 << 49;
/// The FLAG `any_mount_budget`: some mount has an ACTIVE budget (`vike_risk::budget::is_active`), or closes for its
/// unmount ([`RARE_UNMOUNT_CLOSES`]): a budget pass has work.
pub(crate) const RARE_MOUNT_BUDGET: u64 = 1 << 50;
/// [`CoreThread::rare`]'s bit for [`CoreCold::pending_modifies`] (modifies a `Snapshot` kept, waiting for their mount
/// or account): a container's, not a flag, and in neither [`RARE_OWED`] nor [`RARE_BOUNDARY`] (a bind or a join resumes
/// them, never a step or a boundary).
pub(crate) const RARE_PENDING_MODIFIES: u64 = 1 << 51;
/// [`CoreThread::rare`]'s bit for [`CoreCold::pending_owners`] (the ledgers and id floors of mounts that have no slot
/// yet): a container's, not a flag, and in neither [`RARE_OWED`] nor [`RARE_BOUNDARY`] (a bind takes a row).
pub(crate) const RARE_PENDING_OWNERS: u64 = 1 << 52;
/// [`CoreThread::rare`]'s bit for [`CoreCold::restore_unread`] (restored orders a pass could not read, said once): a
/// container's, not a flag, and in neither [`RARE_OWED`] nor [`RARE_BOUNDARY`] (only a pass reads it).
pub(crate) const RARE_RESTORE_UNREAD: u64 = 1 << 53;
/// [`CoreThread::rare`]'s bit for [`CoreCold::restored_chain_ends`] (the ended modify-chain records a boot read): a
/// container's, not a flag, and in neither [`RARE_OWED`] nor [`RARE_BOUNDARY`] (only a `Snapshot` and an OTO parent's
/// end read them).
pub(crate) const RARE_RESTORED_CHAIN_ENDS: u64 = 1 << 54;
/// [`CoreThread::rare`]'s fourth gate bit: set while the status cache (`trading_status.rs`) holds an engine or a mount
/// whose status is not `Active`, or an engine a cause blocks (`EngineStatus::blocked`), written by
/// `CoreThread::refresh_status`, the cache's one writer. Clear, with the restart window, the stopped accounts, the
/// declared legs, the HALT file, the mount's latch and the NOT RUNNING rows clear too, the drain's status gate refuses
/// nothing and asks no more (`status_gate.rs`'s `CoreThread::status_denial`).
pub(crate) const RARE_STATUS_NOT_ACTIVE: u64 = 1 << 55;
/// The FLAG `run_close_plain`: a history run's plan held a `fill = "close"` hearer whose step is otherwise plain
/// (`RunPlan::plain_one` but not `RunPlan::plain`, `CoreThread::run_plan`), set for good once one did, as
/// [`RARE_EMULATED_ARMS`] stays set once a book is filed: `fold_run_bar`'s P0 test sends such a run's step out of line
/// (`fold_run_bar_rare`), which reads the plan itself. In neither [`RARE_OWED`] nor [`RARE_BOUNDARY`] (the plan's own
/// `plain` makes the step owed).
pub(crate) const RARE_RUN_CLOSE_PLAIN: u64 = 1 << 56;
/// **The rare work a history run's step OWES past its plain path, as ONE test of [`CoreThread::rare`]**: the bits the
/// run's word (`dispatch.rs`'s `run_shared_owes`, so `run_core_owes` and `run_quote_owes` too) tests, each the gate of
/// the phase or boundary work it names: a fault, a moment a message opened, an armed conditional, a status to tell, a
/// step's and a moment's tail held, an armed timer, a modify in flight, a contingency race, a worked order, a mount's
/// policy or `Snapshot` due. A new rare state a step owes work for is one bit here. NEVER in it (each read on its own by
/// the word that owes it, or by none): the capability bits [`HEARS_ORDER_UPDATES`] and [`DEAF_TO_FILLS`] (set on every
/// mounted core), and the bits set for a WHOLE run or on every live node, with which the test would owe on every step
/// there: [`RARE_INTAKE_WORK`] (from the assembly to the first intake, and for good while a mount reads an input or a
/// history run converts, but for its segments every conversion's answer stands through, or once a combo was lowered),
/// [`RARE_ROW_AFTER_FOLD`] (every node with an ownership file), [`RARE_MULTI_ACCOUNT`], [`RARE_MOUNT_MULTI`],
/// [`RARE_MOUNT_REF`] and [`RARE_ASSEMBLE_MOMENTS`] (the core's shape), [`RARE_MOUNT_BUDGET`] (a run whose mount has an
/// active budget, a bar's word alone), [`RARE_TICK_CONDITIONALS`] and [`RARE_ADMITTED_FANOUT`] (a profile's guard, an
/// admitted symbol's engines: a quote's word alone).
pub(crate) const RARE_OWED: u64 = RARE_FAULT
    | RARE_OPEN_MOMENTS
    | RARE_EMULATED_ARMS
    | RARE_STATUS_TELL
    | RARE_STEP_TAIL
    | RARE_MOMENT_TAIL
    | RARE_TIMERS
    | RARE_MODIFIES
    | RARE_CONTINGENCY_RACES
    | RARE_WORKS_ORDERS
    | RARE_MOUNT_POLICY_DUE
    | RARE_MOUNT_SNAP_DUE;
/// **The bits a boundary's blocks are gated on** (`run_loop.rs`'s `boundary_with`, after its three live-only blocks):
/// an armed timer, a modify in flight, an open moment, a contingency race, a worked order, a journal fence's halt, a
/// mount's policy or `Snapshot` due, a status to tell. The boundary tests them as ONE before it reads any of them.
pub(crate) const RARE_BOUNDARY: u64 = RARE_TIMERS
    | RARE_MODIFIES
    | RARE_OPEN_MOMENTS
    | RARE_CONTINGENCY_RACES
    | RARE_WORKS_ORDERS
    | RARE_JOURNAL_FENCE_HALT
    | RARE_MOUNT_POLICY_DUE
    | RARE_MOUNT_SNAP_DUE
    | RARE_STATUS_TELL;
/// The FLAG `filed_rebalance`: some order's facts carry a rebalance's id (`order_facts.rs`'s `OrderFacts`), set where
/// one is filed (`CoreOrders::file_rebalance`, the one code that writes an id there) and never cleared. The id stays in
/// the facts for the order's whole life, so [`RARE_PLACING_REBALANCE`], clear again once the children are placed, does
/// not cover a fill's read of it.
pub(crate) const RARE_FILED_REBALANCE: u64 = 1 << 57;
/// **The order kinds a fill and an order event fork on, as ONE test of [`CoreThread::rare`]**: a working emulated
/// parent, a filed rebalance child (`hot/order_events.rs`'s `deliver_order_event` and
/// `dispatch_applied_fills_rounds`, each once). Clear, a fill and an event read neither. NOT in it: [`RARE_CONTINGENCY`],
/// the typed fold's own one-bit fork (`ingest.rs`'s `fold_book_in_place`), which no fill or event hook reads; and the
/// fill side's other forks, each on its own bit where it was ([`RARE_RESTORE_FILLED`], [`RARE_PENDING_OWNERS`], a
/// mount-less round's own [`RARE_EMULATED_WORKING`]).
pub(crate) const RARE_ORDER_KINDS: u64 = RARE_EMULATED_WORKING | RARE_FILED_REBALANCE;
/// **The order kinds a quote judges, as ONE test of [`CoreThread::rare`]** (`dispatch.rs`'s `fold_quote`, after its
/// paper books' pump): a paper book's armed stop ([`RARE_EMULATED_ARMS`], which also counts an arm's route and an
/// operator's spent id) and a stop judged on ticks ([`RARE_TICK_CONDITIONALS`]). Clear, a quote fires neither and its
/// hearers step at once.
pub(crate) const RARE_TICK_KINDS: u64 = RARE_TICK_CONDITIONALS | RARE_EMULATED_ARMS;
// a bit set for good owes no step's and no boundary's work, and the fill side's one mask must cover it
const _: () = assert!(
    RARE_FILED_REBALANCE & (RARE_OWED | RARE_BOUNDARY) == 0
        && RARE_ORDER_KINDS & RARE_FILED_REBALANCE != 0
);
/// The FLAG `shares_parked`: a share no strategy runs is PARKED somewhere (decision 0113's verdict 5), a non-zero row
/// of a slot no strategy runs (a tombstone, or a hook panic's emptied slot) or of a pending ledger a hand trade bounds
/// (the file marks it parked, or names its instrument while no mount of the id waits). One writer, `mount_policy.rs`'s
/// `shares_parked_recompute`. The venue-event fold reads it so a liquidation with every mount parked still bounds the
/// park (`dispatch.rs`'s `fold_venue_event`).
pub(crate) const RARE_SHARES_PARKED: u64 = 1 << 58;
// a flag owes no step's and no boundary's work
const _: () = assert!(RARE_SHARES_PARKED & (RARE_OWED | RARE_BOUNDARY) == 0);
/// [`CoreThread::rare`]'s bit for [`CoreCold::unmount_closes`] (the mounts the core closes for their unmount, the
/// operator's stop-and-close): a container's, not a flag, and in neither [`RARE_OWED`] nor [`RARE_BOUNDARY`]: the
/// budget pass offers each close, behind [`RARE_MOUNT_BUDGET`], which is set while one closes.
pub(crate) const RARE_UNMOUNT_CLOSES: u64 = 1 << 59;
const _: () = assert!(RARE_UNMOUNT_CLOSES & (RARE_OWED | RARE_BOUNDARY) == 0);
/// The FLAG `mount_warming`: some row of [`CoreCold::mount_warmups`] is not `0` (a mount still waits on a declared
/// leg's warmup). One writer, `funding.rs`'s `refresh_drains_late`, beside [`RARE_DRAINS_LATE`]: the late judges ask a
/// submission's warmup (`CoreThread::warming_hold`) behind it and the leverage cap's bit in ONE test, so a core whose
/// drains are late for its account rules reads no row for it (`broker_drain.rs`'s `drain_submission_late`).
pub(crate) const RARE_MOUNT_WARMING: u64 = 1 << 60;
const _: () = assert!(RARE_MOUNT_WARMING & (RARE_OWED | RARE_BOUNDARY) == 0);
/// [`CoreThread::rare`]'s bit for [`CoreCold::mount_warm_due`] (live mounts whose WARM START is still due,
/// `cold/warm_start.rs`): a container's, in neither [`RARE_OWED`] nor [`RARE_BOUNDARY`]: a seed of a mount's own series
/// and a moment's intake ask it, never a step or a boundary. Never set on a history core.
pub(crate) const RARE_MOUNT_WARM_DUE: u64 = 1 << 61;
const _: () = assert!(RARE_MOUNT_WARM_DUE & (RARE_OWED | RARE_BOUNDARY) == 0);

/// Where the core's close of a mount it unmounts stands ([`CoreCold::unmount_closes`], the operator's stop-and-close):
/// read by the ONE `match` of `cold/mount_runtime.rs`'s `unmount_close_step`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnmountStage {
    /// Its close is sent, in flight or waiting for its account: offered again at every budget pass.
    Closing,
    /// Nothing of it is in flight and the account's book shows nothing to reduce: said once, and offered again when
    /// the book shows room.
    Stalled,
}

/// A container a [`Rare`] keeps a bit of [`CoreThread::rare`] for: all it must answer is whether it holds anything.
pub(crate) trait RareContainer {
    fn holds_any(&self) -> bool;
}

impl RareContainer for vike_execution::OrderSlotRequests {
    fn holds_any(&self) -> bool {
        !self.is_empty()
    }
}

impl<V> RareContainer for vike_execution::OrderSlotList<V> {
    fn holds_any(&self) -> bool {
        !self.is_empty()
    }
}

impl RareContainer for vike_execution::OrderSlotSet {
    fn holds_any(&self) -> bool {
        !self.is_empty()
    }
}

impl<T> RareContainer for Vec<T> {
    fn holds_any(&self) -> bool {
        !self.is_empty()
    }
}

impl<T> RareContainer for VecDeque<T> {
    fn holds_any(&self) -> bool {
        !self.is_empty()
    }
}

impl<T> RareContainer for Option<T> {
    fn holds_any(&self) -> bool {
        self.is_some()
    }
}

/// Sets a FLAG bit of [`CoreThread::rare`] (`RARE_WORKS_ORDERS` to `RARE_MOUNT_BUDGET`, `RARE_SHARES_PARKED`, `RARE_MOUNT_WARMING`) to `on`: the one writer of a
/// flag's computed value (a literal one is `|=` or `&= !`).
pub(crate) fn set_rare_flag(rare: &mut u64, bit: u64, on: bool) {
    if on {
        *rare |= bit;
    } else {
        *rare &= !bit;
    }
}

impl<V> RareContainer for vike_execution::OrderKeyEntries<V> {
    fn holds_any(&self) -> bool {
        !self.is_empty()
    }
}

impl RareContainer for ContingencyCoreBook {
    fn holds_any(&self) -> bool {
        !self.is_empty()
    }
}

impl<T> RareContainer for TimerWheel<T> {
    fn holds_any(&self) -> bool {
        !self.is_empty()
    }
}

impl<K, V, S> RareContainer for std::collections::HashMap<K, V, S> {
    fn holds_any(&self) -> bool {
        !self.is_empty()
    }
}

impl<T> RareContainer for MountTable<T> {
    fn holds_any(&self) -> bool {
        self.rows.iter().any(Option::is_some)
    }
}

/// [`CoreCold::mount_budget`]'s container: each mount slot's resolved [`MountBudget`], parallel to `mounts`. What it
/// holds for [`RARE_MOUNT_LEVERAGE_CAP`] is a slot whose budget caps its leverage, not a slot with a budget.
#[derive(Default)]
pub(crate) struct MountBudgets(pub(crate) Vec<Option<MountBudget>>);

impl std::ops::Deref for MountBudgets {
    type Target = Vec<Option<MountBudget>>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl RareContainer for MountBudgets {
    fn holds_any(&self) -> bool {
        self.0.iter().flatten().any(|b| b.max_leverage.is_some())
    }
}

/// [`CoreCold::emulated`]: the emulated-order book with its TWO bits of [`CoreThread::rare`], [`RARE_EMULATED_ARMS`]
/// and [`RARE_EMULATED_WORKING`], [`Rare`]'s twin for a container with two lengths. Read through `Deref`; CHANGED only
/// through [`Self::with`], which sets both bits from what the book holds afterwards.
#[derive(Default)]
pub(crate) struct RareEmulation(crate::emulator::OrderEmulationBook);

impl std::ops::Deref for RareEmulation {
    type Target = crate::emulator::OrderEmulationBook;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl RareEmulation {
    /// The two bits the book holds: its arm side (a filed book, an arm's route, a spent operator's id: each a store
    /// `CoreThread::core_holds_any` asks) and its working parents.
    fn bits(&self) -> u64 {
        let e = &self.0;
        let arms = !e.order_emulation_arms.is_empty()
            || !e.cond_engine.is_empty()
            || !e.spent_order_client_ids.is_empty();
        (if arms { RARE_EMULATED_ARMS } else { 0 })
            | (if e.working.is_empty() { 0 } else { RARE_EMULATED_WORKING })
    }

    /// The one door that changes the book: `change` runs on it, then `rare` gets each of its two bits exactly when that
    /// side holds anything.
    #[inline]
    pub(crate) fn with<R>(
        &mut self,
        rare: &mut u64,
        change: impl FnOnce(&mut crate::emulator::OrderEmulationBook) -> R,
    ) -> R {
        let out = change(&mut self.0);
        *rare = (*rare & !(RARE_EMULATED_ARMS | RARE_EMULATED_WORKING)) | self.bits();
        out
    }

    /// Whether `rare`'s two bits say what the book holds (the invariant `debug_check_rare` asserts). Built where its
    /// one caller is: a release build has no `debug_check_rare`.
    #[cfg(debug_assertions)]
    pub(crate) fn agrees(&self, rare: u64) -> bool {
        rare & (RARE_EMULATED_ARMS | RARE_EMULATED_WORKING) == self.bits()
    }

    /// One working parent, edited in place: no parent comes or goes, so the bits stand.
    pub(crate) fn working_mut(
        &mut self,
        parent: vike_execution::OrderCoreId,
    ) -> Option<&mut crate::emulator::OrderEmulation> {
        self.0.working.get_mut(parent)
    }

    /// The filed books, each edited in place: no book is filed or taken out, so the bits stand.
    pub(crate) fn books_mut(
        &mut self,
    ) -> impl Iterator<Item = (&vike_model::InstrumentKey, &mut crate::emulator::ConditionalArms)>
    {
        self.0.order_emulation_arms.iter_mut()
    }

    /// `key`'s filed book (`crate::emulator::armed_book_mut`), edited in place: the bits stand.
    /// `#[inline]`, as `armed_book_mut` is and for its reason: with that one pinned, this one was left out of line.
    /// How often: as `armed_book_mut`, once per closed bar while a conditional is armed.
    #[inline]
    pub(crate) fn book_mut(
        &mut self,
        key: vike_model::InstrumentKey,
    ) -> Option<&mut crate::emulator::ConditionalArms> {
        crate::emulator::armed_book_mut(&mut self.0.order_emulation_arms, key)
    }

    /// [`Self::book_mut`] with the arms' routes beside it, which the tick lanes read as they judge: the bits stand.
    pub(crate) fn book_and_routes_mut(
        &mut self,
        key: vike_model::InstrumentKey,
    ) -> Option<(
        &mut crate::emulator::ConditionalArms,
        &vike_execution::OrderKeyMap<crate::emulator::OrderEmulationArmRoute>,
    )> {
        let e = &mut self.0;
        crate::emulator::armed_book_mut(&mut e.order_emulation_arms, key)
            .map(|b| (b, &e.cond_engine))
    }

    /// [`Self::book_mut`] with the core's list of a closed bar's fires beside it (`OrderEmulationBook::fired`, empty
    /// between bars), which the bar's judge pushes onto: no book is filed or taken out, so the bits stand.
    /// How often: as [`Self::book_mut`], once per closed bar while a conditional is armed.
    #[inline]
    pub(crate) fn book_and_fired_mut(
        &mut self,
        key: vike_model::InstrumentKey,
    ) -> Option<(
        &mut crate::emulator::ConditionalArms,
        &mut Vec<crate::emulator::OrderEmulationFire>,
    )> {
        let e = &mut self.0;
        crate::emulator::armed_book_mut(&mut e.order_emulation_arms, key).map(|b| (b, &mut e.fired))
    }

    /// The fires' list handed back EMPTIED once a closed bar's fires are submitted, its room kept for the next bar
    /// that fires (`OrderEmulationBook::fired`); it carries no bit, so the bits stand.
    /// How often: once per closed bar on which some conditional fired; never on a bar that fires none.
    pub(crate) fn fired_kept(&mut self, mut fired: Vec<crate::emulator::OrderEmulationFire>) {
        fired.clear();
        self.0.fired = fired;
    }

    /// One arm's route, edited in place: no route comes or goes, so the bits stand.
    pub(crate) fn route_mut(
        &mut self,
        arm: OrderIdKey,
    ) -> Option<&mut crate::emulator::OrderEmulationArmRoute> {
        self.0.cond_engine.get_mut(arm)
    }
}

/// [`CoreCold::restored_orders`]: each restored order's ownership line beside its step, by its KEY, with the THREE bits of [`CoreThread::rare`], one per class of
/// step (`OrderStageRestore::matched`: [`RARE_RESTORED_ORDERS`], [`RARE_RESTORE_FILLED`], [`RARE_OPERATOR_STOPS`]),
/// [`RareEmulation`]'s twin. Read through `Deref`; CHANGED only through [`Self::with`], the in-place edits of a step
/// too, which sets the three bits from one walk of the store afterwards.
#[derive(Default)]
pub(crate) struct RareRestore(
    vike_execution::OrderKeyEntries<(
        vike_execution::order_owners::OrderOwnerEntry,
        restore::OrderStageRestore,
    )>,
);

impl std::ops::Deref for RareRestore {
    type Target = vike_execution::OrderKeyEntries<(
        vike_execution::order_owners::OrderOwnerEntry,
        restore::OrderStageRestore,
    )>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl RareRestore {
    /// The bits the store holds: each entry's class. Out of line: the walk is the restore's alone.
    #[inline(never)]
    fn bits(&self) -> u64 {
        self.0.values().fold(0, |bits, (_, stage)| bits | stage.matched())
    }

    /// The one door that changes the store: `change` runs on it, then `rare` gets each of its three bits exactly when
    /// an entry of that class is left.
    pub(crate) fn with<R>(
        &mut self,
        rare: &mut u64,
        change: impl FnOnce(
            &mut vike_execution::OrderKeyEntries<(
                vike_execution::order_owners::OrderOwnerEntry,
                restore::OrderStageRestore,
            )>,
        ) -> R,
    ) -> R {
        let out = change(&mut self.0);
        *rare = (*rare & !(RARE_RESTORED_ORDERS | RARE_RESTORE_FILLED | RARE_OPERATOR_STOPS))
            | self.bits();
        out
    }

    /// Whether `rare`'s three bits say what the store holds (the invariant `debug_check_rare` asserts).
    #[cfg(any(debug_assertions, test))]
    pub(crate) fn agrees(&self, rare: u64) -> bool {
        rare & (RARE_RESTORED_ORDERS | RARE_RESTORE_FILLED | RARE_OPERATOR_STOPS) == self.bits()
    }
}

/// A rare container on [`CoreCold`] and its bit `BIT` of [`CoreThread::rare`]. Read through `Deref`; CHANGED only through
/// [`Self::with`], which sets the bit to whether it holds anything afterwards, so no insert or remove site can leave
/// the bit wrong (there is no `DerefMut`).
#[derive(Default)]
pub(crate) struct Rare<T, const BIT: u64>(T);

impl<T, const BIT: u64> std::ops::Deref for Rare<T, BIT> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: RareContainer, const BIT: u64> Rare<T, BIT> {
    /// A container made empty by its own constructor (one with no `Default`), so its bit starts clear.
    pub(crate) fn empty(container: T) -> Self {
        debug_assert!(!container.holds_any(), "a rare container starts empty");
        Rare(container)
    }

    /// The one door that changes the container: `change` runs on it, then `rare` gets `BIT` exactly when it holds
    /// anything.
    #[inline]
    pub(crate) fn with<R>(&mut self, rare: &mut u64, change: impl FnOnce(&mut T) -> R) -> R {
        let out = change(&mut self.0);
        if self.0.holds_any() {
            *rare |= BIT;
        } else {
            *rare &= !BIT;
        }
        out
    }

    /// Whether `rare`'s `BIT` says what the container holds (the invariant `debug_check_rare` asserts). Built where
    /// its callers are: `debug_check_rare` and the rare word's unit tests, so a release build of the crate alone has
    /// none.
    #[cfg(any(debug_assertions, test))]
    pub(crate) fn agrees(&self, rare: u64) -> bool {
        (rare & BIT != 0) == self.0.holds_any()
    }
}

impl<const BIT: u64> Rare<vike_execution::OrderSlotRequests, BIT> {
    /// One held request, edited in place: no entry comes or goes, so the bit stands.
    pub(crate) fn get_mut(&mut self, id: vike_execution::OrderCoreId) -> Option<&mut OrderRequest> {
        self.0.get_mut(id)
    }
}

impl<V, const BIT: u64> Rare<vike_execution::OrderSlotList<V>, BIT> {
    /// One kept value, edited in place: no entry comes or goes, so the bit stands.
    pub(crate) fn get_mut(&mut self, id: vike_execution::OrderCoreId) -> Option<&mut V> {
        self.0.get_mut(id)
    }
}

impl<T, const BIT: u64> Rare<Option<T>, BIT> {
    /// The value, edited in place: it neither comes nor goes, so the bit stands.
    pub(crate) fn get_mut(&mut self) -> Option<&mut T> {
        self.0.as_mut()
    }
}

impl<T, const BIT: u64> Rare<Vec<T>, BIT> {
    /// The entries, edited in place: a slice cannot grow or shrink, so the bit stands.
    pub(crate) fn as_mut_slice(&mut self) -> &mut [T] {
        &mut self.0
    }
}

impl<T, const BIT: u64> Rare<VecDeque<T>, BIT> {
    /// The entries, oldest first, edited in place: an iterator cannot grow or shrink the ring, so the bit stands.
    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.0.iter_mut()
    }
}

impl<const BIT: u64> Rare<super::inputs::MountInputBook, BIT> {
    /// Every slot that reads inputs, by its index, its inputs edited in place: no slot comes or goes, so the bit stands.
    pub(crate) fn slots_mut(&mut self) -> impl Iterator<Item = (usize, &mut MountInputs)> {
        self.0.slots.iter_mut().enumerate().filter_map(|(m, mi)| Some((m, mi.as_mut()?)))
    }

    /// Slot `m`'s inputs, edited in place: the bit stands.
    pub(crate) fn slot_mut(&mut self, m: usize) -> Option<&mut MountInputs> {
        self.0.slots.get_mut(m)?.as_mut()
    }
}

impl<C: ExecutionClient> CoreThread<C> {
    /// Mount `m`'s own instrument ([`CoreCold::mount_vs`]), out of line: a fold function asks this instead of naming the
    /// cold field, which would cost it spills on every call (`crates/vike-core/CLAUDE.md`'s "Layout: read this before
    /// adding a file"). Asked only past a multi-leg guard, which no single-instrument mount passes.
    #[inline(never)]
    pub(crate) fn mount_v(&self, m: usize) -> vike_model::InstrumentKey {
        self.cold.mount_vs[m]
    }

    /// Whether the core is in its safe state ([`CoreCold::fault`] holds its fault): one test of [`RARE_FAULT`], what a
    /// history run's step asks (`crate::history::CoreStepper`'s `run_one`).
    pub(crate) fn faulted(&self) -> bool {
        self.rare & RARE_FAULT != 0
    }

    /// [`Self::rare`]'s invariant: each bit is set exactly while its container holds anything, and every restored order
    /// waiting for its mount has that mount's pending row. Asserted at the drain boundary.
    #[cfg(debug_assertions)]
    pub(crate) fn debug_check_rare(&self) {
        let cold = &self.cold;
        debug_assert!(
            cold.held_orders.agrees(self.rare),
            "rare: held_orders bit {:#06b}",
            self.rare
        );
        debug_assert!(
            cold.held_releases.agrees(self.rare),
            "rare: held_releases bit {:#06b}",
            self.rare
        );
        debug_assert!(
            cold.liquidation_order_client_ids.agrees(self.rare),
            "rare: liquidation bit {:#06b}",
            self.rare
        );
        debug_assert!(
            cold.paper_book_engines.agrees(self.rare),
            "rare: paper books bit {:#06b}",
            self.rare
        );
        debug_assert!(cold.fault.agrees(self.rare), "rare: fault bit {:#x}", self.rare);
        debug_assert!(cold.journal.agrees(self.rare), "rare: journal bit {:#x}", self.rare);
        debug_assert!(
            cold.journal_fence_halt.agrees(self.rare),
            "rare: journal fence halt bit {:#x}",
            self.rare
        );
        debug_assert!(
            cold.order_owners.agrees(self.rare),
            "rare: order owners bit {:#x}",
            self.rare
        );
        debug_assert!(
            cold.closed_archive.agrees(self.rare),
            "rare: closed archive bit {:#x}",
            self.rare
        );
        debug_assert!(cold.deadman.agrees(self.rare), "rare: deadman bit {:#x}", self.rare);
        debug_assert!(cold.closing_ids.agrees(self.rare), "rare: closing ids bit {:#x}", self.rare);
        debug_assert!(
            cold.unmount_closes.agrees(self.rare),
            "rare: unmount closes bit {:#x}",
            self.rare
        );
        debug_assert!(
            cold.order_client_id_successor.agrees(self.rare),
            "rare: successor bit {:#x}",
            self.rare
        );
        debug_assert!(
            cold.placing_rebalance.agrees(self.rare),
            "rare: placing rebalance bit {:#x}",
            self.rare
        );
        // a restored order waits for its mount exactly while that mount has a row (`restore.rs`'s `restored_in_order`
        // reads it so), and a mount that has a slot has none: its bind took the row
        debug_assert!(
            cold.pending_owners.keys().all(|m| self.hot.mount_ids.position(m).is_none()),
            "rare: a mounted slot's mount still has a pending row"
        );
        debug_assert_eq!(
            self.rare & RARE_FIRST_PASS_OWED != 0,
            self.hot.status.engines.iter().any(|e| e.first_pass_owed),
            "rare: first-pass bit {:#06b}",
            self.rare
        );
        // the status gate's bit, against the cache it stands for (a cache write past `refresh_status` fails here)
        let active = |s: vike_model::TradingStatus| s.state() == vike_model::TradingState::Active;
        debug_assert_eq!(
            self.rare & RARE_STATUS_NOT_ACTIVE != 0,
            self.hot.status.engines.iter().any(|e| !active(e.status) || e.blocked.is_some())
                || !self.hot.status.mounts.iter().copied().all(active),
            "rare: status-not-active bit {:#x}",
            self.rare
        );
        self.debug_check_rare_lists();
        self.debug_check_rare_flags();
    }

    /// Every container's bit from 14 up against its container (`RARE_RESTORED_ORDERS` to `RARE_MOUNT_LEVERAGE_CAP`, and
    /// `RARE_PENDING_MODIFIES` to `RARE_RESTORED_CHAIN_ENDS` past the flags; the restored orders' three at once, bit 2
    /// with them; the emulated book's two at once; the `Option`s' bits are asserted above).
    #[cfg(debug_assertions)]
    fn debug_check_rare_lists(&self) {
        let cold = &self.cold;
        let lists = [
            (cold.restored_orders.agrees(self.rare), "restored orders (their three classes)"),
            (cold.contingency.agrees(self.rare), "contingency"),
            (cold.emulated.agrees(self.rare), "emulated (arms and working)"),
            (cold.timers.agrees(self.rare), "timers"),
            (cold.data_delays.agrees(self.rare), "data delays"),
            (cold.mount_budget.agrees(self.rare), "mount leverage cap"),
            (cold.fired_stops.agrees(self.rare), "fired stops"),
            (cold.modifies.agrees(self.rare), "modifies"),
            (cold.pending_modifies.agrees(self.rare), "pending modifies"),
            (cold.pending_owners.agrees(self.rare), "pending owners"),
            (cold.restore_unread.agrees(self.rare), "restore unread"),
            (cold.restored_chain_ends.agrees(self.rare), "restored chain ends"),
            (cold.contingency_races.agrees(self.rare), "contingency races"),
            (cold.open_moments.agrees(self.rare), "open moments"),
            (cold.inputs.agrees(self.rare), "inputs"),
            (cold.mount_policy_due.agrees(self.rare), "mount policy due"),
            (cold.mount_warm_due.agrees(self.rare), "mount warm due"),
            (cold.retired_engines.agrees(self.rare), "retired engines"),
            (cold.placeholders.agrees(self.rare), "placeholders"),
            (cold.admitted_fanout.agrees(self.rare), "admitted fan-out"),
        ];
        for (agrees, name) in lists {
            debug_assert!(agrees, "rare: the {name} bit {:#x}", self.rare);
        }
    }

    /// The derivable FLAG bits against what they are derived from: each set while its fact holds. A flag may stay set
    /// past its fact until the one recompute that clears it (an unmount clears its legs before `recompute_mount_gates`),
    /// so only that way is asserted. Not derived here: `RARE_MULTI_ACCOUNT` (a restore test pushes a second engine by
    /// hand, `tests/restore/fills_while_down.rs`), `RARE_MOUNT_REF` (below), `RARE_TICK_CONDITIONALS` (`cold/closes.rs`'s
    /// `put_back` re-files an arm without its raise, fixed apart), and the transient or event-set `RARE_RELEASING`,
    /// `RARE_DRAINS_LATE`, `RARE_STATUS_TELL`, `RARE_MOUNT_SNAP_DUE` and `RARE_EXECUTION_REPORTS`, no field's.
    #[cfg(debug_assertions)]
    fn debug_check_rare_flags(&self) {
        let keys = !self.cold.inputs.keys.is_empty();
        let facts = [
            (
                RARE_WORKS_ORDERS,
                !self.cold.emulated.working.is_empty()
                    || !self.cold.rebalances.is_empty()
                    || !self.cold.takes.is_empty(),
                "works orders",
            ),
            (
                RARE_STEP_TAIL,
                self.cold.closing_ids.is_some() || self.cold.bar_step_due.is_some(),
                "step tail",
            ),
            (RARE_MOMENT_TAIL, !self.cold.closes_held.is_empty(), "moment tail"),
            (
                RARE_INTAKE_WORK,
                keys || self.cold.mounts_unstarted
                    || (!self.cold.conversions.is_empty() && !self.cold.conversions_steady)
                    || self.cold.combos_lowered
                    || !self.cold.mount_warm_due.is_empty(),
                "intake work",
            ),
            // its lot half (`rebuild_leg_values`) has no field of its own
            (RARE_ROW_AFTER_FOLD, self.cold.order_owners.is_some(), "row after fold"),
            (RARE_ASSEMBLE_MOMENTS, keys, "assemble moments"),
            (RARE_MOUNT_MULTI, self.hot.mount_symbols.iter().any(|v| !v.is_empty()), "mount multi"),
            (RARE_MOUNT_WARMING, self.cold.mount_warmups.iter().any(|&w| w > 0), "mount warming"),
            (
                RARE_MOUNT_BUDGET,
                self.cold.mount_budget.iter().flatten().any(vike_risk::budget::is_active)
                    || !self.cold.unmount_closes.is_empty(),
                "mount budget",
            ),
            // a walk of the facts, asked only while the bit is clear and under `debug_check_order_ids`' cap
            (
                RARE_FILED_REBALANCE,
                self.rare & RARE_FILED_REBALANCE == 0
                    && self.hot.orders.len() <= 512
                    && self
                        .hot
                        .orders
                        .ids()
                        .into_iter()
                        .any(|o| self.hot.orders.get(o).is_some_and(|f| f.rebalance().is_some())),
                "filed rebalance",
            ),
            // not `RARE_MOUNT_REF`: a test that hands a mount a leg by hand raises `RARE_MOUNT_MULTI` alone
            // (`drain_status.rs`'s named-leg test), and the reference lane it would open is not that test's
        ];
        for (bit, fact, name) in facts {
            debug_assert!(
                !fact || self.rare & bit != 0,
                "rare: the {name} flag is clear while its fact holds"
            );
        }
    }
}

/// The HOT half of [`CoreThread`] (`CoreThread::hot`): every field a usual run's fold reads or writes per bar,
/// step, quote, order or fill (`crates/vike-core/CLAUDE.md`'s "Hot and cold: where a field or a state goes").
pub(crate) struct CoreHot<C: ExecutionClient> {
    pub(crate) engine: Engine<C>,
    pub(crate) bus: EventBus,
    pub(crate) config: CoreConfig,
    pub(crate) market: Arc<MarketConflation>,
    /// The bounded recent-events ring, held RENDERED: each line is formatted ON the per-message
    /// fold at push (`crates/vike-core/src/runtime/cold/ring.rs`'s `note_event`) and stored as an
    /// `Arc<str>`, so `snapshot::build` clones one refcount per entry and formats nothing. Perf
    /// audit finding #2 (#887) had held it un-rendered for a render at publish; #896 reversed that,
    /// because publish also runs on every idle transition — per event on a sporadic feed (see
    /// [`crate::runtime::cold::recent`]).
    pub(crate) recent: VecDeque<std::sync::Arc<str>>,
    /// Raised by an engine's journal fence that answered `vike_execution::JournalCannotWrite` (`journal_send_fence`,
    /// shared with every engine's); the drain boundary halts the node on it (`halt_for_unwritable_journal`).
    pub(crate) journal_refused: Arc<std::sync::atomic::AtomicBool>,
    /// Something but a price moved since the last publish: the idle core publishes at once (`run_loop.rs`).
    pub(crate) dirty: bool,
    /// Only PRICES moved since the last publish (a tick, a mark or a top of a pair whose price moves a published figure,
    /// `tick_rows.rs`' `PricedPairs`): the core publishes them on the `CoreConfig::snapshot_interval` cadence, at most
    /// that long after the first, never per idle moment (owner «do», 2026-12-16). Every publish clears it with `dirty`.
    pub(crate) prices_moved: bool,
    /// the core-owned bar cache (plan §1 "Cache write BEFORE dispatch"); snapshots share
    /// the closed series by Arc — R7 strategies read this same cache deterministically. A series' index is
    /// its id (`runtime/series.rs`'s module doc: filed once, never removed).
    pub(crate) bars: indexmap::IndexMap<
        SeriesKey,
        CoreSeries,
        std::hash::BuildHasherDefault<vike_marketdata::WordHash>,
    >,
    /// order-client-id generator for the mounted strategy's orders
    pub(crate) order_client_id_gen: vike_model::orders::client_id::OrderClientIdGenerator,
    /// **One order client id MINTING PLAN per engine** (decision 0270), at the routing index (`engine` is 0,
    /// `extra_engines[i]` is `i + 1`): the shape and account code that engine's ids carry, chosen ONCE when the
    /// core is assembled (`assemble_core`) or an engine appended (`account_change.rs`'s `add_engine_hot`), so a
    /// mint reads no venue (the HFT rule). One generator ([`Self::order_client_id_gen`]) serves every plan: one session, one
    /// sequence, only the render differs. Core-local, never snapped: a replay core rebuilds it from its engines.
    pub(crate) order_client_id_plans: Vec<vike_model::orders::client_id::OrderClientIdPlan>,
    /// The session rows a live core's keyed mint reads (`CoreThread::mint_row`, decision 0317): one per (engine, source,
    /// strategy), so a mint hashes no prefix. Core-local, never snapped.
    pub(crate) mint_rows: super::order_client_id_labels::MintRows,
    /// Whether the primary's orders need an `order_client_id_venue` row (its route key is not its venue), kept since
    /// assembly and read by `CoreThread::order_client_id_row_needed` (`submit_facts.rs`).
    pub(crate) primary_needs_row: bool,
    /// Per mount slot, parallel to `mounts`: its mount's strategy code (`Mount::order_client_id_code`, `NONE` for a mount
    /// nobody gave one), read by `CoreThread::order_client_id_who` while a mount holds the slot (`submit_facts.rs`).
    pub(crate) mount_order_client_id_codes:
        Vec<vike_model::orders::client_id::OrderClientIdStrategyCode>,
    /// The MOUNT a core-made order belongs to when it is not lowered on the mount's own route (decision 0270's
    /// `S`): a strategy's conditional fire, core-held stop included, lowers on its arm's engine. Set by
    /// `strategy_drive/conditionals.rs`'s `release_fired` around its one submit, read by `order_client_id_labels.rs`'s
    /// `order_client_id_who`, cleared after. Transient, never snapped.
    pub(crate) order_client_id_owner: Option<usize>,
    /// Phase D: every strategy mount (config.strategy + extra_mounts); Option per slot
    /// for the take/replace dance around strategy calls, each BOXED so that dance moves a pointer, not the
    /// ~200-byte mount, twice a hook
    pub(crate) mounts: Vec<Option<Box<Mount>>>,
    /// Portfolio-observer PR-4 T2: each mount's deterministic id
    /// ([`vike_model::mount_id_with`]), same length and index alignment as `mounts`,
    /// computed once in `assemble_core`. Read by the `run()` teardown's save-on-stop (gated on
    /// [`CoreConfig::state_dir`]) so it never recomputes the id from a possibly-taken (`None`)
    /// mount slot.
    pub(crate) mount_ids: MountIds,
    /// Portfolio-observer PR-4 T5: each mount's [`MountState`], same length and index alignment
    /// as `mounts` (computed once in `assemble_core`, never resized after). All `Ready` forever
    /// when [`CoreConfig::readiness_gate`] is off (the default); seeded `Pending` when it is on,
    /// flipped to `Ready` one-way by [`CoreThread::maintain_mount_readiness`]. Read by
    /// [`CoreThread::drain_broker`] (the discard gate) and [`CoreThread::mount_views`] (the snapshot view).
    pub(crate) mount_states: Vec<MountState>,
    /// The HELD legs the book dropped while a mount's intent was being lowered, each with the cause its mount is
    /// told (`cold/contingency.rs`'s `tell_held_leg_dropped`): `Some` only inside
    /// [`CoreThread::lower_strategy_intent`], whose ids are attributed to the mount only once the lowering returns, so
    /// a leg is told after its own list is attributed and a leg no mount minted is told nobody. Core-local.
    pub(crate) held_legs_dropped: Option<Vec<(OrderRequest, vike_model::events::CancelCause)>>,
    /// The empty list the last lowering that dropped no held leg handed back, lent as the next one's
    /// [`Self::held_legs_dropped`], so a lowering neither builds nor drops one. Core-local, transient.
    pub(crate) held_legs_spare: Option<Vec<(OrderRequest, vike_model::events::CancelCause)>>,
    /// Cross-venue: additional (seed_cash, engine) pairs, one per extra venue. Empty
    /// (spawn_core default) = single-venue behavior, byte-identical. Index 0 in routing
    /// terms is the primary `engine`; extra i is routing index i+1.
    pub(crate) extra_engines: Vec<(f64, Engine<C>)>,
    /// **Does a running engine of this core state the `paper` tier?** Set where the engine set changes
    /// (assembly, an account added or stopped: [`CoreThread::refresh_paper_engines`]). The funding-rate lane reads it
    /// first, so a node with no paper engine (every live node) does no work per funding observation.
    pub(crate) any_paper_engine: bool,
    /// `true` while a moment's strategies step and its close fills fold (P6 and P7): [`CoreThread::broker_equity`] and
    /// the moment's bar steps then share each account's strategy equity while nothing wrote it (the engine keeps it
    /// with its key, `vike_execution::Engine::shared_equity_kept`, opened by [`CoreThread::moment_equity_open`]), and
    /// compute it afresh everywhere else.
    pub(crate) moment_equity_on: bool,
    /// The number of the moment whose steps share one strategy equity per account, moved as each one's steps begin
    /// ([`CoreThread::moment_equity_open`]): the first word of the key an engine keeps that equity under
    /// (`vike_execution::Engine::shared_equity_kept`), so an earlier moment's figure never answers. Core-local, never
    /// snapped.
    pub(crate) moment_equity_gen: u64,
    /// The strategy equity the last bar step that buffered something was lent, with its engine and key (`plan_gen`,
    /// `Account::valuation_writes`, the clock `CoreThread::equity_clock` reads); `None` when its strategy asked none:
    /// its order events' deliveries in the SAME fold reuse it while the key stands (`CoreThread::kept_step_equity`),
    /// and so does the moment's cache
    /// (`CoreThread::broker_equity_shared`). `None` outside the fold that stepped (`fold_guarded` drops it at its end,
    /// `fold_held` before another moment's closing prices). Core-local, never snapped.
    pub(crate) step_equity: Option<(usize, (u64, u64, i64), f64)>,
    /// **The trading-status cache** (decision 0305): one folded status per engine and per mount, recomputed only at
    /// a transition (`runtime/cold/trading_status.rs`'s module doc lists its writers). Core-local, NOT serialized and NOT
    /// state-hashed, like [`CoreCold::node_floor`]; nothing in it ever writes an engine's `trading_state`.
    pub(crate) status: super::trading_status::StatusBook,
    /// Which registry orders each publish carries (`crate::snapshot::OrderWindows`): the open ones and those that
    /// ended within `crate::snapshot::ENDED_ORDER_PUBLISH_MS` of the core clock, which `dispatch` hands it per message.
    /// Publish-only; the registries keep every order.
    pub(crate) order_windows: crate::snapshot::OrderWindows,
    /// Per-mount fill ATTRIBUTION ledger (steal/core-per-mount-budget), parallel to `mounts` (same
    /// index), folded from attributed fills off the hot fold — see [`MountAttribution`]. All-zero
    /// for a mount that has never filled.
    pub(crate) mount_attribution: Vec<MountAttribution>,
    /// **Every order the core numbered, by number** (`runtime/order_facts.rs`'s module doc is the contract): the core's
    /// one copy of its order client id and its per-order facts, which replaced four maps keyed by that string. Its
    /// `mount` is the order client id -> mount index written through [`CoreThread::own_order_client_id`] for every order a
    /// mount's strategy mints (a submit, a fired stop, a budget-latch flatten), so a mount's fills AND resting orders
    /// are attributable back to it; it survives a restart through [`CoreCold::order_owners`], keyed by mount ID. Its `row`
    /// is the routing index written at submit time (order-LIFECYCLE events carry no venue field, so replies route back
    /// by it; miss = primary), read only through [`CoreThread::engine_of_order_key`]. Its `strategy_id` is the id its
    /// mount's strategy holds for it (decision 0313), and the id index files it by `(mount index, id)` from its mint to
    /// its terminal, so a strategy's `modify(id, ..)` or `cancel(id)` reaches the one order the id names (multi-mount
    /// correctness, bug A: two mounts' id 1 on one (venue, symbol) are two orders). Runtime-only: never persisted,
    /// published or hashed. BOUNDED by [`Self::order_client_id_terminal`], which frees an order's facts once it has been
    /// terminal for [`ORDER_CLIENT_ID_PRUNE_LINGER_MS`].
    pub(crate) orders: crate::runtime::order_facts::CoreOrders,
    /// **Each mount slot's counter of the ids its strategy's placing verbs mint** (decision 0313; parallel to
    /// [`Self::mounts`]): lent into the slot's broker for a hook (`lend_broker`, `ready_mount_broker`) and taken back at
    /// its drain (`drain_broker`), so the n-th order a strategy places is id n, as on the simulator, and an id is never
    /// handed out twice. The core mints from it too, between hooks: a rebalance's leg it sends nothing on and a
    /// restored order whose ownership line names no id; so a hook raises it past the ids its strategy spent that the
    /// core never took (`LiveBroker::spend_order_ids_through`). A boot resumes it above every id the ownership file
    /// names for the mount (its `oid` and its floor record), a runtime mount at its bind. Core-local, never journaled.
    pub(crate) mount_order_ids: Vec<vike_model::OrderStrategyIds>,
    /// The numbers of the orders the strategy lowering in progress produced, one per order client id it returns and in
    /// its order (`None` for an order it did not number): what lets `lower_strategy_intent` own them by number. `Some`
    /// only inside that lowering (taken and restored around it, as `held_legs_dropped` is). Transient, never snapped.
    pub(crate) lowered: Option<Vec<Option<vike_execution::OrderCoreId>>>,
    /// The numbers of the orders the last `lower_strategy_intent` returned, in its order. Overwritten by every strategy
    /// lowering. Transient, never snapped.
    pub(crate) last_lowered: Vec<Option<vike_execution::OrderCoreId>>,
    /// Set by a drain's submit that reads its order back by number only (`drain_submission`, when no ownership
    /// line needs the name), taken by the next `lower_submit`: an order it sends and numbers returns
    /// no name, its number on [`Self::lowered`]. Transient, never snapped.
    pub(crate) submit_by_number: bool,
    /// The strategy id of the order a mount's lowering in progress places (`lower_strategy_intent`, around its
    /// lowering) and of a fire of an arm a placing verb made (`release_fired`): an arm the lowering makes remembers it
    /// (`OrderEmulationArmRoute::id`), so every order its fire releases is filed under the id the strategy holds.
    /// `None` outside, and for an inherent verb's order. Transient, never snapped.
    pub(crate) placing_id: Option<vike_model::OrderStrategyId>,
    /// The typed `(venue, symbol)` of the order a drain's submit lowers now (`drain_submission`, converted once
    /// where the strategy's text entered), taken by the next `lower_submit`: the same values as the request's own typed
    /// fields, which its route, its mint's intent, the gate's position read and its registry handle read. Set and cleared around
    /// that one lowering, as [`Self::submit_by_number`]. Transient, never snapped.
    pub(crate) submit_names: Option<(vike_model::Venue, vike_marketdata::Symbol)>,
    /// The box a drained submit's request came back in once an engine's registry took the order
    /// (`Engine::submit_order_owned`, a PLAIN order's `Engine::submit_order_owned_plain`): the drain's next submit is
    /// written into it (`drain_submission`), so a submit allocates no request. `None` until the
    /// first is sent. Transient, never snapped.
    pub(crate) spare_request: Option<Box<OrderRequest>>,
    /// The spare buffers the engines' captured outcomes are swapped into (`dispatch_order_events`,
    /// `dispatch_applied_fills_pending`), so a message that brings an outcome allocates none. Empty between uses.
    pub(crate) spare_order_events: Vec<vike_execution::execution_engine::OrderEventOut>,
    /// The batch of order events a pump holds while it carries an end (a terminal event), until its fills are delivered
    /// (`dispatch_applied_fills_pending`: a fill reaches `on_fill` before its order's end), pooled as the buffers
    /// above. Empty between pumps.
    pub(crate) spare_order_ends: Vec<vike_execution::execution_engine::OrderEventOut>,
    pub(crate) spare_applied_fills: Vec<vike_execution::execution_engine::AppliedFill>,
    /// A typed fill's wrap the pump wrote as an event (`polled_event`, for a core that does not fold it in place), taken
    /// by the pump's next turn before it polls the client again. `None` outside a pump. Boxed: the slot is used only by
    /// such a core, and a whole event inline would grow every core by its size.
    pub(crate) pumped_wrap:
        Option<Box<(vike_model::events::Event, Option<vike_execution::OrderCoreId>)>>,
    /// The PRUNE QUEUE that bounds [`Self::orders`]: `(the order's number,
    /// the ms at which its order was first
    /// observed TERMINAL)` in observation order, drained from the FRONT by
    /// [`CoreThread::prune_terminal_order_client_ids`] once an entry has aged past [`ORDER_CLIENT_ID_PRUNE_LINGER_MS`].
    ///
    /// `order_client_id_mount` is written once per mount-minted order and used to be erased NEVER, so a
    /// long-lived maker session grew it without bound — and a restart made it WORSE, because
    /// `vike_journal::fold::fold_order_client_id_mounts` rebuilds order provenance across the WHOLE readable
    /// record set rather than just the tail. It is a pure routing/attribution index, so a long-dead
    /// order's entry is dead weight.
    ///
    /// **Why a LINGER queue and not an immediate remove** — see [`CoreThread::note_terminal_order_client_id`].
    /// Core-local, never serialized, and empty on a core whose orders never terminalize.
    pub(crate) order_client_id_terminal: TerminalQueue,
    /// Per-mount CLOSED-TRADE ledger (`runtime/mount/closed_trades.rs`), parallel to `mounts`: every fill delivered
    /// to the mount, booked by the simulator's ledger before the strategy hears it. `None` before the mount's
    /// first fill (an empty ledger) and for a tombstone. Each strategy dispatch lends it to
    /// `LiveBrokerState::closed_trades` by `Arc::clone`; a broker holds it one dispatch (its park releases it), so the next
    /// booking's `Arc::make_mut` copies nothing.
    pub(crate) mount_closed: Vec<Option<Arc<vike_trade_ledger::TradeClosedLedger>>>,
    /// Each mount slot's OWN step broker (`strategy_drive.rs`'s `MountBroker`), kept across its steps so a step
    /// writes only what moves per step: `None` before the slot's first step, while the drain of a hook that buffered
    /// something holds it out, and after an unwind out of a step or a delivery emptied the slot (`SlotHold`). A step and
    /// a delivery borrow it in its slot. [`CoreThread::rebuild_mount_numbers`] drops them all at every mount change. Boxed,
    /// so a drain's take and park move a pointer, not the slot's broker and its bookkeeping.
    pub(crate) mount_brokers: Vec<Option<Box<super::strategy_drive::MountBroker>>>,
    /// Moves at every write of [`CoreCold::mount_trading`] (`tell_statuses`, `take_trading_copy`), at every write of
    /// [`Self::mount_order_ids`] by anything but the slot's own step broker (a hook's drain, a core-minted refusal,
    /// a restore floor: `order_ids_moved`), at every new delay label ([`CoreCold::mount_delays`], `note_data_delay`), and
    /// at every grid writer (`grid_moved`): a mount broker whose copies are older takes the slot's status, id counter,
    /// label and its mount's own grid again before its step, so a quiet step copies none of them.
    pub(crate) mount_trading_gen: u64,
    /// **Per-mount ENGINE INDEX**, parallel to `mounts` — the mount's declared account resolved to
    /// one of this core's engines, ONCE, at assemble ([`assemble_core`]'s `resolve_mount_engines`).
    ///
    /// It is the ONE answer to "which book does this mount trade", and every strategy lane reads it
    /// through [`CoreThread::engine_of_mount_venue`] rather than re-deriving one from a venue string.
    /// That is the structural half of the account seam: a venue-keyed lookup can only ever resolve
    /// a venue's DEFAULT account, so as long as the lanes asked that question a second account was
    /// unaddressable no matter what a mount declared, and no runtime test could have said so.
    ///
    /// Identical to the old `engine_index_for_route_key(sole_account_of(mount.venue)).unwrap_or(0)`
    /// for every account-less mount, which is every mount that existed before the field.
    pub(crate) mount_engine: Vec<usize>,
    /// Per-mount budget LATCH (steal/core-per-mount-budget), parallel to `mounts`: `true` once that
    /// mount breached its budget and was latched liquidate-only. Fire-once — a re-breach on a
    /// still-open residual never re-cancels or re-judges the budget; read by [`CoreThread::drain_broker`] (the latched
    /// mount's trading status is `Reducing` with `MountBudgetLatch`, decision 0305: every verb of it but a cancel
    /// is refused by name before the mint, the liquidate-only enforcement) and [`CoreThread::sweep_mount_budgets`], which
    /// RE-OFFERS the flatten of a latched mount that is still open and has no close in flight
    /// ([`CoreThread::reoffer_mount_flatten`]). Journaled on every `Snapshot` (`JournalSnapshotMountAttribution::latched`) and put
    /// back by the boot restore for a mount that still has an active budget. All `false` when no budget
    /// is set — the byte-identical path.
    pub(crate) mount_latched: Vec<bool>,
    /// Per-mount NOT-ACTIVE POLICY and whether it STOPPED the mount, parallel to `mounts` (decision 0305, verdict 8;
    /// `runtime/mount/mount_policy.rs`): the policy `CoreConfig::mount_not_active_policies` names, else `pause`, read once
    /// when the slot is built. The stop rides every `Snapshot` (`JournalSnapshotMountAttribution::stopped`, as the
    /// budget latch does) and the boot puts it back: only `Command::ResumeMount` runs a stopped mount again.
    pub(crate) mount_policy: Vec<super::mount_policy::MountPolicySlot>,
    /// Per-mount DECLARED extra symbols (`Mount::symbols`), parallel to `mounts`. Empty
    /// for every single-symbol mount, which is what makes the drain byte-identical.
    pub(crate) mount_symbols: Vec<Vec<MountLeg>>,
    /// **The tick rows** (`runtime/tick_rows.rs`): one per `(venue, symbol)` a tick named, its account, its kept board
    /// cell and its audience, read by number per tick ([`CoreThread::tick_row`]). Only appended.
    pub(crate) tick_rows: Vec<super::tick_rows::TickRow>,
    /// The tick row the last lookup past a tick's number found (a history stepper's tick door asks it first, and
    /// [`CoreThread::tick_row`]'s miss after the row at the tick's number), `usize::MAX` before the first.
    pub(crate) tick_row_last: usize,
    /// The BAR lane's twin of [`CoreCold::tick_audience`], by series id (an index into [`Self::bars`]): the slots that
    /// hear that series' closed bars, in mount order, resolved by [`CoreThread::mount_hears`] at the series' first bar
    /// after a mount change and read by number since (`CoreThread::bar_hearer`). Cleared by
    /// [`CoreThread::rebuild_mount_numbers`], which `assemble_core` and `recompute_mount_gates` run. A LIVE step reads each
    /// hearer's step row (`runtime/plans.rs`'s `BarRow`) at the plan generation, taken at the row's first live step
    /// and again after the generation moved (`CoreThread::moment_steps`); a history run keeps its own.
    pub(crate) bar_audience: Vec<Option<super::plans::BarRow>>,
    /// Each mount slot's OWN series id (its venue, symbol and interval) in [`Self::bars`], `None` before that series'
    /// first bar and for an empty slot: what a delivery lends as `bars`, read by number
    /// (`CoreThread::mount_series_id`). Resolved by name, cold, by [`CoreThread::rebuild_mount_numbers`] and when a series is
    /// filed (`CoreThread::series_id`).
    pub(crate) mount_series: Vec<Option<usize>>,
    /// Each mount slot's bar length in ms (its interval's, `0` for one that names none; `None` for an empty slot),
    /// resolved by [`CoreThread::rebuild_mount_numbers`] so a delivered fill's booking parses no interval text
    /// (`CoreThread::mount_bar_ms`). A trade-count series' slot has it written per bar by the count fold
    /// (`CoreThread::count_width`, `CoreThread::fold_count_bar`; a count run's `CoreThread::run_count_width`), and
    /// between bars its last bar's width on a live core
    /// (`CoreThread::count_bar_close`, kept across a mount change by [`CoreThread::rebuild_mount_numbers`]).
    pub(crate) mount_bar_ms: Vec<Option<i64>>,
    /// **The plan generation** (`runtime/plans.rs`, decision 0308): moved by [`CoreThread::move_plans`] at every writer of a
    /// planned fact, and every plan row kept at an older one is resolved again at its next read. Starts at `1`.
    pub(crate) plan_gen: u64,
    /// Each mount slot's step plan with the generation it was resolved at (`CoreThread::step_plan`), by slot.
    pub(crate) step_plans: Vec<(u64, super::plans::StepPlan)>,
}

/// The core thread's state: its hot fields ([`CoreHot`]), the rare word and the one pointer to the rest. `repr(C)`, so
/// `hot` sits at offset 0.
#[repr(C)]
pub(crate) struct CoreThread<C: ExecutionClient> {
    /// Every field a usual run touches ([`CoreHot`]).
    pub(crate) hot: CoreHot<C>,
    /// One bit per rare container the fill and drain path must consider (`RARE_*`): set exactly while that container
    /// (on [`CoreCold`]) holds anything, kept by [`Rare::with`], the one door that changes one. The path reads this
    /// word, and only a set bit sends it to the `#[cold]` code that names a container. Four bits are gates, not a
    /// container's: [`HEARS_ORDER_UPDATES`], [`DEAF_TO_FILLS`], [`RARE_FIRST_PASS_OWED`], [`RARE_STATUS_NOT_ACTIVE`];
    /// and bits 35 to 50, 56, 57, 58 and 60 are the core's FLAGS ([`RARE_WORKS_ORDERS`] to [`RARE_MOUNT_BUDGET`],
    /// [`RARE_RUN_CLOSE_PLAIN`], [`RARE_FILED_REBALANCE`], [`RARE_SHARES_PARKED`], [`RARE_MOUNT_WARMING`]), each written where its fact changes ([`set_rare_flag`]). A
    /// history run's word tests the bits of the work a step owes as ONE mask, [`RARE_OWED`]. A `u64`, so every rare
    /// state the hot loop tests gets its bit here
    /// (`crates/vike-core/CLAUDE.md`'s "Hot and cold: where a field or a state goes").
    pub(crate) rare: u64,
    /// Every field the per-message fold does not touch (`CoreCold`), behind ONE pointer: a rare field added there
    /// cannot move this struct's layout, and so not the hot loop's code.
    pub(crate) cold: Box<CoreCold<C>>,
}

// ⚠ THE HOT STRUCT'S SIZE FENCE (owner, 2026-12-23): a field added to `CoreHot` fails to compile here until a reviewed
// PR raises the bound, and the review asks first whether a usual run touches the field at all; rare in a usual run, it
// goes in `CoreCold` behind its bit of `CoreThread::rare` (`crates/vike-core/CLAUDE.md`'s "Hot and cold: where a field
// or a state goes"). The bound is the measured size, never a ceiling with headroom, for each client the hot paths
// build: the live node's `Box<dyn ExecutionClient<Sessions = OrderSessions> + Send>` and the paper books the benches and
// the backtest run, in the test build only (vike-paper and the session table's crate, `vike-order-sessions`, are
// dev-dependencies: no crate of this one's closure names the table, decision 0317's amendment of 2026-12-28; until then
// the live client's bound held in every build). MEASURED 2026-12-23
// on the latency box (x86_64 Linux) once hot/cold PR 3 had gathered the hot fields into `CoreHot`: `CoreThread`'s sizes less the
// shell's `rare` and `cold`. RAISED 2026-12-28, measured on the CI box the same way, for `vike_execution::Account`'s
// `collateral_rates` (one `Vec`: each held coin's collateral rate, read by the margin clock on cold paths only).
// RAISED 2026-12-28 again, by 16 bytes measured on the latency box, for `CoreConfig::mount_topology` (one `Option<Box<dyn>>`):
// no usual run touches it; it is a construction-time host hook, like `restored_engine_steps`, called only at a
// runtime mount and an unmount. LOWERED the same day by 56 bytes, measured on the latency box, when `CoreConfig::order_owners`
// became an `Option<Box<dyn>>` (the ownership file's writer moved to vike-tradehub-core; it was an inline
// `Option<OrderOwnerLog>`, 72 bytes).
// Linux x86-64 only, the F0 boxes' target: std's types are other sizes elsewhere.
#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
const _: () = assert!(
    std::mem::size_of::<
        CoreHot<Box<dyn ExecutionClient<Sessions = vike_order_sessions::OrderSessions> + Send>>,
    >() <= 6592,
    "CoreHot grew past its measured 6592 bytes: a field a usual run does not touch goes in CoreCold"
);
#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
const _: () = {
    use std::mem::size_of;
    assert!(
        size_of::<CoreHot<vike_paper::ExecutionClientPaper>>() <= 7416,
        "CoreHot<ExecutionClientPaper> grew past its measured 7416 bytes"
    );
    assert!(
        size_of::<CoreHot<vike_paper::ExecutionClientPaperMulti>>() <= 6752,
        "CoreHot<ExecutionClientPaperMulti> grew past its measured 6752 bytes"
    );
};

// THE SHELL'S SHAPE FENCE: `CoreThread` is `hot`, `rare` and `cold` and nothing else, so a field added beside them does
// not compile here (this pattern names every field); it goes in `CoreHot` or `CoreCold`. Its sizes, MEASURED 2026-12-23
// on the latency box (x86_64 Linux) at hot/cold PR 3 as at PR 2 (8424, 9240 and 8584 before PR 2; `CoreCold` itself 6032), raised
// 2026-12-28 with `CoreHot`'s above, twice, and lowered with it.
#[expect(dead_code)] // a pattern that names every field, never called
fn core_thread_shape<C: ExecutionClient>(core: &CoreThread<C>) {
    let CoreThread { hot: _, rare: _, cold: _ } = core;
}
#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
const _: () = assert!(
    std::mem::size_of::<
        CoreThread<Box<dyn ExecutionClient<Sessions = vike_order_sessions::OrderSessions> + Send>>,
    >() <= 6608,
    "CoreThread grew past its measured 6608 bytes: a field a usual run does not touch goes in CoreCold"
);
#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
const _: () = {
    use std::mem::size_of;
    assert!(
        size_of::<CoreThread<vike_paper::ExecutionClientPaper>>() <= 7432,
        "CoreThread<ExecutionClientPaper> grew past its measured 7432 bytes"
    );
    assert!(
        size_of::<CoreThread<vike_paper::ExecutionClientPaperMulti>>() <= 6768,
        "CoreThread<ExecutionClientPaperMulti> grew past its measured 6768 bytes"
    );
};

/// A series' MIRROR row on a multi-account core ([`CoreCold::bar_mirrors`], `CoreThread::mirror_bar_close`).
pub(crate) struct BarMirrorRow {
    /// The plan generation the row was taken at (writers 3 and 4 move the engine set; `plans.rs`' module doc).
    pub(crate) at: u64,
    /// The venue's engines other than `CoreThread::account_of`'s that the series' closed bar is mirrored onto, each
    /// with the board cell its last close was written at.
    pub(crate) engines: Vec<(usize, vike_execution::price_board::BarCloseSlots)>,
}

/// One cut an account rule made, owed to its mount's strategy ([`CoreCold::resizes_due`], `CoreThread::tell_resizes`):
/// the slot and the mount it was cut for, the id the strategy holds for the order, the size asked and the size sent.
#[derive(Clone, Copy)]
pub(crate) struct ResizeDue {
    pub(crate) slot: usize,
    pub(crate) mount: vike_model::MountId,
    pub(crate) order: vike_model::OrderStrategyId,
    pub(crate) asked: f64,
    pub(crate) sent: f64,
}

/// The RARE half of [`CoreThread`] (`CoreThread::cold`): every field no per-message path reads or writes (a bar, a
/// quote, an order event, an idle bar, the message lanes; measured with callgrind over `core_stepper`'s rows). Allocated
/// once at assembly. ⚠ A NEW field goes HERE unless the fold touches it per message: a field added to [`CoreThread`]
/// moves the hot loop's codegen (measured twice on 2026-12-10, +1..3 instructions a bar or quote). A fold function
/// names none of these fields, even on a branch never taken (a read through this pointer there costs the fold spills):
/// a rare container's bit of [`CoreThread::rare`] or an out-of-line accessor stands in
/// (`crates/vike-core/CLAUDE.md`'s "Layout: read this before adding a file").
pub(crate) struct CoreCold<C: ExecutionClient> {
    pub(crate) snapshot: Arc<ArcSwap<CoreSnapshot>>,
    pub(crate) rejected: Arc<AtomicU64>,
    /// **This core's bar lane** (`runtime/cold/series.rs`'s `BarLanes`: its registry and the numbers its bars brought),
    /// `None` until the first that needs it (`spawn_core_multi`, `crate::history::CoreStepper::series_no`, or the
    /// first numbered bar): ONE pointer made on demand, so the box this struct lives in grows by one word and a run
    /// that numbers no bar allocates nothing more. Its registry and its table as two fields here, the registry made at
    /// assembly, moved every later allocation of a history run and cost every order +0.4 to +6 instructions (F0
    /// 2026-12-13). Read per bar of a core of several series, but only through the out-of-line
    /// `CoreThread::bar_series_by_lane`, so the hot struct's layout does not move.
    pub(crate) bar_lanes: Option<Box<super::cold::series::BarLanes>>,
    /// The newest denied orders, published as `CoreSnapshot::denied_orders` by one refcount: `None` until the first
    /// denial, rebuilt only when an order is denied (`journaling/ring.rs`'s `note_denied`), never per message.
    pub(crate) denied_orders: Option<Arc<[Arc<vike_execution::OrderDeniedView>]>>,
    /// The newest orders a venue (a history run's paper book) REJECTED, in delivery order, as many as the denials kept
    /// (`vike_execution::DENIED_ORDERS_KEPT`), and how many in all: armed (`Some`) by
    /// [`crate::history::CoreStepper::new`] alone and `None` on every live core, where nothing is kept. Pushed only by
    /// the out-of-line `CoreThread::keep_rejection`, at a rejection's terminal delivery, so the fold names it nowhere.
    /// ALSO the history core's mark: `CoreThread::core_simulates_fills` reads `is_some()` as "the core makes every
    /// engine's fills" (a backtest's `fill = "close"` mounts and rebalances meet the close), so never arm it on a live
    /// or replay core, and never leave it `None` on a history one.
    pub(crate) history_rejections: Option<crate::history::HistoryRejections>,
    /// The newest notes about a linked group, published as `CoreSnapshot::group_notes` by one refcount: `None` until
    /// the first, rebuilt only when a bracket or an order list is refused whole or holds a leg (`journaling/ring.rs`'s
    /// `note_group`), never per message.
    pub(crate) group_notes: Option<Arc<[vike_model::OrderGroupNote]>>,
    /// The typed twins of the recent ring's lines that name an order or that the core said itself, oldest first, at
    /// most `recent_events_cap` (`journaling/ring.rs`'s `note_twin` and `say`). Written per ORDER event (never per bar or
    /// quote) or per runtime note, and only through those out-of-line writers, so the fold names it nowhere and the hot
    /// struct's layout does not move.
    pub(crate) recent_notes: VecDeque<vike_execution::RecentNoteView>,
    /// [`Self::recent_notes`] as the last copy-out published it (`CoreSnapshot::recent_notes`): copied again only when a
    /// twin landed since (`journaling/ring.rs`'s `copy_out_recent_notes`), never per publish.
    pub(crate) recent_notes_published: Option<vike_execution::RecentNotes>,
    /// The recent-events ring as the last publish carried it (`CoreSnapshot::recent_events`): copied out again only
    /// when a line landed since (`publish.rs`' `published_recent_events`), never per publish.
    pub(crate) recent_published: Arc<[Arc<str>]>,
    /// `CoreSnapshot::accounts_epoch` as the last publish derived it, derived again only when an engine's key moved.
    pub(crate) accounts_epoch: crate::snapshot::AccountsEpochCache,
    /// The pairs whose price moves a published figure (`tick_rows.rs`' `PricedPairs`): derived at a publish when what
    /// it read moved, read by a new tick row and by the market lane's drain per mark.
    pub(crate) priced: super::cold::tick_rows::PricedPairs,
    /// The market lane's conflation counter as the last publish carried it (`CoreCounters`): a mark drain that priced
    /// nothing marks the prices moved when the counter moved since (`ingest.rs`' `conflation_moved`).
    pub(crate) drops_published: u64,
    /// The core-clock instant the earliest clock flag falls due, as the last publish judged it (`publish.rs`'
    /// `clock_flags_due_in`): what the idle core's deadline checks the clock against before it publishes.
    pub(crate) flags_due_at: Option<i64>,
    /// Set when the core could not frame a journal record (`denial_streaks.rs`'s two journal errors): the journal may
    /// lack it, so a fence halt holds until the restart (`journal_stall.rs`).
    pub(crate) journal_write_failed: bool,
    /// When a journal stall's halt lifted itself (the core's injected clock, epoch-ms), the lifts of the last hour
    /// (`journal_stall.rs`'s `MAX_STALL_LIFTS_PER_HOUR`).
    pub(crate) journal_stall_lifts: Vec<i64>,
    /// The words of the newest such lift, published as `CoreSnapshot::journal_fence_lifted`.
    pub(crate) journal_stall_lifted: Option<Arc<str>>,
    pub(crate) sequence: u64,
    /// The LATE-RETRY memory this boot was handed (`CoreConfig::recent_order_client_ids`, decision 0270 D7): `(client order
    /// id, created_ms)` of the ids seen before the restart. Carried into every `Snapshot` (`Snapshot.recent_order_client_ids`).
    pub(crate) recent_order_client_ids: super::recent_order_client_ids::RecentOrderClientIds,
    /// The REBALANCES the core works (`crates/vike-core/src/runtime/cold/rebalance.rs`'s module doc): each strategy's
    /// request its drain journaled, until the next drain-loop boundary accepts it, then at most ONE law a mount,
    /// in accepted order. A replay core holds what its journaled steps say and runs no law.
    pub(crate) rebalances: Vec<crate::runtime::cold::rebalance::CoreRebalance>,
    /// Set while the boundary carries a rebalance law's OWN acts, so its own cancels are not read as a cancel it did
    /// not send (`crate::runtime::cold::rebalance`'s external ends).
    pub(crate) rebalance_carrying: bool,
    /// Set while the boundary carries ONE `Cancel` act of a rebalance law: the law's own cancel verb and its mount's
    /// drain, under which no strategy hook runs. A cancel lowered then is sent for `CancelCause::Rebalance`
    /// (`CoreThread::rebalance_cancel_cause`); a strategy's own cancel, drained from a hook the rest of the carry
    /// delivers (a rebalance's end), is not.
    pub(crate) rebalance_cancelling: bool,
    /// When the armed price poll of [`CoreCold::held_releases`] falls due (`None`: none armed), so a
    /// conditional order waiting for its price keeps ONE poll timer, not one per release that fired.
    /// Core-local, never snapped.
    pub(crate) release_poll_due: Option<i64>,
    /// Why a held order of [`CoreCold::held_releases`] whose time came still waits (its price condition read no
    /// FRESH price), keyed by order client id: its cause and its note, and the note's twin; set by `release_due` when
    /// the note changes (one ring line when the cause does), the note's twin published as `OrderHeldView::waiting_says`
    /// (no words: a display edge writes them).
    /// Core-local, never snapped: after a restart the first poll says it again.
    pub(crate) release_waiting:
        vike_execution::OrderSlotList<(held_release::HeldReleaseWait, Arc<vike_errors::KeptError>)>,
    /// The order [`CoreCold::held_releases`] holds that `release_due` is sending now (its `Command::OrderOn`), by number,
    /// so `take_held_release` finds it without its name; `None` outside, and for a replayed release. Transient.
    pub(crate) release_sending: Option<OrderCoreId>,
    /// Monotone counter behind [`Self::mint_arm_id`] — the emulated conditionals' id sequence
    /// (emulator-journal PR-1). Deliberately SEPARATE from the `OrderClientIdGenerator`: an arm
    /// is not an order, and drawing arm ids from the order client id generator would shift every subsequent
    /// order's order client id the moment a conditional is armed.
    ///
    /// Seeded from [`CoreConfig::arm_sequence`] — `0` for a fresh session, and on a restart that
    /// resumes `order_client_id_session` the value [`crate::replay::RestoredState::arm_sequence`] carries, so the
    /// `{order_client_id_session}a{arm_sequence}` ids minted after a restart cannot collide with the ones the
    /// pre-restart run already wrote into the SAME (appended-to) journal. Stamped into every
    /// `Snapshot` next to `order_client_id_sequence` (emulator PR-2) so that resume value survives segment pruning.
    /// Since emulator PR-3 the arms themselves survive a restart too: the books ride the same
    /// `Snapshot` (`Snapshot.order_emulation_arms`) and re-seed via [`CoreConfig::order_emulation_arms`], so the resumed
    /// counter and the re-armed ids come from the ONE restore base together.
    pub(crate) arm_sequence: u64,
    /// The session row of this core's arm ids (`{session}a`), set on the first ask (`CoreThread::is_core_arm_key`):
    /// what tells an arm's key by its row's number, with no text. Process-local, never snapped.
    pub(crate) arm_row: std::cell::OnceCell<u32>,
    /// Monotone counter behind [`CoreThread::mint_refusal_id`] — the id sequence for an intent the
    /// drain REFUSED before it could become an order (today: a declared-multi mount naming an
    /// UNDECLARED symbol, see `CoreThread::resolve_intent_key`).
    ///
    /// SEPARATE from the [`vike_model::orders::client_id::OrderClientIdGenerator`] for the
    /// same reason [`Self::arm_sequence`] is, only more sharply: a refusal is NOT an order — it
    /// journals nothing and submits nothing — so drawing its id from the order client id generator would burn
    /// an order-client-id that never appears in the journal. Every later order's order client id would then sit
    /// one step ahead of the `order_client_id_sequence` the `Snapshot` records, and a restart that resumes from that
    /// journal would re-mint an id the live session had already spent: a misconfigured session
    /// would become un-restorable.
    ///
    /// Not stamped into a `Snapshot` and not resumed (unlike `arm_sequence`): a refusal id is never a lookup
    /// key for anything durable — no journal record carries it, no disarm targets it — so a restart
    /// restarting the sequence at 0 can collide with nothing. It is purely a handle for the
    /// operator/strategy-visible denial the refusal emits.
    pub(crate) refusal_sequence: u64,
    /// The session row of this core's refusal ids (`{session}r`), set on the first ask (`CoreThread::refusal_row`):
    /// [`Self::arm_row`]'s twin, what a refusal's key is built from with no text. Process-local, never snapped.
    pub(crate) refusal_row: std::cell::OnceCell<u32>,
    /// The KEYS whose repeated denials are counted instead of journaled each, with the count not journaled yet
    /// (`denial_streaks.rs`'s module doc). Empty on a core whose strategies never had an order denied.
    pub(crate) denial_streaks: Vec<super::denial_streaks::DenialStreak>,
    /// `(from, next, end)`: the order client id range reserved for counted denials, and the next id of it. `None`
    /// until the first counted denial of the process.
    pub(crate) denial_range: Option<(u64, u64, u64)>,
    /// This install's PAST order client id sessions ([`CoreConfig::order_client_id_past_sessions`], the switched-from
    /// one included), each decoded ONCE at assembly: its space and its last sequence, what `execution_ownership`
    /// compares a key's row with (`OrderSessions::minted_by`), no text.
    pub(crate) past_order_id_spaces: Vec<(vike_model::orders::client_id::OrderIdSpace, u64)>,
    /// The past sessions NOT of the generator's shape (none in production), each numbered once at assembly in the core's
    /// one table, with its last sequence: their ids are foreign keys, which the table tells ours by key
    /// (`OrderSessionsRender::minted_by_off_shape`, asked by `execution_ownership`), no text in the core.
    pub(crate) past_sessions_off_shape: Vec<(u32, u64)>,
    /// The KEYS (mount, verb, denial) whose repeated gate denials are LOGGED once and then counted
    /// (`denial_streaks.rs`'s `DenialLog`). Empty on a core whose strategies never had an order denied.
    pub(crate) denial_logs: Vec<super::denial_streaks::DenialLog>,
    /// How a parcel on `Ingest::Accounts` becomes an `Engine<C>`: the downcast, stored here by
    /// `spawn_core_multi` (the one place `C: 'static` is known) so no `impl` block needs the bound.
    /// `None` (the synchronous test core) refuses every parcel. Read only by the cold arm in
    /// `account_change.rs`.
    pub(crate) engine_door: Option<EngineDoor<C>>,
    /// The composition root's steps over a journaled engine before it is restored
    /// (`CoreConfig::restored_engine_steps`), opened and run over the boot's books by `spawn_core_multi` and kept
    /// here for a late join (`late_join.rs`): one function at both. `None` runs none.
    pub(crate) restore_steps: Option<RestoreSteps<C>>,
    /// **Where a REPLAY core states what its accounts booked for the tail it refolds**
    /// (`vike_journal::fold::TradeClosedTailBooked`: a fill's contract value and commission, a venue liquidation's
    /// quantity too, at the moment of the fold), in memory, so the boot books `CoreConfig::closed_tail` with them and
    /// never asks the restored account again at a later rate (`crates/vike-core/src/runtime/mount/closed_trades.rs`'s
    /// "A restart"). Stored here by `spawn_core_recording`, the refold's spawn
    /// (`crates/vike-core/src/replay/refold.rs`'s `run_replay_core`); `None` on every other core, which states
    /// nothing. Read only by the cold functions that state (`CoreThread::record_tail_fill`,
    /// `CoreThread::record_tail_liquidation`).
    pub(crate) closed_tail_recorder:
        Option<std::sync::mpsc::Sender<vike_journal::fold::TradeClosedTailBooked>>,
    /// The books of the accounts that WAIT for their venue (`late_join.rs`): their journaled engines and armed
    /// conditionals, written into every `Snapshot` and restored when each account joins. EMPTY on a core whose accounts
    /// all run, and on every replay core.
    pub(crate) awaiting: super::late_join::AwaitingRestore,
    /// **A step the bar step under way may end with** (`vike_model::Strategy::on_bar_step`): the mount slot whose
    /// strategy hears steps, the series it just stepped on and that bar's open; delivered at the step's end when the
    /// series was the slot's last of the moment (`CoreThread::deliver_bar_step`). `None` on every other step.
    pub(crate) bar_step_due: Option<(usize, usize, i64)>,
    /// Per mount slot, the open of the last step delivered to it: a moment's step reaches a slot once even where
    /// its series' bars of one instant fold apart. Grown by the delivery (cold); empty while no strategy hears steps.
    pub(crate) bar_step_told: Vec<Option<i64>>,
    /// **The `fill = "close"` steps of the moment being folded**, in step order: each mount slot and the numbers of the
    /// orders its step placed, which the paper book fills at the close of their bar AFTER every step of the moment (P7,
    /// `CoreThread::fill_held_closes`, `ExecutionClient::fill_at_close_numbered`), as the simulator fills a step's
    /// close orders after all of its decisions. Empty outside a fold.
    pub(crate) closes_held: Vec<(usize, Vec<vike_execution::OrderCoreId>)>,
    /// The bound on the UNATTRIBUTED log (`refuse_unattributed`): per-kind full-line allowance and the
    /// counts waiting for the next summary. `None` until the first event is refused, so a node that
    /// never refuses one pays a pointer. Core-local: not serialized, not state-hashed, not published.
    pub(crate) unattributed: Option<Box<cold::dispatch::UnattributedLog>>,
    /// **Restored core-held stops WAITING for the first reconcile pass of their account** (arm id's key ->
    /// [`OrderEmulationStopWait`]), filled by `restore_arm_routes`, emptied by `reconcile_reports` (the pass for the
    /// engine) and by a lapse; and core-held stops that crossed while their account's trade link was down, filled by
    /// `submit_fired`, emptied by that link's up transition (`note_execution_link`). A held stop stays in its book (the
    /// Snapshot still writes it, a cancel still disarms it); `submit_fired` puts a held one back instead of firing it.
    /// Empty on every node that restored no core-held stop and lost no trade link under one, so the fire path pays one
    /// `is_empty` test. Not state: never hashed, snapped or journaled.
    pub(crate) stop_holds: vike_execution::OrderKeyMap<OrderEmulationStopWait>,
    /// `(engine, order client id)` of each reduce-only LIMIT a conditional fire released (a stop-limit's, a
    /// limit-if-touched's, a trailing-limit's close), which a core-held fire nets whether or not it crosses
    /// (`CoreThread::core_held_closes_in_flight`). Pruned to the live ones at each insert, so bounded by the
    /// live orders. By each order's number (plan D's N4′). Not state: never hashed, snapped or journaled; empty at boot.
    pub(crate) fired_limit_closes: vike_execution::OrderSlotSet,
    /// **What each flatten's close still out took** (`cold/closes.rs`'s `OrderTakeClose`, D6), each by its close's
    /// key (found by its number, else by that key), settled at the drain-loop boundary once it ends
    /// (`CoreThread::settle_takes`). Journaled: its record (`vike_journal::JournalRecord::OrderTakeClose`) and every
    /// `Snapshot` (`CoreThread::takes_for_snap`); restored by `CoreThread::restore_takes`; never hashed. Empty but while a
    /// close that took something is out; never on a replay core. Behind `RARE_WORKS_ORDERS`.
    pub(crate) takes: Vec<super::cold::closes::OrderTakeClose>,
    /// White-box tests only: journal every strategy `Modify`, the inert ones too (the journal before decision 0127's
    /// amendment of 2026-11-19), so a test can prove the lean journal replays to the same state as the full one.
    #[cfg(test)]
    pub(crate) journal_every_modify: bool,
    /// White-box tests only: journal every denied strategy order whole (the journal before format 35), so a test can
    /// prove the counted denials restore and replay to the state the triples do.
    #[cfg(test)]
    pub(crate) journal_every_denial: bool,
    /// White-box tests only: every drain takes the general one (`drain_buffered_general`), never the fast path for one
    /// plain submission (`drain_submission_alone`), so a test can prove the two leave the same refusals, orders and
    /// records.
    #[cfg(test)]
    pub(crate) drain_general: bool,
    /// White-box tests only: how many drains took that fast path, so such a test knows it ran.
    #[cfg(test)]
    pub(crate) drained_alone: usize,
    /// The plain reduce-only market row `CoreThread::drain_submission_alone` parks for its out-of-line copy
    /// (`CoreThread::drain_submission_plain_reduce_only`), which takes it: an empty row between drains. Parked, not
    /// passed: no call takes the fast path's own row (that copy's doc has the measure).
    pub(crate) close_row: BufferedSubmit,
    /// The run of execution reports last appended back to back, `(first sequence, the sequence after the last)`:
    /// what `journal_execution_report` skips to find a report's cause, the newest record that is no report. Cold
    /// state; the fold never reads it.
    pub(crate) report_run: (u64, u64),
    /// Whether an `Ingest::Watchdog` waker record is written to the journal — `true` iff a
    /// wall-clock sweep that MUTATES state is enabled (stuck-order watchdog / dead-man's switch /
    /// GTD expiry sweep). See the construction site in `assemble_core` for the full rationale; the
    /// short version is that the record exists to make such a session refuse to replay, and a
    /// core running only replay-neutral boundary observers must not inherit that refusal.
    pub(crate) journal_waker_records: bool,
    /// Stuck-order watchdog (audit C3) confirm-grace bookkeeping, hardened into the in-flight-confirm
    /// guard: `order_client_id → the now_ms at which stage 1 ISSUED its active confirm for that order`. Two jobs:
    /// (a) stage 1 warns + confirms each order client id exactly ONCE per stuck episode (present ⇒ already
    /// confirmed, skip); (b) stage 2's guard — a reject candidate WITH an entry has a confirm in
    /// flight, so the last-resort reject is DEFERRED to `created + submit_ack_timeout +
    /// 2·submit_ack_confirm_grace` (one extra grace window) to let a slow confirm (Bybit's
    /// realtime→history re-query can exceed a single grace) land before terminalizing. Whenever an order client id
    /// is here the order is STILL pre-ack (any authoritative fold moves it out), so an entry means
    /// "confirm issued, nothing authoritative folded since". Core-local, NOT serialized (the watchdog
    /// path is out of replay scope); self-cleaning — pruned each sweep to only still-pre-ack order client ids, so
    /// it stays bounded. Empty unless the watchdog is enabled. By each order's number (plan D's N4′).
    pub(crate) confirm_issued_ms: vike_execution::OrderSlotTimes,
    /// The watchdog rung for an UNANSWERED cancel or modify ([`CoreThread::sweep_unanswered_commands`]):
    /// `order_client_id → the now_ms at which it confirmed that order`, so it confirms once and speaks one
    /// grace window later. Kept apart from `confirm_issued_ms` (that one is pruned to pre-ack orders, this
    /// one to orders with an unanswered command, so the two never share an entry's meaning). Core-local, NOT
    /// serialized; pruned each sweep. Empty unless the watchdog is enabled. By each order's number.
    pub(crate) command_confirm_issued_ms: vike_execution::OrderSlotTimes,
    /// Per-account TRADE-LINK state filed by [`Ingest::TradeLink`] (route key → [`execution_link::TradeLinkGate`]),
    /// read by the stuck-order ladder through [`CoreThread::execution_link_resumes`]: an account whose link
    /// is down has its pre-ack orders skipped, and one whose link came back counts from the link-up
    /// instant. EMPTY unless some link has been disclosed down (a box with no gateway never fills it).
    /// Core-local, NOT serialized (a transport fact, not order state); keyed by the typed account key, so a
    /// sweep looks an engine's `route_key` up by value, reading no text.
    pub(crate) trade_link: std::collections::BTreeMap<AccountRef, execution_link::TradeLinkGate>,
    /// **THE DRAWDOWN LATCH's state** (audit exec#4; the rule is `vike_risk::drawdown::DrawdownLatch`, decision 0322):
    /// every currency group's high-water mark on the DAEMON'S OWN equity curve (`Σ seed_of(e) + Σ
    /// Engine::resolved_own_pnl(e)`, never an account balance level: [`CoreThread::sweep_drawdown_latch`] says why the
    /// wallet had to leave this number), the base and curve each last measured, the one-shot DISARMED guard, the
    /// engines whose wallet a non-dollar group adopted and those it waits for. Folded only when
    /// [`CoreConfig::max_drawdown`] is enabled; boxed state that `new` does not allocate, so a core that never sweeps
    /// holds none. The core reads one field of it: `publishes` (the first slot has a peak), at every publish.
    /// Core-local, NOT serialized (never journaled/snapshotted). RESTART: the LATCH itself (`trading_state =
    /// Reducing`) IS restored via the engine snapshot, and the CURVE resumes underwater because `Account`'s PnL terms
    /// are in `EngineSnapshotAccount`, so each peak re-seeds to `max(capital_base, curve)`, which forgives no
    /// pre-restart loss below configured capital.
    pub(crate) latch: vike_risk::drawdown::DrawdownLatch,
    /// The latch's scratch rows, reused from sweep to sweep (EMPTY, and never allocated, on a core that never sweeps,
    /// publishes no group and adds no account): the curve's members ([`CoreThread::gather_curve_members`], and
    /// [`CoreThread::group_has_real`]'s at an account's add), the engines' wallets
    /// ([`CoreThread::gather_wallets`]), the latch's verdicts ([`CoreThread::apply_latch_events`]), the wallets it
    /// adopted ([`CoreThread::adopt_wallet_bases`]), the groups a publish reads back ([`CoreThread::state_groups`]) and
    /// whether each currency group holds a real member, asked once per group per gather.
    pub(crate) latch_members: Vec<vike_risk::drawdown::Member>,
    pub(crate) latch_real: Vec<(vike_marketdata::Symbol, bool)>,
    pub(crate) latch_wallets: Vec<vike_risk::drawdown::WalletFacts>,
    pub(crate) latch_events: Vec<vike_risk::drawdown::LatchEvent>,
    pub(crate) latch_adoptions: Vec<(usize, f64)>,
    pub(crate) latch_groups: Vec<vike_risk::drawdown::GroupView>,
    /// Whether any two engines this core holds, stopped ones included, are in different currency
    /// groups (`Engine::ledger_currency_key`). Engines never leave and a group is fixed when an engine is
    /// built (`set_account_currency` runs at assembly), so it is set at assembly and by a hot add and never
    /// cleared. It lets the per-publish paths (the mount residual row, the group view) pay one bool on a
    /// node of one currency, which is every node today.
    pub(crate) ledger_mixed: bool,
    /// **THE NODE'S TRADING STATE** — the one node-level fact, as opposed to any engine's own state
    /// (engine 0's included: an account-scoped state on the primary is not a node fact). The strictest
    /// state a NODE-WIDE rule has asked of every engine, and the floor an account-scoped
    /// `Command::SetAccountTradingState` cannot go below: the drawdown latch's `Reducing`
    /// ([`CoreThread::raise_trading_state`]), the operator's node-wide `SetTradingState`
    /// ([`CoreThread::set_trading_state`], which REPLACES it, so a node-wide `Active` clears it), the
    /// silence dead-man's `Halted`, the panic safe state's `Halted`. Every reader of "the node's state"
    /// reads THIS: the drawdown latch's "already latched?" (`sweep_drawdown_latch`), a hot-started
    /// account's inherited state (`add_engine_hot`), `resume-venue`'s fallback. `Active` (nothing held) for
    /// a core whose engines start `Active`.
    ///
    /// Core-local, NOT serialized and NOT state-hashed, but REBUILT at assembly: the minimum strictness
    /// across the engines the boot restore put back (`restored_node_floor`), so a restored uniform
    /// halt or latch keeps its floor and a lone halted engine (a refused snapshot, an account-scoped halt)
    /// does not read as the node's.
    pub(crate) node_floor: TradingState,
    /// The ACCOUNT-level holds (`Command::HoldAccount`): engine index -> the hold. A held engine is never
    /// below `Reducing`, whatever a node-wide `SetTradingState` says (the node-wide word sets the state
    /// the engine returns to, [`AccountHold::free`]). Keyed by engine INDEX, not route key: a restarted
    /// account is a new engine and carries no hold. Empty on every core that never ran one. Core-local,
    /// NOT serialized: a restart keeps the engine's restored state (so it fails closed) and forgets the hold.
    pub(crate) account_holds: std::collections::BTreeMap<usize, AccountHold>,
    /// Per mount slot, parallel to [`CoreHot::mounts`]: the trading status its hooks READ (decision 0305), the copy of the
    /// cache taken when the mount was last told ([`Self::drive_strategy_trading_status`]), so a read and the hook
    /// that said it cannot disagree. Grown and truncated by that pass; a slot it has not reached reads `Active`.
    pub(crate) mount_trading: Vec<crate::runtime::broker::state::MountTradingStatus>,
    /// Per mount slot: every status it was not told yet, each with the number of the refresh that took it
    /// ([`Self::status_queue_seq`]), in order (`refresh_status`'s `queue_status_changes`), so the next tell tells each
    /// change, change by change and mount by mount within one, a halt and its resume between two hooks both, as the
    /// simulator tells each point (the owner's В4, 2026-12-01). Filled only for a started mount that is not stopped;
    /// emptied by the tell.
    pub(crate) status_queue: Vec<Vec<(u64, crate::runtime::broker::state::MountTradingStatus)>>,
    /// The number of the last refresh that queued a change ([`Self::status_queue`]); 0 before any.
    pub(crate) status_queue_seq: u64,
    /// Some slot holds a queued change: the next tell goes change by change (`tell_queued_statuses`); without one it
    /// tells what stands now, slot by slot, as before the queue.
    pub(crate) status_queued: bool,
    /// **The trading status's kept ALL-CLEAR**, per mount slot (`strategy_drive/status_gate.rs`'s `status_denial`):
    /// the `(venue, name)` of the slot's last order the drain judged WHOLE and found nothing refusing on its route (no
    /// cause blocking the engine, the cached status `Active`), so the slot's next such order on that route is answered
    /// by one compare. Dropped whole by every status refresh ([`CoreThread::refresh_status`]) and every plan move
    /// ([`CoreThread::move_plans`]), behind one of which every input of that judgement is written; the HALT file and the
    /// mount's latch are read live beside it. A debug build judges afresh at every hit and asserts the same answer.
    /// Core-local: never snapped, journaled or hashed.
    pub(crate) status_clear: Vec<Option<(vike_model::Venue, vike_marketdata::Symbol)>>,
    /// Some live mount has not heard `on_start` yet: set at the boot and at a runtime mount, read by a moment's intake
    /// work before its fills at the open, and cleared by the start that leaves none
    /// (`CoreThread::start_moment_hearers`, `mount_policy.rs`).
    pub(crate) mounts_unstarted: bool,
    /// A combo was lowered onto an engine of this core (`CoreThread::lower_combo`, its submit sent): set for good there,
    /// read by a moment's intake work, which tells each bar's books the close it folds at before its fills at the open
    /// (`CoreThread::tell_moment_close`), the clock a paper book's combos keep. `false` on every core that lowers none.
    pub(crate) combos_lowered: bool,
    /// A history run's conversion series (decision 0243), filed by [`crate::history::CoreStepper::conversion`] and
    /// empty on every live core: each series, the `(engine index, symbol)` it rates, resolved once at the filing, how
    /// many of its bars had closed by the last moment asked, that moment's open, and the opens through which the answer
    /// last offered stands (`vike_execution::ConversionSeries::steady_span`; empty until the first offer and after
    /// an answer that stands for its moment alone). A moment's intake work (`dispatch.rs`'s `moment_intake_work`,
    /// behind `RARE_INTAKE_WORK`, which stays set while this holds any, but for a history run's steps every answer
    /// stands through: [`Self::conversions_steady`]) admits each new rate at the moment's open, before its fills there.
    #[expect(clippy::type_complexity, reason = "one field of its kind, its parts named above")]
    pub(crate) conversions: Vec<(
        vike_execution::ConversionSeries,
        Vec<(usize, vike_marketdata::Symbol)>,
        usize,
        i64,
        std::ops::Range<i64>,
    )>,
    /// A history run is stepping a segment no conversion's intake is due in, every answer of [`Self::conversions`]
    /// standing through it, so `RARE_INTAKE_WORK` is cleared for those steps (`CoreThread::run_intake_steps`, the one
    /// writer, which sets it again at the segment's end): the run folds them plain. `false` on every other core.
    pub(crate) conversions_steady: bool,
    /// Each rate a history run's engine refused (`vike_execution::Engine::admit_quote_rate`'s word), with the open of
    /// the moment it was offered at and the symbol: read once, at the run's end
    /// ([`crate::history::CoreStepper::quote_rate_refusals`]), never by the fold.
    pub(crate) quote_rate_refusals: Vec<(i64, vike_marketdata::Symbol, &'static str)>,
    /// A history run's funding schedules, filed by [`crate::history::CoreStepper::funding`] and empty on every live
    /// core: each engine index, the symbol, its settlements in time order and how many of them its clock was told. One
    /// point is told at a time, once the clock holds no settlement still to book (`CoreThread::tell_history_funding`,
    /// `runtime/cold/funding.rs`).
    pub(crate) history_funding:
        Vec<(usize, vike_marketdata::Symbol, Arc<Vec<vike_marketdata::FundingRatePoint>>, usize)>,
    /// Reusable expiry buffer for [`Self::drive_due_timers`] — cleared and refilled each boundary so
    /// the timer path allocates nothing on the steady state.
    pub(crate) due_timers: Vec<TimerKind>,
    /// The stuck-order sweep cadence (ms) the [`TimerKind::StuckSweep`] timer re-arms itself at —
    /// `submit_ack_timeout / 2` clamped to `>= 50ms`, mirroring the OS-thread waker's tick. 0 when
    /// the watchdog is disabled.
    pub(crate) watchdog_tick_ms: i64,
    /// The armed [`TimerKind::EquitySample`] timer (portfolio-observer PR-3), `None` while flat
    /// (or whenever [`CoreConfig::equity_sample`] is disabled — never armed in that case at
    /// all). Set by [`CoreThread::maintain_equity_timer`]'s arm branch and the re-arm in
    /// [`CoreThread::drive_due_timers`]; cleared by its disarm branch and by a fire that finds
    /// the book gone flat.
    pub(crate) equity_timer: Option<TimerId>,
    /// Reusable batch buffer for [`Self::sample_equity`] — cleared and refilled each fire (one
    /// row per engine plus the `"TOTAL"` row) so steady-state sampling allocates no `Vec` of its
    /// own, mirroring [`Self::due_timers`].
    pub(crate) equity_rows: Vec<EquitySample>,
    /// The armed [`TimerKind::StateSave`] timer (portfolio-observer PR-4 T3), `None` whenever
    /// [`CoreConfig::state_save`] or [`CoreConfig::state_dir`] is disabled, or (transiently)
    /// while no mount exists — never armed at all in the first two cases. Set by
    /// [`CoreThread::maintain_state_save_timer`]'s arm branch and the re-arm in
    /// [`CoreThread::drive_due_timers`]; cleared by its disarm branch and by a fire that finds
    /// every mount gone.
    pub(crate) state_save_timer: Option<TimerId>,
    /// Task 17: held Quarantine/Hybrid-quarantined reconcile alerts awaiting an operator
    /// `Command::ConfirmReconcile`, keyed by the id `reconcile_reports` assigns when the alert is
    /// first surfaced: the digest of the row's identity (`vike_execution::recon::ReconcileHeldId::confirm_id`), so
    /// the same divergence has the same id after a restart. Fold-thread-only state (single-writer
    /// invariant — never mutated off this thread); the GUI-facing projection is
    /// `CoreSnapshot.recon.alerts` (`ReconcileAlertView`, built by `Self::reconcile_block`), which carries
    /// kind/detail/count but never the raw `Event`s. NOT journaled: the store is rebuilt by the
    /// next pass, and an id it does not hold is a refused no-op (see
    /// `vike_execution::Command::ConfirmReconcile`'s doc). A row a later pass contradicts is removed
    /// (`reconcile_pass`).
    pub(crate) reconcile_alerts: indexmap::IndexMap<u64, ReconcileHeldAlert>,
    /// The held `MissingFill` rows a position confirm SUPERSEDED (`CoreThread::supersede_missed_fills`): each id with
    /// the confirm id that took it and its account, so a later confirm of it is refused in those words rather than as
    /// an unknown id. Not journaled, gone at a restart (the ids are never raised again: the money ledger holds their
    /// fills). One entry per superseded row, written by an operator confirm only.
    pub(crate) reconcile_superseded: std::collections::HashMap<u64, (u64, AccountRef)>,
    /// Which held divergences have already been ANNOUNCED to the log, per venue — the state that
    /// turns a per-pass repetition into a per-transition line. Purely a logging concern: it never
    /// decides what folds, what holds or what `reconcile_alerts` stores, and it is touched ONLY from
    /// `reconcile_reports` (interval cadence) and `confirm_reconcile` (an operator command), never the
    /// per-message fold. Empty and allocation-free on a box with no held divergences. See
    /// `vike_execution::recon`.
    pub(crate) reconcile_announce: vike_execution::recon::ReconcileHeldAnnouncer,
    /// The latest delivered reconcile pass of each ACCOUNT (route key): its sequence number and what
    /// it could say about each kind. What makes a held row stale
    /// (`crate::runtime::reconcile_pass`). Fold-thread-only; empty until a pass is delivered.
    pub(crate) reconcile_pass:
        std::collections::HashMap<AccountRef, reconcile_pass::ReconcilePassMark>,
    /// wall-clock ms of the most recently completed reconcile pass (`engine.now_ms` at the time
    /// `reconcile_reports` ran); 0 before the first pass. Surfaced verbatim as
    /// `CoreSnapshot.recon.last_pass_timestamp`.
    pub(crate) reconcile_last_pass_timestamp: i64,
    /// The dead-man sweep cadence (ms) the [`TimerKind::DeadManSweep`] timer re-arms itself at —
    /// `deadman.timeout / 2` clamped `>= 50ms`, mirroring [`Self::watchdog_tick_ms`]. 0 when the
    /// switch is disabled (never armed).
    pub(crate) deadman_tick_ms: i64,
    /// CONNECTION-state dead-man latch (M13) — `Some` ONLY when [`CoreConfig::link_deadman`] is
    /// set, else `None` (default) and the whole feature is inert. [`Self::dispatch`] feeds it the
    /// `Ingest::StreamStatus` transitions ([`DeadManLink::observe`] — an OCCASIONAL control event,
    /// never the per-message fold); [`Self::sweep_link_deadman`] evaluates it at the drain-loop
    /// boundary on the [`TimerKind::LinkDeadManSweep`] cadence.
    pub(crate) link_deadman: Option<DeadManLink>,
    /// The link-dead-man sweep cadence (ms) the [`TimerKind::LinkDeadManSweep`] timer re-arms
    /// itself at — `link_deadman.grace / 2` clamped `>= 50ms`, the [`Self::deadman_tick_ms`]
    /// shape. 0 when the switch is disabled (never armed).
    pub(crate) link_deadman_tick_ms: i64,
    /// The instant (ms) each fixed-cadence boundary timer is SCHEDULED for, indexed by `TimerKind as usize`
    /// ([`Self::arm_periodic`] writes it, [`Self::rearm_periodic`] reads it): the next firing is the scheduled
    /// instant plus the cadence, not the instant the boundary happened to reach the timer, so the cadence does
    /// not drift by the wheel's 50 ms quantum and a late boundary does not push every later sweep out with it.
    /// 0 for a kind never armed. Core-local, never serialized.
    pub(crate) periodic_due_ms: [i64; TIMER_KINDS],
    /// The risk-clock cadence (ms) the [`TimerKind::RiskClockSweep`] timer re-arms itself at —
    /// [`CoreConfig::price_only`]'s interval, clamped `>= 1ms`. 0 when the feature is disabled (never armed).
    pub(crate) price_only_tick_ms: i64,
    /// The engines the clock's risk sweeps are SKIPPING right now and their HOLD-DOWN (the rule is
    /// `vike_risk::basis::SkipEpisodes`, decision 0322): a skip is said when an engine enters (or changes) a reason, and
    /// its episode ends only after the engine has stayed fresh for `RECOVERY_SWEEPS` clock intervals, so a feed that
    /// gaps around the age bound is ONE episode and not a WARN and a ring line at every other sweep
    /// (`CoreThread::price_only_basis`). Only the SAYING is held: the margin call and the budgets act on a fresh
    /// engine at once. Empty, and never touched, without [`CoreConfig::price_only`].
    pub(crate) skip_episodes: vike_risk::basis::SkipEpisodes,
    /// Per engine index, the engine-clock instant (ms) before which its margin call stays quiet because it
    /// released a liquidation less than one [`Self::price_only_tick_ms`] ago: the close has not folded
    /// back, and the other pass (the closed bar, or the clock) would read the same breach and release a
    /// second one (`CoreThread::sweep_margin_call_engine`). Written only while the clock is armed, so
    /// empty without [`CoreConfig::price_only`]. Core-local, NOT serialized and not replayed: a replay runs
    /// no sweep (the journaled release is re-applied, never re-decided).
    pub(crate) margin_call_quiet_until: std::collections::BTreeMap<usize, i64>,
    /// The engines whose margin-call WARNING is being said right now (`CoreThread::sweep_margin_call_engine`):
    /// the clock says a band that holds ONCE per episode, until a sweep finds the engine out of it, so the
    /// 64-line recent ring it shares with fills and rejects is not crowded by one repeated line; a closed
    /// bar repeats per bar as it always did. Core-local, not serialized; empty without a margin call.
    pub(crate) margin_warning_held: std::collections::BTreeSet<usize>,
    /// The `(stage, engine)` pairs of the risk clock whose panic has been handled
    /// (`CoreThread::clock_stage`; `None` = a node-wide stage): each stage of each engine runs under its OWN
    /// `catch_unwind`, so a panicking engine does not end the sweep for the engines below it, and a stage that
    /// panics at every sweep is logged once, not every 30 s. Core-local, not serialized.
    pub(crate) risk_clock_faulted:
        std::collections::BTreeSet<(super::cold::risk::RiskClockStage, Option<usize>)>,
    /// Whether `CoreThread::enter_safe_state` has pulled the book: it does so once per core life, and a repeat only
    /// re-asserts `Halted`. Not `fault`: a panicked publish sets that without a sweep, and the first handler panic
    /// after it must still sweep. Core-local, not serialized.
    pub(crate) safe_state_entered: bool,
    /// The MANAGED-GTD sweep cadence (ms) the [`TimerKind::GtdSweep`] timer re-arms itself at —
    /// [`CoreConfig::gtd_sweep`], clamped `>= 1ms`. 0 when the feature is disabled (never armed).
    pub(crate) gtd_tick_ms: i64,
    /// Order client ids whose GTD expiry already triggered a cancel this episode (core-ergonomics) — the
    /// FIRE-ONCE guard for [`Self::sweep_gtd_expiry`], so a venue slow to report the terminal is
    /// not spammed with duplicate cancels. Core-local, NOT serialized (like `confirm_issued_ms`);
    /// self-cleaning — pruned each sweep to order client ids still live in some registry, so it stays bounded.
    /// Empty forever unless [`CoreConfig::gtd_sweep`] is enabled. By each order's number (plan D's N4′).
    pub(crate) gtd_canceled: vike_execution::OrderSlotSet,
    /// The nearest deadline of a live order the GTD sweep has not cancelled, as its last walk found it (`i64::MIN`
    /// before the first walk, `i64::MAX` when none): with [`Self::gtd_writes`], the sweep's one compare a tick.
    pub(crate) gtd_next: i64,
    /// Every registry's `writes()` as the GTD sweep's last walk left them, by engine index: one written since, or an
    /// engine joined, and the next tick walks again. Core-local, not serialized.
    pub(crate) gtd_writes: Vec<(u64, u64)>,
    /// Order client ids the DELIVERY-WINDOW sweep already asked the venue to cancel (`cold/delivery_window.rs`):
    /// its fire-once guard, as [`Self::gtd_canceled`] is the GTD sweep's. Core-local, NOT serialized (a restart
    /// asks again for an order still resting in the window, which is correct); self-cleaning, pruned each sweep to
    /// the ids still live in some registry. Empty while no dated contract's window holds an order of ours. By each
    /// order's number.
    pub(crate) delivery_canceled: vike_execution::OrderSlotSet,
    /// Order client ids of ADOPTED orders the delivery-window sweep reported instead of cancelling, because nothing
    /// remembers whether they only reduce (`cold/delivery_window.rs`): the fire-once guard of that report.
    /// Core-local, NOT serialized, self-cleaning like [`Self::delivery_canceled`]. By each order's number.
    pub(crate) delivery_unknown_reported: vike_execution::OrderSlotSet,
    /// The periodic-portfolio-snapshot cadence (ms) the [`TimerKind::PortfolioSnapshot`] timer re-arms
    /// itself at — [`CoreConfig::portfolio_snapshot_interval`], clamped `>= 1ms`. 0 when disabled.
    pub(crate) portfolio_snap_tick_ms: i64,
    /// The FAST in-flight confirm cadence (ms) the [`TimerKind::InflightConfirm`] timer re-arms
    /// itself at — [`CoreConfig::inflight_confirm`], clamped `>= 1ms`. 0 when the feature is
    /// disabled (never armed). See [`Self::sweep_inflight_confirms`].
    pub(crate) inflight_confirm_tick_ms: i64,
    /// Whether the [`TimerKind::ExposurePair`] timer is armed (it re-arms itself for the core's life
    /// once it is), so the hot add of a second lane-twin engine does not arm a second one. `false`
    /// on a node with no engine that names an `Engine::exposure_partner`.
    pub(crate) exposure_pair_armed: bool,
    /// FAST in-flight confirm dedup (recon path-to-superset, F1-A): `order_client_id -> the now_ms at which
    /// this rung last issued a reject-free `confirm_order_of_key` re-query for that order`. Deliberately
    /// SEPARATE from the reject ladder's `confirm_issued_ms` so the early (reject-free) rung and the
    /// late (reject-capable) rung never share bookkeeping — the band guard keeps them on disjoint
    /// age windows, and each owns its own map. A still-stuck order is re-confirmed at most once per
    /// [`CoreConfig::inflight_confirm`] window (present + gap-not-elapsed ⇒ skip). Core-local, NOT
    /// serialized (like `confirm_issued_ms`); self-cleaning — pruned each sweep to only still-pre-ack
    /// order client ids, so it stays bounded. Empty forever unless the feature is enabled. By each order's number.
    pub(crate) inflight_confirm_last_ms: vike_execution::OrderSlotTimes,
    /// A test's word that this core's books answer every submit through their queue, never by return
    /// (`answers_by_return`, plan D's C2): the twin a born session is compared with.
    #[cfg(test)]
    pub(crate) answers_by_queue: bool,
    /// A test's word that this core mirrors a tick onto the venue's other accounts BY KEY
    /// (`CoreThread::mirror_venue_price`), never at its kept cells (`CoreThread::mirror_tick_price`): the twin the
    /// kept-cell mirror is compared with.
    #[cfg(test)]
    pub(crate) tick_mirror_by_key: bool,
    /// A test's word that this core's quote pumps every engine's client and delivers whatever its books did
    /// (`CoreThread::quote_paper_books` before it asked only the quoted row's books): the twin the row's pump is
    /// compared with.
    #[cfg(test)]
    pub(crate) quote_pump_whole: bool,
    /// A test's word that the next fold of a typed answer of this step panics (`fold_book_in_place`,
    /// `fold_born_general`: while it is set, `fold_born` folds step by step), taken by it: the panic a lost answer is
    /// proved by.
    #[cfg(test)]
    pub(crate) panic_folding: Option<vike_model::LifecycleStep>,
    /// The mounts [`CoreConfig::mounts_awaiting_strategy`] parked at assemble, each on its placeholder
    /// strategy, until `AccountChange::AddMounts` brings its strategy (`add_mounts_hot`), each with its id (the
    /// strategy's arrival is matched by it). Only shrinks.
    pub(crate) awaiting_strategy: Vec<(MountId, Mount)>,
    /// Mounts whose strategy arrived while their ACCOUNT did not run (listed NOT RUNNING: its venue not
    /// connected): each mounts when its account's engine joins (`add_engine_hot`).
    pub(crate) awaiting_account: Vec<Mount>,
    /// The restore counters; see [`RestoreCounters`].
    pub(crate) restore_counters: RestoreCounters,
    /// The restored orders the last pass could not judge because the reconcile client was not told the symbol they
    /// rest on (`restore.rs`'s `hold_unread`), by number: what keeps the note a once-per-order edge and not a note per
    /// pass. Not a step: it may stand beside a stage that waits. Not state: never hashed, snapped or journaled; empty at
    /// boot. Its bit: [`RARE_RESTORE_UNREAD`].
    pub(crate) restore_unread: Rare<vike_execution::OrderSlotSet, RARE_RESTORE_UNREAD>,
    /// The SPARE strategy brokers a hook is lent (`cold/strategy_drive.rs`'s `CoreThread::lend_broker`), so no step builds
    /// or drops a [`LiveBroker`] and its buffers keep their capacity. A spare holds nothing a dispatch lent it.
    #[expect(
        clippy::vec_box,
        reason = "a lend and a park move a pointer, not the ~600-byte broker"
    )]
    pub(crate) spare_brokers: Vec<Box<LiveBrokerState>>,
    /// Each mount slot's HOOK broker (`CoreThread::lend_broker`), kept across the slot's hooks: it holds the slot's
    /// LEVERAGE ROW (`runtime/plans.rs`), written when the broker is made, so no hook copies it. `None` before the
    /// slot's first hook after the plan generation moved and while a hook holds it ([`Self::spare_brokers`] serves a
    /// hook nested on the same slot); [`Self::move_plans`] drops them all.
    pub(crate) hook_brokers: Vec<Option<Box<LiveBrokerState>>>,
    /// The bar clock each mount's [`CoreHot::mount_closed`] was resumed with (`runtime/mount/closed_trades.rs`'s "A
    /// restart"), parallel to `mounts`: what a `Snapshot` carries for a mount whose series holds no bar yet (the
    /// datahub's history has not reached it), so a `Snapshot` written before it keeps the clock the tail counts from.
    pub(crate) mount_closed_clock: Vec<Option<vike_journal::JournalSnapshotBarClock>>,
    /// What the closed-trade archive holds of each mount's [`CoreHot::mount_closed`] rows, parallel to `mounts`
    /// (`runtime/mount/closed_trades.rs`'s "A restart"): a `Snapshot` carries only the rows after it.
    pub(crate) mount_archive: Vec<super::closed_trades::TradeClosedMountArchive>,
    /// The journal's closed-trade ledgers (`CoreConfig::closed_trades`, the tail booked on them) for a mount id
    /// no slot has taken yet: each slot takes its own at assembly and a runtime mount at its door, and every
    /// `Snapshot` carries what is left, in its ids' text order (`closed_trades_for_snap`), so its bytes do not depend
    /// on the order the core numbered them.
    pub(crate) pending_closed: MountTable<super::closed_trades::TradeClosedPendingLedger>,
    /// Per series id, what the live moments know of it (`moment.rs`): the close of the bar the next one expects of it
    /// (`0` while that is the bar after its newest) and how many moments in a row went ahead without its expected bar;
    /// beside them, what its symbol's paper book knows of it (`dispatch.rs`'s `book_of_siblings`, which alone writes
    /// it): the close of the last bar it judged in a silent shorter series' place (`0`: none since that series came
    /// back), or, for its symbol's main series, the last close of the silence said to have no fallback. Grown by the
    /// assembly and by that rule only, so no bar of a core that never assembles and files one series a symbol touches
    /// it. Not snapshotted: after a restart the book is the main series again.
    pub(crate) moment_series: Vec<(i64, u8, i64)>,
    /// `false` from a mount change (`moment.rs`'s `plan_mounted_series`) until the next moment that opens has filed
    /// every series the mounts trade, so a series with no bar yet is expected from its first moment on, as later
    /// moments expect its next bar. One bool read per moment that opens.
    pub(crate) mounted_filed: bool,
    /// Per series id, the mount slots whose SET holds it (`moment.rs`'s "A strategy's set"): only slots whose set is
    /// more than their own series (a leg on any venue, an input a venue streams). Built by
    /// [`Self::rebuild_set_slots`] at every mount change and at a filing; empty on every core where no such slot is,
    /// so a moment's fold asks no hold (one `is_empty` read in cold code).
    pub(crate) set_slots: Vec<Vec<usize>>,
    /// The slots whose step is HELD (`moment.rs`'s `HeldStep`), one per slot: its set missed a bar at the close it
    /// waits at. Neither journaled nor snapshotted: a restart forgets a hold, as it forgets an open moment.
    pub(crate) held_steps: Vec<(usize, super::cold::moment::HeldStep)>,
    /// Per series id, its market's trading calendar as `CoreConfig::series_calendar` answered it (`None`: not asked
    /// yet; `Some(None)`: a market open every minute, or no hook): what a set's grid and a live moment's expected
    /// series are read under.
    pub(crate) series_calendars: Vec<Option<Option<vike_venues::SessionCalendar>>>,
    /// A sender to this core's own ingest lane that does not keep it open: a waiting moment asks for a wake at its
    /// timeout through it, so an idle core still releases it on time. `None` on a core built without
    /// `spawn_core` (a white-box rig), whose next message reaches the boundary instead.
    pub(crate) self_wake: Option<mpsc::WeakSender<Ingest>>,
    /// Per-mount LOSS-BUDGET BASE (decision 0239), parallel to `mounts`: the net realized PnL (realized less commissions)
    /// the operator's un-latch (`Command::UnlatchMount`, [`Self::unlatch_mount`]) found the mount at. The loss arm
    /// of the budget judges `-(realized net - base + unrealized)`, so a mount that was un-latched has the whole of
    /// its `max_loss` to spend again instead of re-latching on the history that latched it. `0.0` for every
    /// mount that was never un-latched (the judgement every mount always had). Read only by
    /// [`Self::sweep_mount_budgets`] and written only by the un-latch, the boot restore and a mount's return
    /// (`CoreThread::take_carried_flags`); journaled on every
    /// `Snapshot` (`JournalSnapshotMountAttribution::loss_base`, absent while zero).
    pub(crate) mount_loss_base: Vec<f64>,
    /// The stops, latches and loss bases of mounts with no live slot (journaled, or stopped by the operator), by mount
    /// id, kept for their return and carried by every `Snapshot` (`runtime/mount/mount_policy.rs`'s `ParkedMount`), and
    /// the operator's stop of a live profile mount the boot mounted stopped, until his resume. Empty on every core
    /// where all its mounts run and he stopped none.
    pub(crate) parked_mounts: MountTable<super::mount_policy::ParkedMount>,
    /// The latched mounts whose re-offered flatten has been said (`CoreThread::reoffer_mount_flatten`):
    /// what makes the line once per episode, not one per 30 s sweep. An entry ends when the mount is
    /// flat. Core-local, never journaled or hashed; empty without a latched mount.
    pub(crate) mount_reoffer_said: std::collections::BTreeSet<usize>,
    /// **The mounts the core closes for their unmount** (the operator's stop-and-close, `Command::UnmountStrategy`
    /// stating `vike_model::UnmountPosition::Close`; `cold/mount_runtime.rs`'s `unmount_close_begin`): each slot with
    /// its [`UnmountStage`], offered its close at every budget pass and unmounted once flat. Core-local, never
    /// journaled or hashed: a restart mid-close is a park (the slot's own line is written parked and its topology
    /// record forgotten at the begin). Empty but while one closes.
    pub(crate) unmount_closes: Rare<Vec<(usize, UnmountStage)>, RARE_UNMOUNT_CLOSES>,
    /// The account rules' drawdown cut (`CoreConfig::account_rules`' `drawdown_size_cut`): per mount slot, the mount it
    /// was judged for and the highest net profit and loss (its realized net of commissions plus its marked unrealized, its
    /// budget's attribution) the drain or the risk clock saw it at (`broker_drain.rs`'s `note_mount_pnl_peak`). Keyed by the
    /// mount id too, so a slot a new mount takes starts from that mount's own figure. Every `Snapshot` carries the live
    /// mounts' peaks (`mount_pnl_peaks_for_snap`) and the boot restores them (`restore_mount_pnl_peaks`), so a restart
    /// never relaxes the cut. Empty without the rule.
    pub(crate) mount_pnl_peaks: Vec<Option<(vike_model::MountId, f64)>>,
    /// How many strategy orders an account rule cut before they left (`CoreSnapshot::orders_reduced`); a refused one
    /// is not counted here, it is a denial.
    pub(crate) orders_reduced: u64,
    /// The account rules' cuts owed to their strategies (`vike_model::Strategy::on_order_resized`), told at the next
    /// status tell (`broker_drain.rs`'s `tell_resizes`); empty without a cut.
    pub(crate) resizes_due: Vec<ResizeDue>,
    /// What the callback being drained frees of its mount's resting orders before its opening verbs meet the mount's
    /// LEVERAGE cap (the owner's В2 of 2026-12-19): its cancels, its mass cancel and its size-only decreases, counted as
    /// done (`broker_drain.rs`'s `note_leverage_freed`, read by `leverage_refusal_on`). Written at the start of a capped
    /// mount's general drain only when it buffered one of them, and put back at its end; empty otherwise. Core-local,
    /// never journaled, snapped or hashed: the drain re-derives it from the callback.
    pub(crate) leverage_freed: LeverageFreed,
    /// The last [`Self::leverage_freed`] a drain wrote, kept with its room for the next (`note_leverage_freed`).
    pub(crate) leverage_freed_spare: LeverageFreed,
    /// The leverage cap's working memory for the book a verb is judged against and for the verb's own legs (a
    /// `RefCell` each, as the judge runs behind `&self`): reused, so a capped mount's judged verb allocates nothing
    /// once warm. Core-local, never journaled, snapped or hashed.
    pub(crate) leverage_scratch: std::cell::RefCell<LeverageScratch>,
    pub(crate) leverage_verb: std::cell::RefCell<LeverageVerb>,
    /// How many forecasts each MOUNT ID published over [`super::journaling::MAX_FORECASTS_PER_STEP`] in one step
    /// and the drain therefore refused (REVIEW-LIVE-MONEY M3; [`Self::refuse_forecasts`]). Keyed by id, not
    /// parallel to `mounts`, because it is cold and a mount may come and go. Core-local, never journaled; empty
    /// while no strategy overflows a step.
    pub(crate) forecasts_refused: MountTable<u64>,
    /// Per-mount contract values of a DECLARED mount's symbols, parallel to `mounts`: its own symbol
    /// and every leg, each with the value the leg's account books it by and the grid its engine's gate
    /// holds for it (`None` without a row of its own). Empty for a mount that declared nothing.
    /// Written only by [`Self::rebuild_leg_values`] (cold); every `LiveBroker` of a declared mount
    /// borrows its row by `Arc::clone`.
    pub(crate) mount_leg_values: Vec<Arc<[crate::runtime::broker::state::LegFacts]>>,
    /// Per-mount series ids of a DECLARED mount's rows, in `CoreThread::declared_views`' order (its own symbol, then
    /// each leg as declared), parallel to `mounts`: `None` for a series not filed yet; empty for a mount that declared
    /// nothing, and the whole table empty while no mount declared a leg (`any_mount_multi`), so a filing walks no row.
    /// Written only with `CoreHot::mount_series` (`rebuild_mount_series`, a filing), so a hook's views look no
    /// series up by its names.
    pub(crate) mount_view_series: Vec<Vec<Option<usize>>>,
    /// Per mount slot, the warmup (`Strategy::warmup`) its strategy still waits on for some declared LEG of its set
    /// (`CoreThread::set_series_of` past its own series, whose warmup is the step's own gate): an opening order on a leg
    /// whose series has closed no more bars than it is refused by name (`CoreThread::warming_hold`, the owner's «B-1 -
    /// do» of 2026-11-26). `0` for a slot with no warmup, no mount, no leg, or every leg warm, for good. Written at every
    /// mount change
    /// (`CoreThread::rebuild_mount_warmups`) and cleared by the drain that finds every leg warm; while a row is not
    /// `0` every drain takes the late judges (`RARE_DRAINS_LATE`), so a warm core pays nothing for it.
    pub(crate) mount_warmups: Vec<usize>,
    /// Per-mount rows of a DECLARED mount's tables (`crate::runtime::strategy_drive::ViewRow`, in
    /// `CoreThread::declared_views`' order), each slot's with the plan generation it was resolved at: a plan row
    /// (`runtime/plans.rs`), resolved at a lend's first read after the generation moved (`CoreThread::ready_view_rows`)
    /// and empty for a mount that declared nothing.
    pub(crate) mount_view_rows: Vec<(u64, Arc<[crate::runtime::strategy_drive::ViewRow]>)>,
    /// Whether a declared slot's broker keeps its bar rows and leg values past every hook, not past its plain steps
    /// alone (`CoreThread::keep_bar_views_in_slot`): set while a history run of several engines steps
    /// (`CoreStepper::run_moments`), whose series are filed whole, so a held history costs no copy, and let go with
    /// them at its end (`CoreThread::release_kept_views`). A live core never sets it.
    pub(crate) keep_bar_views: bool,
    /// Per-mount DECLARED legs as the published mount row names them (`MountView::legs`): `(venue,
    /// symbol)`, the venue resolved by [`Self::leg_venue`], parallel to `mounts`; `None` for a mount that
    /// declared nothing. Written only by [`Self::rebuild_leg_values`] (cold); a row build clones the `Arc`.
    pub(crate) mount_leg_rows: Vec<MountLegRow>,
    /// **The tick lane's subscription table**: venue → symbol → the LIVE mount slots that hear a
    /// tick (quote / trade / book) about that pair, in mount order — exactly the slots
    /// [`Self::mount_hears`] answers `true` for with `Audience::Tick`, except a slot a strategy-hook
    /// PANIC left `None` (no rebuild runs then): the tick lane's `is_some()` re-check covers it.
    ///
    /// Built ONLY by [`Self::rebuild_tick_audience`] (at assemble, and after every runtime mount
    /// and unmount) and read ONLY through [`Self::tick_audience_of`] by
    /// [`Self::drive_strategy_tick`]; never edited elsewhere. A write of `mounts` or
    /// `mount_symbols` that does not end in that rebuild leaves the table disagreeing with the
    /// rule, and a mount silently deaf to its ticks. The module doc of
    /// `crates/vike-core/src/runtime/cold/subscriptions.rs` says where the rebuild runs. ⚠ A mount whose
    /// strategy hears no quote, trade or book (`vike_model::StrategyHears::TICKS`) is listed only until it STARTS
    /// (its first tick starts it and tells its status, without stepping it): [`Self::tick_starters`].
    pub(crate) tick_audience: std::collections::HashMap<vike_model::InstrumentKey, Arc<[usize]>>,
    /// The tick table lists a mount deaf to ticks that has not started (`rebuild_tick_audience`): its start rebuilds the
    /// table without it (`CoreThread::start_mount`), so from then on it costs no tick anything.
    pub(crate) tick_starters: bool,
    /// A tick row's number by its names, for a tick that finds its row neither at its stamped number nor at the last row.
    pub(crate) tick_row_index: super::cold::tick_rows::TickRowIndex,
    /// **This core's tick lane** (`vike_execution::TickLanes`): the pair numbers its `TickSender`s stamp, which the tick
    /// rows are filed at (`runtime/tick_rows.rs`). `None` until the first that needs it (`spawn_core_multi`,
    /// `crate::history::CoreStepper::pair_no`), made then with every row already filed, in order
    /// (`CoreThread::tick_lanes`); read only by the cold `CoreThread::file_tick_row`.
    pub(crate) tick_lanes: Option<Arc<vike_execution::TickLanes>>,
    /// Each mount slot's names as the audience rule reads them, typed once where they change
    /// (`CoreThread::rebuild_mount_heard`, run first by `rebuild_tick_audience` and `rebuild_mount_numbers`): the
    /// rule compares handles and venue bytes, never text (`CoreThread::mount_hears`). `None` for an empty slot.
    pub(crate) mount_heard: Vec<Option<super::cold::subscriptions::MountHeard>>,
    /// Each series' RANK in a moment, beside its [`CoreHot::bar_audience`] row and resolved with it: the slot of the first
    /// mount that hears it and the series' place in that mount's list, `(u32::MAX, id)` for a series no mount hears
    /// (`CoreThread::series_rank`, read by `rank_moment`).
    pub(crate) bar_rank: Vec<(u32, u32)>,
    /// **The cross-section's order** a backtest's `run.decide = "simultaneous"` files
    /// (`crate::history::CoreStepper::cross_section`): a series of an instrument here ranks by its place here, beside
    /// its mount's slot ([`Self::bar_rank`], resolved by `CoreThread::resolve_bar_audience`). Empty: the slot rule.
    pub(crate) cross_section: Box<[vike_model::InstrumentKey]>,
    /// Each series' MIRROR row on a multi-account core ([`BarMirrorRow`]), by series id (`CoreThread::mirror_bar_close`).
    pub(crate) bar_mirrors: Vec<Option<BarMirrorRow>>,
    /// Each tick row's MIRROR row on a multi-account core, by tick row (`CoreThread::mirror_tick_price`): the series'
    /// row's shape ([`BarMirrorRow`]), each engine with the board cell its last mirrored price was written at.
    pub(crate) tick_mirrors: Vec<Option<BarMirrorRow>>,
    /// Each mount slot's symbol universe (`MountUniverse`, `CoreThread::mount_universe`), built by
    /// [`Self::rebuild_mount_numbers`] and lent to each broker the slot makes by `Arc::clone`, so a broker allocates none.
    pub(crate) mount_universes: Vec<Option<std::sync::Arc<super::broker::state::MountUniverse>>>,
    /// Whether each mount slot is a `fill = "close"` mount (its id in [`CoreConfig::mount_fills_at_close`]), resolved
    /// by [`Self::rebuild_mount_numbers`] so a bar step hashes no id (`CoreThread::closes_on_paper`).
    pub(crate) mount_closes_at_close: Vec<bool>,
    /// The mount-row list the last publish handed the snapshot, kept so the next publish can hand
    /// the SAME list over when no row's numbers moved ([`Self::published_mount_rows`]). Written ONLY
    /// there; read only there and by the tests.
    pub(crate) mount_rows: MountViewCache,
    /// Bumped by [`Self::recompute_mount_gates`] — the one place a runtime mount or unmount ends —
    /// so the cache above can tell a CHANGED LIST (rows added, removed, renamed) from changed
    /// numbers. A cache built under another epoch is never reused. Starts at `0` beside an EMPTY
    /// cache: a core assembled with mounts has live slots that list cannot match, so its first
    /// publish builds the real one.
    pub(crate) mount_epoch: u64,
    /// Why the core is in its safe state, typed ([`Fault`]); `None` while it is not. Its bit: [`RARE_FAULT`].
    pub(crate) fault: Rare<Option<Fault>, RARE_FAULT>,
    /// Opt-in write-ahead journal (spec §A). `None` = journaling off (default) — the whole hot-path hook is skipped
    /// (one test of [`RARE_JOURNAL`]) and the fold is byte-identical to today. Opened once at construction from
    /// [`CoreConfig::journal`], and never closed or replaced after.
    pub(crate) journal: Rare<Option<vike_journal::Journal>, RARE_JOURNAL>,
    /// Records appended since the last `Snapshot` — drives the [`JournalConfig::snapshot_every`]
    /// cadence. Reset to 0 by [`CoreThread::write_snap`]. Read and written only behind [`RARE_JOURNAL`].
    pub(crate) journaled_since_snap: u64,
    /// The order client id of the denial being counted, whose execution report is not journaled (`publish_reported`).
    /// Set only on a journaling core (`count_denial`), so read behind [`RARE_JOURNAL`].
    pub(crate) coalesced_denial: Option<OrderIdKey>,
    /// A strategy submit being lowered whose denial may be counted (`denial_streaks.rs`), from its journal write to
    /// its `lower_submit`. Set only on a journaling core, so read behind [`RARE_JOURNAL`].
    pub(crate) denial_candidate: Option<super::denial_streaks::DenialCandidate>,
    /// The mount whose strategy `Modify` is being lowered, from its journal write until `judged_modify` takes it or
    /// the lowering's `DenialMarks` drops (`denial_streaks.rs`): its pre-trade denial is said through that mount's
    /// [`CoreCold::denial_logs`]. Set only on a journaling core.
    pub(crate) denial_modify_mount: Option<usize>,
    /// `Some` while the journal fence HALTS the node (`halt_for_unwritable_journal`): the trading state each engine
    /// held before it, which the EXIT `Snapshot` alone states instead of the fence's halt (`write_exit_snap`,
    /// `journaled_trading_state`) and a stall's lift restores (`journal_stall.rs`, which takes it), and the published
    /// `CoreSnapshot::journal_fence_halt`. A halt held until the restart holds for the rest of the process.
    /// Core-local, not serialized. Its bit: [`RARE_JOURNAL_FENCE_HALT`].
    pub(crate) journal_fence_halt:
        Rare<Option<super::journaling::JournalFenceHalt>, RARE_JOURNAL_FENCE_HALT>,
    /// The ORDER-OWNERSHIP file ([`CoreConfig::order_owners`], taken at assemble and started there).
    /// Written through `CoreThread::record_owner` only: an `own` per order a mount mints
    /// (`CoreThread::own_order_client_id`), a `forget` per entry `CoreThread::prune_terminal_order_client_ids` retires,
    /// a `ledger` per attributed fill of a mount, an `unmount` per stopped id with nothing left. `None` = nothing is
    /// recorded, byte-identical to a core without the file. Its bit: [`RARE_ORDER_OWNERS`].
    pub(crate) order_owners:
        Rare<Option<Box<dyn vike_execution::order_owners::OrderOwnersHook>>, RARE_ORDER_OWNERS>,
    /// Restored ownership waiting for its MOUNT: a row per mount id no slot carried at assemble (a profile mount
    /// removed, or a runtime mount not yet resurrected) that the file names an order, a ledger or an id floor for, keyed
    /// by that id; its orders wait in [`Self::restored_orders`] (`OrderStageRestore::AwaitsMount`; the pseudo mount
    /// `MountId::PROTECTIVE_STOP`'s, which no mount binds, `Restored`): an entry waits exactly while its mount has a row.
    /// `CoreThread::mount_strategy_runtime` binds the row to the new slot when a mount of that id lands. No row is added
    /// after assemble, so it only shrinks: a row goes when it holds no order left to judge, no ledger and no id floor
    /// (the bind resumes its slot's counter above that floor: decision 0313). A row's ledger also takes the waiting
    /// mount's own order's STREAM fill (`CoreThread::fold_unbound_fill`), and a late join of a tier-refused book takes
    /// it away (`CoreThread::forget_tier_refused_join_ledger`). A stopped strategy's share the file marks parked rides
    /// its row (`OrderOwnerPending::parked`): bounded by the operator's hand fills (`CoreThread::share_clamp`) and
    /// forgotten once nothing of it is left (`CoreThread::share_forget_when_done`). The
    /// file keeps the entries (until their time-to-live) whether or not a mount ever claims them. Read by restore and
    /// owner code only. Its bit: [`RARE_PENDING_OWNERS`].
    pub(crate) pending_owners: Rare<MountTable<OrderOwnerPending>, RARE_PENDING_OWNERS>,
    /// The closed-trade ARCHIVE's writer beside the journal (`vike_journal::TradeClosedArchive`), opened with the journal;
    /// `None` on a core with no journal, and on one whose archive did not open (an ERROR: its rows then ride every
    /// `Snapshot`). Closed before the exit `Snapshot` (and on the core's drop): its thread finishes what is queued.
    /// Its bit: [`RARE_CLOSED_ARCHIVE`].
    pub(crate) closed_archive: Rare<Option<vike_journal::TradeClosedArchive>, RARE_CLOSED_ARCHIVE>,
    /// Dead-man's-switch (auto cancel-on-disconnect) pure trip-logic state machine — `Some` ONLY
    /// when [`CoreConfig::deadman`] is set, else `None` (default) and the whole feature is inert.
    /// `CoreThread::dispatch` feeds it the freshest data/event ts ([`DeadManSilence::observe`], behind ONE test of
    /// [`RARE_DEADMAN`] per message); `CoreThread::sweep_deadman` evaluates it at the drain-loop
    /// boundary on the [`TimerKind::DeadManSweep`] cadence — NEVER the per-message fold.
    pub(crate) deadman: Rare<Option<DeadManSilence>, RARE_DEADMAN>,
    /// **The orders a `fill = "close"` mount's bar step places on a paper engine, by number** (plan D's N2), with
    /// that mount's slot, `Some` only while that step drains ([`CoreConfig::mount_fills_at_close`]):
    /// `lower_strategy_intent` files the number of each order that mount's lowering numbered (another mount's, drained
    /// inside it, is not its), and the step's end hands them to [`CoreCold::closes_held`] (`CoreThread::end_paper_hold`).
    /// `None` on every other drain: one test of [`RARE_CLOSING_IDS`] per strategy intent, at order cadence.
    pub(crate) closing_ids:
        Rare<Option<(usize, Vec<vike_execution::OrderCoreId>)>, RARE_CLOSING_IDS>,
    /// The PENDING SUCCESSOR of a cancel-then-new modify (decision 0270's `R<n>`): set by `cold/modify.rs`'s
    /// `place_replacement` for the one submit it lowers, taken by `lower_submit`'s mint in place of a fresh id (so
    /// the replacement is journaled as a `MintedSubmit` and asks no explicit-id refusal), and cleared after that
    /// submit whatever it did. Its KEY: the mint renders the order's text from it once. Transient, never snapped: a
    /// replay re-derives it from the replayed registry. The mint tests [`RARE_SUCCESSOR`] before it takes it.
    pub(crate) order_client_id_successor: Rare<Option<OrderIdKey>, RARE_SUCCESSOR>,
    /// The id of the rebalance whose children the boundary drive is placing (`crates/vike-core/src/runtime/cold/rebalance.rs`'s
    /// `carry_rebalance`, around its hooks): an order it owns is filed with it (`OrderFacts::rebalance`) and a refusal of
    /// it heard with it (`deny_legs_as`), so the child's events and fills carry their rebalance's id. `None` outside.
    /// Transient, never snapped. Each order's filing tests [`RARE_PLACING_REBALANCE`] before it reads it.
    pub(crate) placing_rebalance: Rare<Option<vike_model::OrderStrategyId>, RARE_PLACING_REBALANCE>,
    /// The resolved requests of OTO children the runtime is HOLDING back from the venue until their
    /// parent fills (live-runtime OCO/OTO), keyed by the order's number. A held exit lives ONLY here — it is NOT
    /// in any engine registry and NOT at the venue — until its parent's fill arms it, at which point
    /// it is drained here and submitted (`release_held_child`). Also the durable half a `Snapshot`
    /// captures (`JournalSnapshotContingency.held_request`). Release/drop order is the list's own
    /// insertion order, deterministic. Empty on every non-bracket run.
    pub(crate) held_orders: Rare<vike_execution::OrderSlotRequests, RARE_HELD_ORDERS>,
    /// The orders the core HOLDS until their release (`vike_model::OrderRelease`), keyed by order client id, in the
    /// order they were held: accepted and preflighted, in no engine registry, not at the venue. The
    /// contract is `held_release.rs`'s module doc. Also the durable half a `Snapshot` captures
    /// (`Snapshot.held_releases`). Empty on every core that was never sent an order with a release.
    pub(crate) held_releases:
        Rare<vike_execution::OrderSlotList<vike_journal::OrderHeldRelease>, RARE_HELD_RELEASES>,
    /// The cancel-first modifies a `Snapshot` kept whose account has not joined or whose mount has not mounted yet
    /// (`cold/modify.rs`'s `restore_modifies`): resumed at that mount's bind or that account's join
    /// (`resume_pending_modifies`), dropped in words at that mount's unmount, and riding every `Snapshot` meanwhile
    /// (`modify_snap`). Each with its step (`apply/modify.rs`'s `OrderStageModify`): `Restored`, with whether a
    /// pass proved its old order gone meanwhile (`restore_gone`), or `RestoredWithdrawn`, a cancel WITHDREW it
    /// while it waited (`withdraw_taken`, the one withdrawal law): such a one rides no `Snapshot`, and its bind ends it
    /// in words, placing nothing. Empty on every other core, its bit ([`RARE_PENDING_MODIFIES`]) clear.
    pub(crate) pending_modifies: Rare<
        Vec<(vike_journal::JournalSnapshotOrderModify, apply::modify::OrderStageModify)>,
        RARE_PENDING_MODIFIES,
    >,
    /// **The ENDED records of each engine's modify chains its boot read**, by engine index: every terminal row with a
    /// `replaces` of the `Snapshot` restored onto it (`boot_restore.rs`'s `restore_onto`), keyed under the core's
    /// table. A boot puts no journaled order in a registry (decision 0120), so after a restart this is where a chain's
    /// ended fills and its root's size live: an OTO parent's end sums them in (`cold/contingency.rs`'s
    /// `filled_over_chain`), and every `Snapshot` hands them back to its engine's keep rule
    /// (`Engine::journal_snapshot_unsorted`), so the next boot and a refold find them too. Empty on a core whose boot
    /// restored no chain, its bit ([`RARE_RESTORED_CHAIN_ENDS`]) clear.
    ///
    /// shortcut: a boot's ended chain records live until the process ends; bounded by that boot's open chains, forget
    /// them at a pass once no restore owes their chain if a node ever restores many.
    #[expect(clippy::type_complexity, reason = "each engine's records, spelled once here")]
    pub(crate) restored_chain_ends:
        Rare<Vec<(usize, Vec<(OrderIdKey, vike_model::OrderRecord)>)>, RARE_RESTORED_CHAIN_ENDS>,
    /// A modify ended by GIVING UP since the boundary's drive began (`ModifyEnd::CancelUnconfirmed`,
    /// `ModifyEnd::ResumeUnconfirmed`), or a resumed one ended in any way (`apply/modify.rs`'s `OrderModify`, its
    /// `resumed`): the drive journals a `Snapshot` for it (`cold/modify.rs`'s `drive_modifies`).
    pub(crate) modify_gave_up: bool,
    /// The OUO legs' wanted sizes and driven fills between fills (`cold/contingency.rs`'s
    /// `ContingencyOuoLegs`): empty unless a ladder or another OUO group rests. Not state: never hashed,
    /// snapped or journaled; at boot only the restored legs' fills are counted driven.
    pub(crate) ouo: cold::contingency::ContingencyOuoLegs,
    /// Per-mount instrument, typed (steal/core-per-mount-budget), parallel to `mounts`, captured at
    /// assemble so the budget sweep + the snapshot view price a mount's ledger without depending on a
    /// transiently-taken (`None`) mount slot, and with no text read.
    pub(crate) mount_vs: Vec<vike_model::InstrumentKey>,
    /// The order client ids of the FORCED closes no mount minted, the account-wide margin call's (`cold/risk.rs`)
    /// and an account Flatten's legs (`cold/exit.rs`'s `lower_flatten`): a LIQUIDATION of the positions the mounts
    /// hold, which the mounts' closed-trade ledgers and shares book (`closed_trades.rs`'s "What is booked"; written by
    /// `CoreThread::note_forced_closes`). Core-local, never snapped; an entry leaves when its order ends. By each
    /// close's number.
    pub(crate) liquidation_order_client_ids: Rare<vike_execution::OrderSlotSet, RARE_LIQUIDATION>,
    /// The `(engine, instrument)` keys whose parked-share bound waited for the pass that closes the account's restart
    /// window (`cold/mount_policy.rs`'s `share_clamp`: a hand fill inside it), which bounds them when it lands
    /// (`CoreThread::share_clamp_waited`). Empty on every core whose window saw no such fill. Core-local, never snapped.
    pub(crate) share_clamp_waiting: Vec<(usize, vike_model::InstrumentKey)>,
    /// The running stated `paper` engines whose client folds L2 books (`ExecutionClient::takes_l2_books`), by index, set
    /// where the engine set changes (`CoreThread::refresh_paper_engines`): the `Ingest::Book` arm reads only its bit of
    /// [`CoreThread::rare`], so a node with none pays one masked byte per book and calls nothing.
    pub(crate) paper_book_engines: Rare<Vec<usize>, RARE_PAPER_BOOKS>,
    /// The running engines whose client asked for the in-bar facts (`ExecutionClient::wants_in_bar_facts`), by index,
    /// set where the engine set changes (`CoreThread::refresh_paper_engines`): while one is here, every slot's brokers
    /// are made noting the facts (`LiveBrokerState::in_bar_facts`; a leg may route here), its strategy is wrapped to
    /// note its fills' prices (`crate::runtime::in_bar_facts`'s `StrategyInBarFacts`) and every drain takes the late
    /// judges (`RARE_DRAINS_LATE`). Empty on every core whose books ask nothing, which then pays nothing.
    pub(crate) in_bar_facts_engines: Vec<usize>,
    /// The slots whose strategy is wrapped to note its fills' prices (`CoreThread::note_fills_where_asked`), by index,
    /// so a slot is wrapped once. Empty on every core whose books ask nothing.
    pub(crate) fills_noted: Vec<bool>,
    /// The in-bar facts of the order being lowered on the told lane (`CoreThread::lower_told_submit`), which
    /// `CoreThread::lower_submit`'s told copy tells its engine's book right before the submit. `None` outside it.
    pub(crate) told_facts: Option<vike_model::InBarOrderFacts>,
    /// The closes of core-held stops that FIRED, until the cold sweep has judged how each ended
    /// (`CoreThread::sweep_core_held_stops`). Bounded by `FIRED_STOPS_MAX`. Not state: never hashed,
    /// snapped or journaled; empty at boot. A ring, oldest first: the fire past the bound drops the front and moves
    /// no other entry.
    pub(crate) fired_stops: Rare<VecDeque<OrderEmulationStopClose>, RARE_FIRED_STOPS>,
    /// A RE-ARMED core-held stop's arm id's key -> the refusal that re-armed it, its numbers taken out and the rest
    /// hashed to one number (`core_held::RefusalShape`): when that arm's close is refused the same way again, the sweep
    /// gives up instead of re-arming against a venue that refuses deterministically. Pruned to the live arms at each
    /// sweep. Not state: never hashed, snapped or journaled; empty at boot.
    pub(crate) stop_refusals: vike_execution::OrderKeyMap<super::core_held::RefusalShape>,
    /// The cancel-then-new modifies in flight (`apply/modify.rs`): empty unless a venue that cannot change a
    /// resting order in place is being asked to. Driven at the drain-loop boundary (one bit read per
    /// drained batch, never per message). Not state: never hashed, snapped or journaled; empty at boot.
    pub(crate) modifies: Rare<Vec<apply::modify::OrderModify>, RARE_MODIFIES>,
    /// The live legs a contingency fill sent a cancel to, watched for a DOUBLE FILL
    /// (`cold/contingency.rs`): empty unless a group resolved. Read at the drain-loop boundary (one
    /// bit per drained batch, never per message). Not state: never hashed, snapped or
    /// journaled; empty at boot.
    pub(crate) contingency_races:
        Rare<Vec<cold::contingency::ContingencyRace>, RARE_CONTINGENCY_RACES>,
    /// The live MOMENTS waiting for the bars they expect (decision 0307, `runtime/moment.rs`), at most one a venue,
    /// oldest first. Empty on a core whose venues hold one series each and whose mounts read no input, and on every
    /// replay core: one bit per bar message and per drained batch.
    pub(crate) open_moments: Rare<Vec<super::cold::moment::OpenMoment>, RARE_OPEN_MOMENTS>,
    /// The mounts' INPUTS (decision 0271's live half, `runtime/mount/inputs.rs`): every series key an input was opened on and
    /// each slot's inputs, parallel to `mounts` (`inputs.rs`'s `MountInputBook`). EMPTY on every core whose mounts read
    /// no input: one bit per bar message.
    pub(crate) inputs: Rare<super::inputs::MountInputBook, RARE_INPUTS>,
    /// The mounts whose folded trading status CHANGED, `(slot, before, after)`: noted by `refresh_status` and
    /// answered by each mount's policy at the drain-loop boundary (`run_mount_policies`). Empty but in a batch in
    /// which a status moved.
    pub(crate) mount_policy_due: Rare<
        Vec<(usize, vike_model::TradingStatus, vike_model::TradingStatus)>,
        RARE_MOUNT_POLICY_DUE,
    >,
    /// The live mount slots whose WARM START is still due (decision 0195's item 8, `cold/warm_start.rs`): set by the
    /// live doors (`spawn.rs`'s boot slots, `install_mount`), left by the warm start itself (`warm_mount`, at the
    /// mount's first start, its series' first seed after it, or its first live bar's intake) and by an unmount. Empty
    /// on every history core and once every live mount has met its first bar.
    pub(crate) mount_warm_due: Rare<Vec<usize>, RARE_MOUNT_WARM_DUE>,
    /// The indices of the engines a STOP left in the list (decision 0169, slice S2): tombstones. EMPTY on a core
    /// that never stopped an account, which is one bit on the lookups (`routing.rs`). An index is never
    /// reused or removed from here, and the engine stays where it is: it is the attribution key of
    /// everything it wrote. Read by the route-key lookup (a live engine of one key wins over a
    /// stopped one), the venue counts and the margin sweep; written only by `account_change.rs`.
    pub(crate) retired_engines: Rare<Vec<usize>, RARE_RETIRED_ENGINES>,
    /// The indices of the PLACEHOLDERS (`spawn.rs`'s `is_placeholder_engine`: a core's no-account primary, an account
    /// that did not start, decision 0305's ruling 3), stopped from birth and set at assembly only. Apart from
    /// [`Self::retired_engines`] on purpose: a placeholder's key never collides with an account's, so the route-key
    /// lookup keeps its fast path while only placeholders exist (`routing.rs`'s `engine_index_for_route_key`), and
    /// `is_retired` answers both.
    pub(crate) placeholders: Rare<Vec<usize>, RARE_PLACEHOLDERS>,
    /// **The LABELLED engines that hold a symbol `Command::AdmitSymbol` installed**, by routing index
    /// (see `CoreThread::rebuild_admitted_fanout`): the engines, beyond the one a venue's default account
    /// is, that the quote, trade and book arms of `dispatch` must also write. Empty on every process
    /// that admitted nothing into a labelled account (every process before decision 0173), so the arms
    /// pay one bit and nothing else. Rebuilt only by the cold paths, never on the fold.
    pub(crate) admitted_fanout: Rare<Vec<usize>, RARE_ADMITTED_FANOUT>,
    /// WHERE each gateway's per-account event ring stood at the last [`Ingest::GatewayEvent`] this
    /// core folded (journal v18): `(route key, cursor)`, one entry per account that ever delivered
    /// one, seeded at assembly from [`CoreConfig::gateway_cursors`] (the restored `Snapshot`'s and
    /// tail's) so an account that stays quiet keeps its cursor through the next `Snapshot`. Written only
    /// by the `GatewayEvent` arm, through [`vike_model::EventRingCursor::after`]; read only by
    /// [`CoreThread::write_snap`], which stamps it on the `Snapshot`. A linear scan: one entry per
    /// gateway account, and the arm that scans it is the trade link's, not the market-data lane's.
    /// NOT fenced state (outside `state_hash`) and empty forever on a box with no gateway.
    pub(crate) gateway_cursors: Vec<(AccountRef, vike_model::EventRingCursor)>,
    /// Latest venue-REPORTED per-position coin delta from each reconcile pass, keyed `(venue,
    /// symbol)` (Wave 5d). Upserted from every `PositionStatusReport` that carries a `delta`
    /// (Deribit `get_positions.delta` today); empty and inert for every other venue. Cloned into
    /// `CoreSnapshot::reconcile_coin_deltas` at every publish so the greeks tool can fold a
    /// Deribit perp/future leg via `coin_delta × spot` — `PositionView` is fills-derived and has
    /// no venue delta of its own.
    pub(crate) reconcile_coin_deltas: indexmap::IndexMap<vike_model::InstrumentKey, f64>,
    /// The `(venue, kind)` pairs a PAPER engine was let through where the venue's own row would have
    /// refused the reduce-only kind (`CoreThread::note_paper_admit`): what keeps the note that says so
    /// a once-per-pair line and not one per order. Bounded by the capability table (at most the
    /// roster's venues times five kinds, and only a row that lists fewer reduce-only kinds than it
    /// accepts ever adds one: two today). Not state: never hashed, snapped or journaled; empty at boot.
    pub(crate) paper_noted: std::collections::HashSet<(vike_model::Venue, vike_model::OrderType)>,
    /// The read model's copy of [`CoreHot::bars`], kept by `publish` (`sync_published_bars`): the map each
    /// snapshot clones, so a publish copies no history and rehashes no name. Keyed by each series' typed key
    /// (`vike_execution::CoreSnapshot::bars`), copied once when it is listed.
    pub(crate) published_bars: indexmap::IndexMap<SeriesKey, BarSeries>,
    /// Per mount slot: every route status it was told, so a changed route is told once. A slot's mount never
    /// changes ([`MountIds`] is append-only), so the record needs no id beside it.
    pub(crate) mount_told: Vec<Vec<vike_model::TradingStatus>>,
    /// Per-mount DELAY LABEL of its own `(venue, symbol)` stream (decision 0140), parallel to
    /// `mounts`. Written ONLY by the `Ingest::DataDelay` arm (and seeded from
    /// [`Self::data_delays`] when a mount arrives at runtime); each strategy dispatch COPIES it into
    /// `LiveBroker::data_delay`, an index into this vector and nothing more, so no per-tick lookup; a slot's step
    /// broker keeps its copy until the arm moves [`CoreHot::mount_trading_gen`], so a bar step copies nothing.
    /// `None` = no label stated. Information, never a gate. The step bodies (`bar_step_call!`, `tick_step_call!`,
    /// `deliver_to_slot_as`) read it only in a debug assert that the broker's copy is the slot's.
    pub(crate) mount_delays: Vec<Option<vike_model::StreamDelay>>,
    /// The typed answers whose fold panicked (`fold_book_in_place`, `fold_born_general`: a born order's answers the
    /// panic left unfolded too), each with its engine: said by the panic's drain
    /// (`drain_poisoned`) as a lost event is. Empty but there. The fold's guards (`ingest.rs`'s `AnswerInFlight`,
    /// `BornInFlight`) hold the place of [`CoreThread::cold`], not this list: only a panic loads it.
    pub(crate) lost_book_answers: Vec<(usize, vike_execution::BookEvent)>,
    /// **The orders a PREVIOUS session left resting, ONE entry each, with its step** (`restore.rs`'s
    /// `OrderStageRestore`): keyed by the KEY its line's id was parsed to once where it loaded (never a rendered text),
    /// in the order filed, its ownership line beside its step. The input of the reconcile pass's restore hook
    /// (`CoreThread::restore_orders_at_pass`; its module doc has the verdicts), which SPENDS an entry not judged yet
    /// (adopted, gone) or moves its step (unproven, an operator's adopted, filled while down). Filled at assemble (a
    /// mount with no slot's, `AwaitsMount`) and by `CoreThread::restore_owned_order` (a slot's, at assemble and at a
    /// bind); an entry leaves at its verdict, at its order's terminal prune (`forget_pruned_mount_order`, any step), at
    /// its mount's unmount (a step not judged yet) and at an operator's order's end. Holds only the waiting mounts'
    /// entries when [`CoreConfig::restore_orders_off`] is on, and nothing on a first boot. Entries with `None` facts
    /// are here too (an old line): the consumer decides what an entry without a venue can be matched by. Not state:
    /// never hashed, snapped or journaled. Its three bits: [`RareRestore`].
    ///
    /// A row says what the file REMEMBERS, not what is live: its `oid` is the id the order was filed back under at the
    /// restore (the line's, or one minted then for an old line), its `tag` the label it was placed with.
    pub(crate) restored_orders: RareRestore,
    /// Live-runtime OTO/OCO: the ONE shared contingency resolver ([`vike_execution::ContingencyCoreBook`], the law of
    /// `vike_execution::ContingencyBook`), keyed by the order's NUMBER (plan D's N4′: every leg is numbered at its
    /// lowering, a held one too). Records a leg's linkage the instant a linked/bracket order is
    /// submitted; on a leg's FILL it arms held OTO children (released via `held_orders`) and returns
    /// the OCO siblings to cancel. EMPTY for every non-bracket run — plain orders are never inserted,
    /// so the whole feature is one read of its bit, [`RARE_CONTINGENCY`], away on the byte-identical path.
    pub(crate) contingency: Rare<ContingencyCoreBook, RARE_CONTINGENCY>,
    /// EVERY emulated order the core holds, in one entity (decision 0275): the trigger kinds' books
    /// and arm rows, and the working parents with their laws and live children. The contract is
    /// `emulated.rs`'s module doc; the trigger law is `crate::emulator`'s. Its two bits: [`RARE_EMULATED_ARMS`] and
    /// [`RARE_EMULATED_WORKING`] ([`RareEmulation`]).
    pub(crate) emulated: RareEmulation,
    /// Deadline timer wheel (audit co6), advanced ONCE per drain-loop boundary — NEVER per message,
    /// so the p99<10µs fold is untouched. Empty by default (one read of its bit, [`RARE_TIMERS`], keeps the
    /// wheel-free path byte-identical); armed with a self-rescheduling [`TimerKind::StuckSweep`] only
    /// when the watchdog (`submit_ack_timeout`) is enabled. See `CoreThread::drive_due_timers`.
    pub(crate) timers: Rare<TimerWheel<TimerKind>, RARE_TIMERS>,
    /// The delay label each `(venue, symbol)` last reported, by the pair's typed key (a lookup hashes the venue's
    /// byte and the symbol's stored hash, no text read, nothing allocated). Written only by the
    /// `Ingest::DataDelay` arm; read once per submit, where `lower_submit` stamps
    /// `OrderRequest::data_delay` (one read of its bit, [`RARE_DATA_DELAYS`], on a core whose feeds label nothing,
    /// which is every core but an IBKR one today), and when a runtime mount arrives. ⚠ The stream is NOT a
    /// key: ONE labelling stream per symbol is assumed (`runtime/data_delay.rs`'s module doc, "One
    /// labelling stream per symbol"); a second one on a symbol would be last-writer-wins. Hashed by the seedless
    /// `vike_marketdata::WordHash`: a key is an instrument this core's feeds subscribed, and nothing walks the map.
    pub(crate) data_delays: Rare<
        std::collections::HashMap<
            vike_model::InstrumentKey,
            vike_model::StreamDelay,
            std::hash::BuildHasherDefault<vike_marketdata::WordHash>,
        >,
        RARE_DATA_DELAYS,
    >,
    /// Per-mount resolved [`MountBudget`] (steal/core-per-mount-budget), parallel to `mounts`, copied
    /// from [`CoreConfig::mount_budgets`] at assemble. `None` for a mount with no budget. Its bit,
    /// [`RARE_MOUNT_LEVERAGE_CAP`], is set while some slot's budget caps its leverage ([`MountBudgets`]).
    pub(crate) mount_budget: Rare<MountBudgets, RARE_MOUNT_LEVERAGE_CAP>,
}

/// Fold-thread-only record of one held reconcile alert (Task 17): the full proposed events
/// (folded verbatim on confirm) plus the metadata `Self::reconcile_block` needs to build its
/// `ReconcileAlertView` projection, and the `route_key` needed to re-resolve the routing engine index
/// at confirm time (indices are NOT stored directly — cheap to recompute via
/// `engine_index_for_route_key`, and robust if that ever became less than perfectly stable).
///
/// ⚠ **`venue` and `route_key` are stored SEPARATELY, and this record is why.** An operator confirm
/// arrives minutes to hours after the pass that raised the alert, and `Self::confirm_reconcile` folds
/// the held `proposed_events` into whichever engine this record resolves — so a single string here
/// would be a ROUTING decision made at pass time, kept, and re-applied later under the name of a
/// canonical venue. `venue` keeps the jobs that are genuinely about the EXCHANGE (the
/// operator-facing label, the capability row), so collapsing the two would force one of them to be
/// wrong for a second account of one exchange: route by `venue` and the approved events fold into
/// the FIRST account's book, or label by `route_key` and the operator-facing venue becomes a string
/// `vike_model::VENUES` does not contain.
///
/// ⚠ **The DEDUP IDENTITY below is NOT one of `venue`'s jobs, and this doc said it was.** It
/// carries BOTH strings (`vike_execution::recon::ReconcileHeldId`), because a `dedup_key` names an instrument and a
/// side and never a book: fifty accounts of one exchange holding `position:BTCUSDT:Both` produced
/// fifty EQUAL identities, so the first account's row absorbed all fifty — refreshed with whichever
/// leg ran last while its `route_key` still named the first account — and one confirm folded
/// another account's fills into the wrong book. Identity is per ACCOUNT; labelling is per venue.
pub(crate) struct ReconcileHeldAlert {
    /// The CANONICAL exchange (`vike_model::VENUES`), typed — the operator-facing label, said as its word. NEVER the
    /// routing input, and (since the identity below learned to carry the account) never the whole
    /// of this row's dedup identity either.
    pub(crate) venue: vike_model::Venue,
    /// The ENGINE this alert's `proposed_events` fold into on confirm — carried verbatim from the
    /// pass that raised it (`ReconcileReports::route`), so the confirm lands where the pass would
    /// have. Equal to `venue` for a venue's SOLE account — which is every alert a box with no
    /// `[accounts]` table can raise — and the labelled account's own key otherwise.
    pub(crate) route_key: AccountRef,
    pub(crate) kind: ReconcileDivergenceKind,
    pub(crate) detail: String,
    /// [`Self::detail`]'s twin (`vike_execution::recon::ReconAlert::detail_says`), refreshed with it and published
    /// as `ReconcileAlertView::detail_says`.
    pub(crate) detail_says: Arc<vike_errors::KeptError>,
    pub(crate) proposed_events: Vec<Event>,
    /// Order-loss recovery payload (recon `JournalDivergence`): venue orders to RE-REGISTER into
    /// local state on confirm, via `Engine::reregister_orders` (insert-only). Empty for
    /// every other alert.
    pub(crate) recover_orders: Vec<vike_model::OrderStatusReport>,
    /// `OrphanLocalPosition` only: the LOCAL position the venue never reported, which a confirm
    /// drops at the position's own average price (`CoreThread::confirm_reconcile`). `None` for every
    /// other kind. Refreshed with the row, because the local qty may have moved between passes.
    pub(crate) orphan_position: Option<vike_execution::recon::ReconcileOrphanPosition>,
    /// A `PositionDrift` / `PositionOnlyExternal` held because its venue row has no usable price and
    /// is not flat: no confirm may book it (`CoreThread::confirm_reconcile` REFUSES). Refreshed with the row.
    pub(crate) confirm_refused: bool,
    /// `UnknownOrder` only: the order client id the venue reports and the symbol it rests on
    /// (`vike_execution::recon::ReconAlert::reported_order`), what an unheld cancel names this row by and
    /// `CoreThread::cancel_reconcile_order` sends; `None` when the report carries no order client id. Refreshed with the row.
    pub(crate) reported_order: Option<vike_execution::RestoredOrder>,
    /// A priced `PositionDrift` / `PositionOnlyExternal`, or an unpriced one whose confirm is refused or that a missed
    /// fill nets, only (`vike_execution::recon::ReconAlert::resize_from`): the book its legs resize from, which
    /// `CoreThread::confirm_reconcile` requires unmoved, and its symbol and the venue's figure, by which
    /// `CoreThread::prune_gone_position_rows` drops the row once the venue holds none of it. Refreshed with the row.
    pub(crate) resize_from: Option<vike_execution::recon::ReconcileOrphanPosition>,
    /// The symbol a pass must have read to judge this row (`vike_execution::recon::ReconAlert::read_symbol`: a
    /// position's, a missed fill's, a venue order's), read by `reconcile_pass::pass_judges`. Refreshed with the row.
    pub(crate) read_symbol: Option<vike_marketdata::Symbol>,
    /// This row's DEDUP IDENTITY — a later pass re-raising the same divergence REFRESHES this row
    /// in place (same confirm id, freshened payload) instead of appending a new one.
    ///
    /// ⚠ This used to be `vike_execution::recon::ReconAlert::dedup_key`, an `Option` that only SOME
    /// kinds set, and an alert without one appended a row EVERY PASS with a fresh id. Nothing caps,
    /// prunes or retains this store — `shift_remove` fires only on an operator confirm — so an
    /// un-keyed divergence that nothing heals grew it without bound: measured on the CI box, alert id
    /// 337 at 00:00 → 815 at 06:59 on 2026-08-25, ~65 rows/hour ≈ 1,560/day, every one of them the
    /// same two divergences, each holding its own `proposed_events` and each projected into every
    /// published `CoreSnapshot` by `Self::reconcile_block`. `vike_execution::recon::ReconcileHeldId` is the stable name
    /// those alerts never carried; where a `dedup_key` DOES exist it still decides alone, so this
    /// is a strict generalization of the old match rather than a different rule.
    pub(crate) identity: vike_execution::recon::ReconcileHeldId,
    /// The sequence (`reconcile_pass::ReconcilePassMark::seq`) of the last pass of this row's account that raised
    /// it. A row whose account has moved on to a later pass that COVERED its kind and did not raise
    /// it is stale: removed by `CoreThread::prune_stale_reconcile`, refused by `confirm_reconcile`.
    pub(crate) raised_sequence: u64,
    /// The row's payload was filed BETWEEN passes (`CoreThread::hold_nothing_to_reduce`'s claim), so no streak
    /// confirmed it: the next pass's first sighting of its divergence may be its own, and the row stands while that
    /// is pending (`reconcile_pass::is_stale`). `false` once a pass raises it.
    pub(crate) filed_between_passes: bool,
}
