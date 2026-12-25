//! The ONE contingency resolver: OTO arm-on-fill, OCO cancel-sibling and OUO reduce-sibling,
//! resolved identically on EVERY lane that fills orders. A lane-dependent law once left a
//! take-profit resting on a flat book after its protective stop fired, so one wide bar could fire
//! both and open a spurious reversed position. One resolver, two linkage shapes:
//!
//! - **order-client-id-linked** ([`ContingencyBook`]): explicit `parent`/`linked` ids and a
//!   [`ContingencyType`] on the order request (what `vike_model::build_bracket` and
//!   `vike_model::build_order_list` emit). The paper book keys it by order client id, the backtest
//!   `OrderBrokerSimulator` by its order-list legs' handles.
//! - **kind-linked** ([`is_protective_exit_sibling`]): the id-less implicit bracket the backtest
//!   `OrderBrokerSimulator` arms via `OrderResting::stop` — after a protective-stop fill flattens the
//!   position, its OCO siblings are BY KIND the closing-side resting `Limit`/`LimitClose`/
//!   `TakeProfit` exits.
//!
//! Both callers keep their own book mechanics (resting order storage, event emission); this
//! module owns only the DECISION — which children arm, which siblings cancel — so the two lanes
//! structurally cannot disagree.
//!
//! **The links are keyed by whatever names a leg on its lane** (`ContingencyLinks`, generic over its key `K`): the
//! paper book and the backtest simulator by text (their legs' order client ids and handles, [`ContingencyBook`]), the
//! live core by the order's NUMBER ([`ContingencyCoreBook`], [`OrderCoreId`]: plan D's N4′, the owner's 2026-12-02 "no
//! hash of an order's identity in the core"; a held leg is numbered at its mint like every other order). Each lane's
//! methods are compiled HERE, once, as non-generic types: a copy compiled into the crate that builds the core moved its
//! strategy step (`step_mount_on_bar_over` +4 instructions a bar with no order placed, plan D's N4), so every lane calls
//! the one compiled here. The law reads keys only for equality, so every lane resolves alike. The legs are a short
//! list in insertion order (a book holds the legs of the groups in flight), found by a walk: no hash on any lane.
//!
//! **Two in-bar laws of an order list live here too, once** (the owner's no-dup rule): which leg is an order-list
//! ENTRY ([`ContingencyKeyBook::is_list_entry`]) and what the legs filled earlier in ONE fill pass leave the next one
//! ([`ContingencyKeyBook::in_pass`], [`ContingencyInPass`]). The paper book asks them; the simulator's copies
//! (`vike_simulator`'s `OrderBrokerSimulator::is_group_entry` and `OrderBrokerSimulator::group_leg_size`) wait for its
//! move onto them.

use vike_model::orders::client_id::OrderIdKey;
use vike_model::{ContingencyType, OrderClientId, OrderKind};

use crate::OrderCoreId;
use crate::execution_engine::LinkedExits;

/// One order's linkage: `kind` = how its fill acts on `linked` (an `Ouo` leg's fill reduces them,
/// any other cancels them); `parent` = the OTO entry that arms it; `linked` = its siblings, plus its
/// own children on an entry; `active` = whether it may fill yet (entries start active, held exits
/// start inactive until the parent's fill arms them).
#[derive(Debug, Clone)]
struct Link<K> {
    kind: ContingencyType,
    parent: Option<K>,
    linked: Vec<K>,
    active: bool,
}

/// Whether `parent` names the order `order_client_id`.
fn is_parent<K: PartialEq>(parent: &Option<K>, order_client_id: &K) -> bool {
    parent.as_ref() == Some(order_client_id)
}

/// The type a leg whose request states none has: what its shape gives (`Oto` for an entry, `Oco`
/// for an exit), the type `vike_model::build_bracket` states for each, and the law the book applied
/// before it knew types (only `Ouo` resolves differently).
fn shape_kind<K>(parent: &Option<K>) -> ContingencyType {
    if parent.is_some() { ContingencyType::Oco } else { ContingencyType::Oto }
}

/// One recorded leg as [`ContingencyBook::snapshot`] captures it, in the arguments
/// [`ContingencyBook::insert_active`] restores it from.
#[derive(Debug, Clone, PartialEq)]
pub struct ContingencyLegSnapshot<K = OrderClientId> {
    pub order_client_id: K,
    /// `None` where the leg's shape gives its type (`OTO` for an entry, `OCO` for an exit: each of a
    /// bracket's three legs), so a `Snapshot` of a bracket keeps the bytes it had before the book knew
    /// types; `Some` for an OUO leg and for an OCO leg with no parent.
    pub kind: Option<ContingencyType>,
    pub parent: Option<K>,
    pub linked: Vec<K>,
    pub active: bool,
}

/// What one fill resolves to ([`ContingencyBook::on_fill`]), each list in `linked` order: the legs to
/// CANCEL (the filled leg is OCO, or OTO with siblings) and the legs to REDUCE by the filled quantity
/// (it is OUO). The caller holds the sizes and prices, so it applies the reduce: by the filled quantity
/// IN TOTAL over those legs, as [`spend_ouo_reduce`] spends it.
#[derive(Debug, Clone, PartialEq)]
pub struct ContingencyResolution<K = OrderClientId> {
    pub cancel: Vec<K>,
    /// `(order client id, by)`: a leg the fill reduces, `by` the quantity the filled leg just filled (the total
    /// [`spend_ouo_reduce`] spends over every listed leg, never each leg's own reduction).
    pub reduce: Vec<(K, f64)>,
}

impl<K> Default for ContingencyResolution<K> {
    fn default() -> Self {
        ContingencyResolution { cancel: Vec::new(), reduce: Vec::new() }
    }
}

/// What the legs filled EARLIER in one fill pass leave the leg the pass reaches next ([`ContingencyKeyBook::in_pass`]):
/// the links the fill's own resolution ([`ContingencyKeyBook::on_fill`]) could not act on, the leg having left its book
/// for the pass already. The caller does what it says (a cancel, a resize).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ContingencyInPass {
    /// No sibling of it filled earlier in the pass, or the OUO fills before it reached none ([`ouo_leg_left_alone`]):
    /// it fills its size.
    Whole,
    /// An OUO leg: it fills what its earlier siblings' fills left of its size ([`ouo_leg_left_alone`]).
    Reduced(f64),
    /// An OCO sibling of an earlier fill, however much the cap left it, or a leg after a fill that SHARES its quantity
    /// (a ladder's target after its stop): it ends unfilled.
    EndsOco,
    /// An OUO leg its earlier siblings' fills left nothing: it ends unfilled.
    EndsOuo,
}

/// The OUO law's size step: what is left of a leg of `qty` reduced by `by`, `None` when nothing is,
/// and that leg is then cancelled. "Nothing" is the paper book's own `~0` size (`1e-12`).
fn reduced_quantity(qty: f64, by: f64) -> Option<f64> {
    let left = qty - by;
    (left > 1e-12).then_some(left)
}

/// The OUO law's spend, ONE copy for the core, the paper book and the simulator: one OUO leg's fill
/// of `by` reduces its resting siblings `legs` (`(the lane's key, price, qty)`) by `by` IN TOTAL, never each by
/// `by`, spent from the leg FARTHEST from `from_price` (where the filled leg filled) first. So a ladder's
/// stop filling `q` takes `q` off its farthest targets, and a target filling `q` takes `q` off its one
/// sibling, the stop. Returns each leg the spend reached, in spend order, with what is left of it
/// (`reduced_quantity`; `None` = nothing is, cancel it); a leg it did not reach is not listed. Equal
/// distances keep the order the legs came in (a stable sort), which every lane gives as
/// [`ContingencyResolution::reduce`]'s, the group's `linked` order: a key is never compared here, since an
/// [`OrderIdKey`]'s order differs between tables and text order puts `…a10` before `…a9`. A `by` at or under `1e-12`
/// (NaN and a negative included) reaches nothing.
pub fn spend_ouo_reduce<K>(
    by: f64,
    from_price: f64,
    legs: Vec<(K, f64, f64)>,
) -> Vec<(K, Option<f64>)> {
    let spent =
        spend_by_place(by, from_price, legs.iter().map(|&(_, px, qty)| (px, qty)).collect());
    let mut keys: Vec<Option<K>> = legs.into_iter().map(|(key, ..)| Some(key)).collect();
    spent.into_iter().filter_map(|(at, left)| Some((keys[at].take()?, left))).collect()
}

/// [`spend_ouo_reduce`] over each leg's `(price, qty)`, a leg it reached named by its place in `legs`. Not generic on
/// purpose: the spend compiles once, here, whatever key a lane spends by. A copy compiled into each lane re-dealt this
/// crate's codegen units and cost `RiskGate::judged` 2 instructions an order (F0 2026-12-12, `core` +0.10 instr/bar).
fn spend_by_place(by: f64, from_price: f64, legs: Vec<(f64, f64)>) -> Vec<(usize, Option<f64>)> {
    let away = |px: f64| (px - from_price).abs();
    let mut order: Vec<usize> = (0..legs.len()).collect();
    order.sort_by(|&a, &b| away(legs[b].0).total_cmp(&away(legs[a].0)));
    let mut left = by;
    let mut spent = Vec::new();
    for at in order {
        let Some(rest) = spend_leg(&mut left, legs[at].1) else { break };
        spent.push((at, rest));
    }
    spent
}

/// One leg's step of a spend with `left` still to spend: `None` when nothing is (at or under `1e-12`, NaN and a
/// negative included: the spend stops there), else what is left of the leg of `qty` once it takes what it can
/// ([`reduced_quantity`]), `left` less that.
fn spend_leg(left: &mut f64, qty: f64) -> Option<Option<f64>> {
    if left.max(0.0) <= 1e-12 {
        return None; // NaN.max(0.0) is 0.0
    }
    let take = qty.min(*left);
    *left -= take;
    Some(reduced_quantity(qty, take))
}

/// The OUO law's CHOICE, ONE copy for the core (`resize_ouo_siblings`), the paper book and the simulator: one OUO leg's
/// fill of `by` at `from_price` reduces its resting siblings `legs` (`(the lane's key, price, qty)`) by `by` IN TOTAL
/// when the filled leg `shares` its fill (a ladder's stop, [`ContingencyBook::ouo_shares_its_fill`]:
/// [`spend_ouo_reduce`]), else each leg by `by`, spent alone (its step, [`ouo_leg_left_alone`]'s). Returns each leg
/// the spend reached with what is left of it (`None` = nothing is, cancel it); a leg it did not reach is not listed,
/// so a `by` at or under `1e-12` (NaN and a negative included) touches none.
pub fn ouo_sibling_sizes<K>(
    shares: bool,
    by: f64,
    from_price: f64,
    legs: Vec<(K, f64, f64)>,
) -> Vec<(K, Option<f64>)> {
    if shares {
        return spend_ouo_reduce(by, from_price, legs);
    }
    legs.into_iter().filter_map(|(key, _, qty)| Some((key, spend_leg(&mut { by }, qty)?))).collect()
}

/// What is left of one OUO leg of `qty` spent ALONE by a fill of `by` ([`ouo_sibling_sizes`]' step when the fill does
/// not share): `None` when nothing is (cancel it), `qty` itself when the spend reaches it not (a `by` at or under
/// `1e-12`, NaN and a negative included). [`spend_ouo_reduce`]'s step on one leg, with no list to allocate.
pub fn ouo_leg_left_alone(by: f64, qty: f64) -> Option<f64> {
    spend_leg(&mut { by }, qty).unwrap_or(Some(qty))
}

/// The contingency links under a lane's key `K` (this module's doc): records each contingent order's linkage and
/// resolves OTO/OCO/OUO on every fill. Plain (link-free) orders are never inserted, so a book with no
/// brackets stays empty and every resolver call is a cheap no-op.
///
/// A list in insertion order (what the `IndexMap` it replaced kept): sibling-cancel order is the `linked` list's own
/// order, but the arm sweep and [`Self::children_of`] walk the legs, and insertion order keeps both deterministic
/// (reproducible event streams). A re-insert of a held key keeps its place, a removal shifts the rest up.
#[derive(Debug)]
struct ContingencyLinks<K> {
    entries: Vec<(K, Link<K>)>,
}

impl<K> Default for ContingencyLinks<K> {
    fn default() -> Self {
        ContingencyLinks { entries: Vec::new() }
    }
}

impl<K: Clone + PartialEq> ContingencyLinks<K> {
    /// The place of `order_client_id`'s leg in the list.
    fn position(&self, order_client_id: &K) -> Option<usize> {
        self.entries.iter().position(|(k, _)| k == order_client_id)
    }

    /// The link of `order_client_id`'s leg.
    fn get(&self, order_client_id: &K) -> Option<&Link<K>> {
        self.entries.iter().find(|(k, _)| k == order_client_id).map(|(_, l)| l)
    }

    /// File `link` under `key`: in its place when the key is held, else last.
    fn put(&mut self, key: K, link: Link<K>) {
        match self.position(&key) {
            Some(at) => self.entries[at].1 = link,
            None => self.entries.push((key, link)),
        }
    }

    fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn contains(&self, order_client_id: &K) -> bool {
        self.position(order_client_id).is_some()
    }

    fn insert_active(
        &mut self,
        order_client_id: K,
        kind: Option<ContingencyType>,
        parent: Option<K>,
        linked: Vec<K>,
        active: bool,
    ) {
        let kind = kind.unwrap_or_else(|| shape_kind(&parent));
        self.put(order_client_id, Link { kind, parent, linked, active });
    }

    fn snapshot(&self) -> Vec<ContingencyLegSnapshot<K>> {
        self.entries
            .iter()
            .map(|(order_client_id, l)| ContingencyLegSnapshot {
                order_client_id: order_client_id.clone(),
                kind: Some(l.kind).filter(|k| *k != shape_kind(&l.parent)),
                parent: l.parent.clone(),
                linked: l.linked.clone(),
                active: l.active,
            })
            .collect()
    }

    fn remove(&mut self, order_client_id: &K) {
        if let Some(at) = self.position(order_client_id) {
            self.entries.remove(at);
        }
    }

    fn clear(&mut self) {
        self.entries.clear();
    }

    fn rename(&mut self, old: &K, new: &K) {
        if old == new || !self.contains(old) {
            return;
        }
        let swap = |id: &mut K| {
            if *id == *old {
                *id = new.clone();
            }
        };
        let entries = std::mem::take(&mut self.entries);
        for (order_client_id, mut link) in entries {
            if let Some(parent) = link.parent.as_mut() {
                swap(parent);
            }
            link.linked.iter_mut().for_each(swap);
            let key = if order_client_id == *old { new.clone() } else { order_client_id };
            self.put(key, link);
        }
    }

    fn is_held(&self, order_client_id: &K) -> bool {
        self.get(order_client_id).is_some_and(|l| !l.active)
    }

    fn parent_of(&self, order_client_id: &K) -> Option<&K> {
        self.get(order_client_id).and_then(|l| l.parent.as_ref())
    }

    fn linked_of(&self, order_client_id: &K) -> &[K] {
        self.get(order_client_id).map_or(&[], |l| l.linked.as_slice())
    }

    fn kind_of(&self, order_client_id: &K) -> Option<ContingencyType> {
        self.get(order_client_id).map(|l| l.kind)
    }

    fn is_list_entry(&self, order: &K, reduce_only: bool) -> bool {
        !reduce_only && self.contains(order) && self.parent_of(order).is_none()
    }

    fn in_pass(&self, order: &K, size: f64, earlier: &[(K, f64, bool)]) -> ContingencyInPass {
        let siblings = self.siblings_of(order);
        let earlier: Vec<&(K, f64, bool)> =
            earlier.iter().filter(|(c, ..)| siblings.contains(c)).collect();
        if earlier.is_empty() {
            return ContingencyInPass::Whole;
        }
        let ouo = self.kind_of(order) == Some(ContingencyType::Ouo);
        if !ouo || earlier.iter().any(|(_, _, shares)| *shares) {
            return ContingencyInPass::EndsOco;
        }
        let by: f64 = earlier.iter().map(|(_, q, _)| q).sum();
        // the leg spent alone, as `ouo_sibling_sizes` spends each OUO leg: a `by` that reaches none (dust, NaN, a
        // negative) leaves it whole and says nothing, as the core's resize leaves a sibling a dust fill did not reach
        match ouo_leg_left_alone(by, size) {
            None => ContingencyInPass::EndsOuo,
            Some(left) if left == size => ContingencyInPass::Whole,
            Some(left) => ContingencyInPass::Reduced(left),
        }
    }

    fn ouo_shares_its_fill(&self, order_client_id: &K) -> bool {
        let siblings: Vec<K> =
            self.siblings_of(order_client_id).into_iter().filter(|s| self.contains(s)).collect();
        siblings.len() > 1
            && siblings.iter().all(
                |s| matches!(self.siblings_of(s).as_slice(), [only] if only == order_client_id),
            )
    }

    fn children_of(&self, parent: &K) -> Vec<K> {
        self.entries
            .iter()
            .filter(|(_, l)| is_parent(&l.parent, parent))
            .map(|(order_client_id, _)| order_client_id.clone())
            .collect()
    }

    fn siblings_of(&self, order_client_id: &K) -> Vec<K> {
        let Some(link) = self.get(order_client_id) else {
            return Vec::new();
        };
        // A plain loop in `linked`'s order, not `clone().into_iter().filter().collect()`: that collect is std's in-place
        // `try_fold`, which a build's unit merge can leave out of line (F0 2026-12-25, `sampled-core 100000 group`: 54
        // instructions a call, +8.28 instr/bar; the loop: -4.81 instr/bar under the chain inlined).
        let mut siblings = Vec::with_capacity(link.linked.len());
        for sib in &link.linked {
            if !self.get(sib).is_some_and(|l| is_parent(&l.parent, order_client_id)) {
                siblings.push(sib.clone());
            }
        }
        siblings
    }

    fn linked_exits(&self, order_client_id: &K) -> Option<LinkedExits<K>> {
        let members = match self.parent_of(order_client_id) {
            Some(parent) => self.children_of(parent),
            None if self.contains(order_client_id) => std::iter::once(order_client_id.clone())
                .chain(self.siblings_of(order_client_id))
                .collect(),
            None => return None,
        };
        if members.len() < 2 {
            return None;
        }
        let links =
            |a: &K, b: &K| self.siblings_of(a).contains(b) || self.siblings_of(b).contains(a);
        let mut sets: Vec<Vec<K>> = Vec::new();
        for m in members {
            match sets.iter_mut().find(|set| set.iter().all(|x| !links(x, &m))) {
                Some(set) => set.push(m),
                None => sets.push(vec![m]),
            }
        }
        let own = sets.iter().position(|set| set.contains(order_client_id))?;
        Some(LinkedExits { sets, own })
    }

    fn on_fill(&mut self, filled_order_client_id: &K, filled_qty: f64) -> ContingencyResolution<K> {
        for (_, l) in self.entries.iter_mut() {
            if is_parent(&l.parent, filled_order_client_id) && !l.active {
                l.active = true;
            }
        }
        let Some(kind) = self.kind_of(filled_order_client_id) else {
            return ContingencyResolution::default();
        };
        let siblings = self.siblings_of(filled_order_client_id);
        if kind == ContingencyType::Ouo {
            ContingencyResolution {
                cancel: Vec::new(),
                reduce: siblings.into_iter().map(|s| (s, filled_qty)).collect(),
            }
        } else {
            ContingencyResolution { cancel: siblings, reduce: Vec::new() }
        }
    }
}

/// The order-client-id-linked contingency ledger of the lane that names a leg by text (the simulator's handles): the
/// links under [`OrderClientId`] (this module's doc), each method compiled here.
/// Plain (link-free) orders are never inserted, so a book with no brackets stays empty and every resolver call is a
/// cheap no-op.
#[derive(Debug, Default)]
pub struct ContingencyBook(ContingencyLinks<OrderClientId>);

impl ContingencyBook {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Is `order_client_id` a recorded leg of some contingency group? (Membership only — see [`Self::is_held`]
    /// for the armed/held distinction.)
    pub fn contains(&self, order_client_id: &OrderClientId) -> bool {
        self.0.contains(order_client_id)
    }

    /// Record one contingent order's linkage, `kind` its request's `contingency_type` (`None` takes
    /// the type its shape gives: `OTO` for an entry, `OCO` for an exit). A held exit (has a `parent`)
    /// starts INACTIVE and arms on the parent's fill; an entry (no parent) is active immediately.
    pub fn insert(
        &mut self,
        order_client_id: impl Into<OrderClientId>,
        kind: Option<ContingencyType>,
        parent: Option<OrderClientId>,
        linked: Vec<OrderClientId>,
    ) {
        let active = parent.is_none();
        self.0.insert_active(order_client_id.into(), kind, parent, linked, active);
    }

    /// Restore one entry with an EXPLICIT `active` flag — the [`Self::insert`] twin a crash-restart
    /// re-seed uses (replaying a `Snapshot`'s captured book, never the live submit path). `insert`
    /// derives `active` from `parent.is_none()`, which would silently re-HOLD a child its parent's
    /// fill had already ARMED before the crash. `kind` is as [`Self::snapshot`] gave it.
    pub fn insert_active(
        &mut self,
        order_client_id: impl Into<OrderClientId>,
        kind: Option<ContingencyType>,
        parent: Option<OrderClientId>,
        linked: Vec<OrderClientId>,
        active: bool,
    ) {
        self.0.insert_active(order_client_id.into(), kind, parent, linked, active);
    }

    /// Snapshot every recorded entry in insertion order — the durable capture a `Snapshot` rides so a
    /// restart can re-seed the book (via [`Self::insert_active`]) with the same arm/cancel iteration
    /// order the live book had.
    pub fn snapshot(&self) -> Vec<ContingencyLegSnapshot> {
        self.0.snapshot()
    }

    /// Drop `order_client_id`'s linkage (the order left the resting book: filled / canceled / expired).
    /// Unknown order client id = no-op. The survivors keep their insertion order.
    pub fn remove(&mut self, order_client_id: &OrderClientId) {
        self.0.remove(order_client_id);
    }

    /// Drop EVERY entry — the mass-cancel-all twin (the caller also clears its held-order map).
    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Re-key the leg `old` as `new`, everywhere it appears: its own entry (it keeps its place in the
    /// insertion order, so the arm and cancel iteration is unchanged) and every `parent` / `linked`
    /// reference to it. The cancel-then-new modify (`vike-core`'s `runtime/apply/modify.rs`, through
    /// [`ContingencyCoreBook::rename`]) uses it so that the replacement of a bracket's stop IS that leg to its
    /// siblings. Unknown `old` = no-op.
    pub fn rename(&mut self, old: &OrderClientId, new: &OrderClientId) {
        self.0.rename(old, new);
    }

    /// Is `order_client_id` a HELD exit — linked, and not yet armed by its parent's fill? A held order
    /// must not fill. Orders with no entry (every plain order) are never held.
    pub fn is_held(&self, order_client_id: &OrderClientId) -> bool {
        self.0.is_held(order_client_id)
    }

    /// This leg's OTO parent id, if any — a protective EXIT has one (the entry that arms it); an
    /// entry has `None`. Used to tell a dead protective exit from a dead entry when surfacing an alert.
    pub fn parent_of(&self, order_client_id: &OrderClientId) -> Option<&OrderClientId> {
        self.0.parent_of(order_client_id)
    }

    /// This leg's type (its shape's when its request stated none), `None` for an order client id not in the book.
    pub fn kind_of(&self, order_client_id: &OrderClientId) -> Option<ContingencyType> {
        self.0.kind_of(order_client_id)
    }

    /// Does a fill of the OUO leg `order_client_id` SHARE its quantity over its siblings ([`spend_ouo_reduce`]
    /// over all of them: a ladder's stop against its targets, each of which links `order_client_id` alone, so each
    /// holds a PART of what `order_client_id` covers), or reduce EACH sibling by it (any other OUO group, IB's
    /// OUO: every leg covers the same size)? Only the siblings still in the book count (a filled target
    /// has left it), and a leg with one sibling answers alike either way.
    pub fn ouo_shares_its_fill(&self, order_client_id: &OrderClientId) -> bool {
        self.0.ouo_shares_its_fill(order_client_id)
    }

    /// The recorded direct children of `parent` (insertion order) — the expire/cancel cascade's
    /// walk step (a child whose parent terminated without filling can never arm).
    pub fn children_of(&self, parent: &OrderClientId) -> Vec<OrderClientId> {
        self.0.children_of(parent)
    }

    /// The OCO siblings of `order_client_id` — its `linked` ids that are NOT its own children — in `linked`
    /// order, resolved WITHOUT arming or mutating anything (the read-only twin of the sibling half
    /// of [`Self::on_fill`]). A dying protective exit resolves its surviving partner off this SAME
    /// linkage a fill would, so the terminal-cancel and fill-cancel paths cannot disagree on who
    /// the sibling is. Unknown order client id (or one with no `linked` ids) ⇒ empty.
    pub fn siblings_of(&self, order_client_id: &OrderClientId) -> Vec<OrderClientId> {
        self.0.siblings_of(order_client_id)
    }

    /// The linked group of the leg `order_client_id` as the spot rule counts it ([`LinkedExits`],
    /// [`vike_risk::cash_oversell_refusal`]): the exits under its parent (with none, it and the legs
    /// it links), in sets of legs that do not link one another (a ladder's targets each hold a part,
    /// so they sum) whose sets are alternatives (the stop, or the targets). `None` for a leg with no
    /// group. ONE copy for the live core's contingency drive and the backtest `OrderBrokerSimulator`.
    pub fn linked_exits(&self, order_client_id: &OrderClientId) -> Option<LinkedExits> {
        self.0.linked_exits(order_client_id)
    }

    /// Resolve one FILL of `filled_qty`: arm every held child of `filled_order_client_id` (OTO), then resolve its
    /// siblings ([`Self::siblings_of`]: its `linked` ids that are NOT its own children, in `linked`
    /// order) by its type: an `Ouo` leg's fill REDUCES each by `filled_qty`, any other leg's CANCELS
    /// them ([`ContingencyResolution`]). The CALLER acts on whichever of those still rest in its book (and calls
    /// [`Self::remove`] for each actually-canceled sibling); a sibling already gone takes nothing. A
    /// plain (unrecorded) fill arms nothing and resolves to nothing.
    pub fn on_fill(
        &mut self,
        filled_order_client_id: &OrderClientId,
        filled_qty: f64,
    ) -> ContingencyResolution {
        self.0.on_fill(filled_order_client_id, filled_qty)
    }
}

/// **The paper book's contingency links, by the order's KEY** (its request's, decision 0317): the same law as
/// [`ContingencyBook`]'s, each method compiled here and each [`ContingencyBook`]'s of the same name.
#[derive(Debug, Default)]
pub struct ContingencyKeyBook(ContingencyLinks<OrderIdKey>);

impl ContingencyKeyBook {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn contains(&self, order: OrderIdKey) -> bool {
        self.0.contains(&order)
    }

    pub fn insert(
        &mut self,
        order: OrderIdKey,
        kind: Option<ContingencyType>,
        parent: Option<OrderIdKey>,
        linked: Vec<OrderIdKey>,
    ) {
        let active = parent.is_none();
        self.0.insert_active(order, kind, parent, linked, active);
    }

    pub fn snapshot(&self) -> Vec<ContingencyLegSnapshot<OrderIdKey>> {
        self.0.snapshot()
    }

    pub fn remove(&mut self, order: OrderIdKey) {
        self.0.remove(&order);
    }

    pub fn is_held(&self, order: OrderIdKey) -> bool {
        self.0.is_held(&order)
    }

    pub fn parent_of(&self, order: OrderIdKey) -> Option<OrderIdKey> {
        self.0.parent_of(&order).copied()
    }

    pub fn kind_of(&self, order: OrderIdKey) -> Option<ContingencyType> {
        self.0.kind_of(&order)
    }

    /// Whether `order` is an order-list ENTRY (a straddle's leg): a leg of the book with no parent that is not
    /// `reduce_only` (a plain order is no exit, as a plain stop can open the opposite position). Entries triggered in
    /// one bar fill in the bar's path order and take the cap in it
    /// (`vike_fills::fill_resolution::resolve_intrabar_fills_path_first`): an ASSUMPTION, as any order inside one bar
    /// is. The simulator's copy, `vike_simulator`'s `OrderBrokerSimulator::is_group_entry`, waits for its move.
    pub fn is_list_entry(&self, order: OrderIdKey, reduce_only: bool) -> bool {
        self.0.is_list_entry(&order, reduce_only)
    }

    /// What the legs `earlier` in this fill pass filled (`(key, qty, shares)`, `shares` the filled leg's OUO law as it
    /// filled: [`Self::ouo_shares_its_fill`]) leave the leg `order` of `size` the pass reaches next
    /// ([`ContingencyInPass`]): only its siblings among them count. An OCO sibling of an earlier fill ends, and so does
    /// any leg after a fill that shares its quantity (the stop sorts first and sizes the position, so the cap is the law
    /// there); a leg of any other OUO group fills `size` less every earlier sibling's fill, or ends when nothing is
    /// left. The caller states `size` (the paper book: the leg's size before the pass's cap). The simulator's copy,
    /// `vike_simulator`'s `OrderBrokerSimulator::group_leg_size` (its size before the cap from its own pass record),
    /// waits for its move.
    pub fn in_pass(
        &self,
        order: OrderIdKey,
        size: f64,
        earlier: &[(OrderIdKey, f64, bool)],
    ) -> ContingencyInPass {
        self.0.in_pass(&order, size, earlier)
    }

    pub fn ouo_shares_its_fill(&self, order: OrderIdKey) -> bool {
        self.0.ouo_shares_its_fill(&order)
    }

    pub fn children_of(&self, parent: OrderIdKey) -> Vec<OrderIdKey> {
        self.0.children_of(&parent)
    }

    pub fn siblings_of(&self, order: OrderIdKey) -> Vec<OrderIdKey> {
        self.0.siblings_of(&order)
    }

    pub fn on_fill(
        &mut self,
        filled: OrderIdKey,
        filled_qty: f64,
    ) -> ContingencyResolution<OrderIdKey> {
        self.0.on_fill(&filled, filled_qty)
    }
}

/// **The live core's contingency links, by the order's NUMBER** ([`OrderCoreId`], this module's doc): the same law
/// as [`ContingencyBook`]'s, each method compiled here. Every leg is numbered from its mint (a held exit too), and a
/// leg's order client id is read off the core's facts where a person or an engine needs it. Each method is
/// [`ContingencyBook`]'s of the same name.
#[derive(Debug, Default)]
pub struct ContingencyCoreBook(ContingencyLinks<OrderCoreId>);

impl ContingencyCoreBook {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn contains(&self, order: OrderCoreId) -> bool {
        self.0.contains(&order)
    }

    pub fn insert(
        &mut self,
        order: OrderCoreId,
        kind: Option<ContingencyType>,
        parent: Option<OrderCoreId>,
        linked: Vec<OrderCoreId>,
    ) {
        let active = parent.is_none();
        self.0.insert_active(order, kind, parent, linked, active);
    }

    pub fn insert_active(
        &mut self,
        order: OrderCoreId,
        kind: Option<ContingencyType>,
        parent: Option<OrderCoreId>,
        linked: Vec<OrderCoreId>,
        active: bool,
    ) {
        self.0.insert_active(order, kind, parent, linked, active);
    }

    pub fn snapshot(&self) -> Vec<ContingencyLegSnapshot<OrderCoreId>> {
        self.0.snapshot()
    }

    pub fn remove(&mut self, order: OrderCoreId) {
        self.0.remove(&order);
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn rename(&mut self, old: OrderCoreId, new: OrderCoreId) {
        self.0.rename(&old, &new);
    }

    pub fn is_held(&self, order: OrderCoreId) -> bool {
        self.0.is_held(&order)
    }

    pub fn parent_of(&self, order: OrderCoreId) -> Option<OrderCoreId> {
        self.0.parent_of(&order).copied()
    }

    pub fn kind_of(&self, order: OrderCoreId) -> Option<ContingencyType> {
        self.0.kind_of(&order)
    }

    pub fn ouo_shares_its_fill(&self, order: OrderCoreId) -> bool {
        self.0.ouo_shares_its_fill(&order)
    }

    pub fn children_of(&self, parent: OrderCoreId) -> Vec<OrderCoreId> {
        self.0.children_of(&parent)
    }

    pub fn siblings_of(&self, order: OrderCoreId) -> Vec<OrderCoreId> {
        self.0.siblings_of(&order)
    }

    /// The legs `order` links as recorded (its `linked`, its own children among them), borrowed: the allocation-free
    /// read [`Self::siblings_of`] filters, for a reader on an order's path (`vike_core`'s leverage cap). Empty for a leg
    /// not in the book.
    pub fn linked_of(&self, order: OrderCoreId) -> &[OrderCoreId] {
        self.0.linked_of(&order)
    }

    pub fn linked_exits(&self, order: OrderCoreId) -> Option<LinkedExits<OrderCoreId>> {
        self.0.linked_exits(&order)
    }

    pub fn on_fill(
        &mut self,
        filled: OrderCoreId,
        filled_qty: f64,
    ) -> ContingencyResolution<OrderCoreId> {
        self.0.on_fill(&filled, filled_qty)
    }
}

/// The kind-linked OCO law for an id-less book (the backtest `OrderBrokerSimulator`'s implicit protective
/// bracket): after a protective-STOP fill flattens the position, a resting order is that stop's
/// OCO sibling — and must cancel — iff it is a closing-side `Limit`/`LimitClose`/`TakeProfit`/
/// `TrailingTakeProfit` exit (an untouched if-touched exit, a trailing one too, is a take-profit
/// like a limit; a touched one already rests as the `Limit`). `closing_side` is the side that
/// closed the position (`-1` after a long was stopped, `+1` after a short). Entries and adds
/// (opposite side) never match; neither do stop/trailing/stop-limit kinds (a second protective
/// layer is not a take-profit).
///
/// Only the implicit bracket: an order list the backtest places (`OrderBrokerSimulator::submit_group`,
/// `submit_ladder`, `submit_oco`) is order-client-id-linked, its legs keyed by their handles in a
/// [`ContingencyBook`] and resolved by [`ContingencyBook::on_fill`] like the paper book's.
pub fn is_protective_exit_sibling(kind: OrderKind, side: i32, closing_side: i32) -> bool {
    matches!(
        kind,
        OrderKind::Limit
            | OrderKind::LimitClose
            | OrderKind::TakeProfit
            | OrderKind::TrailingTakeProfit
    ) && side == closing_side
}

#[cfg(test)]
mod tests {
    use super::*;

    /// build_bracket's shape: entry (active, no links needed to hold it), stop + tp held under
    /// the entry, cross-linked OCO. Typeless, as a leg recorded before the book knew types.
    fn bracket() -> ContingencyBook {
        let mut b = ContingencyBook::new();
        b.insert("entry", None, None, vec!["stop".into(), "tp".into()]);
        b.insert("stop", None, Some("entry".into()), vec!["tp".into()]);
        b.insert("tp", None, Some("entry".into()), vec!["stop".into()]);
        b
    }

    /// build_ladder's shape: the entry arms a whole-size stop and two targets; the stop and each
    /// target are linked OUO.
    fn ladder() -> ContingencyBook {
        let ouo = Some(ContingencyType::Ouo);
        let mut b = ContingencyBook::new();
        let exits = ["stop", "t1", "t2"].map(OrderClientId::from).to_vec();
        b.insert("entry", Some(ContingencyType::Oto), None, exits);
        b.insert("stop", ouo, Some("entry".into()), vec!["t1".into(), "t2".into()]);
        b.insert("t1", ouo, Some("entry".into()), vec!["stop".into()]);
        b.insert("t2", ouo, Some("entry".into()), vec!["stop".into()]);
        b
    }

    /// The spot rule's groups: a ladder's exits are two alternatives, the stop or the targets
    /// together; a bracket's exits are two alternatives of one leg each; an entry with children and an
    /// unknown leg have no group; and the verdict claims the largest set once.
    #[test]
    fn linked_exits_sets_a_group_into_alternatives_and_the_spot_rule_claims_the_largest() {
        let s = |v: &[&str]| v.iter().map(|&c| OrderClientId::from(c)).collect::<Vec<_>>();
        let l = ladder().linked_exits(&id("t2")).expect("a ladder's target has a group");
        assert_eq!((l.sets, l.own), (vec![s(&["stop"]), s(&["t1", "t2"])], 1));
        let l = bracket().linked_exits(&id("stop")).expect("a bracket's stop has a group");
        assert_eq!((l.sets, l.own), (vec![s(&["stop"]), s(&["tp"])], 0));
        assert_eq!(ladder().linked_exits(&id("entry")), None, "an entry alone is no group");
        assert_eq!(ladder().linked_exits(&id("nope")), None);
        let refusal = vike_risk::cash_oversell_refusal;
        // the long of 3: the stop of 3 rests, t1 of 1 rests, t2 of 2 is placed: max(3, 1 + 2) = 3
        assert_eq!(refusal(3.0, 0.0, Some((&[3.0, 1.0][..], 1)), 2.0), None, "one claim of 3");
        assert_eq!(
            refusal(3.0, 0.0, None, 6.0).map(|why| why.to_string()).as_deref(),
            Some(
                "a spot account cannot sell more than it holds: it has 3, this sells 6; nothing was sent"
            )
        );
        assert!(refusal(-1.0, 0.0, None, 0.5).is_some(), "a short holds nothing to sell");
        assert_eq!(refusal(3.0, 1.0, None, 2.0), None, "within what the sell out leaves");
    }

    #[test]
    fn entry_fill_arms_children_and_cancels_no_sibling() {
        let mut b = bracket();
        assert!(b.is_held(&id("stop")) && b.is_held(&id("tp")), "exits start held");
        let res = b.on_fill(&id("entry"), 2.0);
        // stop and tp are the entry's own children — armed, never canceled
        assert_eq!(res, ContingencyResolution::default(), "children are not OCO siblings");
        assert!(!b.is_held(&id("stop")) && !b.is_held(&id("tp")), "exits armed by the parent fill");
    }

    /// OUO: a target's fill reduces the stop by what it filled and cancels nothing; the stop's fill
    /// reduces every target; the entry's fill arms all three and resolves no sibling.
    #[test]
    fn an_ouo_fill_reduces_its_siblings_by_the_filled_quantity() {
        let mut b = ladder();
        assert_eq!(b.on_fill(&id("entry"), 3.0), ContingencyResolution::default());
        assert!(["stop", "t1", "t2"].iter().all(|c| !b.is_held(&id(c))), "every exit armed");
        let res = b.on_fill(&id("t1"), 1.0);
        assert_eq!(
            res,
            ContingencyResolution { cancel: vec![], reduce: vec![("stop".into(), 1.0)] }
        );
        let res = b.on_fill(&id("stop"), 2.0);
        assert_eq!(res.reduce, vec![(id("t1"), 2.0), (id("t2"), 2.0)]);
        assert!(res.cancel.is_empty());
        assert_eq!(reduced_quantity(3.0, 1.0), Some(2.0));
        assert_eq!(reduced_quantity(1.0, 2.0), None, "reduced past nothing: cancelled");
        assert_eq!(reduced_quantity(0.3, 0.1 + 0.2), None, "a float residue is nothing");
    }

    fn legs(rows: &[(&str, f64, f64)]) -> Vec<(OrderClientId, f64, f64)> {
        rows.iter().map(|&(c, px, q)| (id(c), px, q)).collect()
    }

    fn id(text: &str) -> OrderClientId {
        OrderClientId::from(text)
    }

    /// Ruling 2: a long ladder's stop filling 1.5 at 90 takes 1.5 off its targets IN TOTAL, the
    /// farthest (120) first, and a short ladder's farthest target is its lowest; never every target
    /// by 1.5. A target's fill takes its quantity off its one sibling, the stop.
    #[test]
    fn an_ouo_spend_takes_the_total_from_the_farthest_leg_first() {
        let long = legs(&[("t1", 110.0, 1.0), ("t3", 130.0, 1.0), ("t2", 120.0, 1.0)]);
        assert_eq!(
            spend_ouo_reduce(1.5, 90.0, long),
            vec![(id("t3"), None), (id("t2"), Some(0.5))],
            "t1, the nearest, is not reached"
        );
        let short = legs(&[("t1", 90.0, 1.0), ("t2", 80.0, 1.0)]);
        assert_eq!(spend_ouo_reduce(0.25, 110.0, short), vec![(id("t2"), Some(0.75))]);
        let stop = legs(&[("stop", 90.0, 3.0)]);
        assert_eq!(spend_ouo_reduce(1.0, 110.0, stop), vec![(id("stop"), Some(2.0))]);
    }

    /// A `by` past every leg cancels every leg, farthest first; a `by` of nothing (zero, negative,
    /// NaN) changes nothing; equal distances spend in the order the legs came in, never by id (`a9` before `a10`).
    #[test]
    fn an_ouo_spend_past_every_leg_cancels_all_and_nothing_spends_nothing() {
        let rows = legs(&[("t1", 110.0, 1.0), ("t2", 120.0, 2.0)]);
        assert_eq!(
            spend_ouo_reduce(5.0, 90.0, rows.clone()),
            vec![(id("t2"), None), (id("t1"), None)]
        );
        assert_eq!(
            spend_ouo_reduce(f64::INFINITY, 90.0, rows.clone()).len(),
            2,
            "an unbounded fill reaches every leg"
        );
        for by in [0.0, -1.0, f64::NAN, 1e-13] {
            assert!(spend_ouo_reduce(by, 90.0, rows.clone()).is_empty(), "{by} spends nothing");
        }
        let tie = legs(&[("b", 110.0, 1.0), ("a", 70.0, 1.0)]);
        assert_eq!(spend_ouo_reduce(1.0, 90.0, tie), vec![(id("b"), None)]);
        let tie = legs(&[("a", 70.0, 1.0), ("b", 110.0, 1.0)]);
        assert_eq!(spend_ouo_reduce(1.0, 90.0, tie), vec![(id("a"), None)]);
        let tie = legs(&[("a9", 110.0, 1.5), ("a10", 110.0, 1.5)]);
        assert_eq!(spend_ouo_reduce(1.0, 95.0, tie), vec![(id("a9"), Some(0.5))], "not text order");
        // the core's numbers have no order at all (`OrderCoreId` derives no `Ord`)
        let (seven, three) = (OrderCoreId::new(7, 1), OrderCoreId::new(3, 1));
        let spent = spend_ouo_reduce(1.0, 95.0, vec![(seven, 110.0, 1.0), (three, 110.0, 1.0)]);
        assert_eq!(spent, vec![(seven, None)], "nor by number");
        assert!(
            spend_ouo_reduce::<OrderClientId>(1.0, 90.0, vec![]).is_empty(),
            "no leg, no spend"
        );
    }

    /// The CHOICE: a fill that shares spends its total over the legs, farthest first; any other takes the
    /// fill off EACH leg, every leg spent alone by the same step, in the legs' order. A `by` at or under `1e-12`
    /// (NaN and a negative included) touches no leg either way, where `reduced_quantity` alone would cancel on NaN
    /// and grow a leg on a negative fill.
    #[test]
    fn an_ouo_fill_shares_its_spend_or_spends_each_leg_alone() {
        let rows = legs(&[("t1", 110.0, 1.0), ("t2", 120.0, 2.0), ("dust", 130.0, 1e-13)]);
        assert_eq!(
            ouo_sibling_sizes(true, 1.5, 90.0, rows.clone()),
            spend_ouo_reduce(1.5, 90.0, rows.clone())
        );
        let each = ouo_sibling_sizes(false, 0.5, 90.0, rows.clone());
        assert_eq!(each, vec![(id("t1"), Some(0.5)), (id("t2"), Some(1.5)), (id("dust"), None)]);
        let alone: Vec<_> =
            rows.iter().cloned().flat_map(|l| spend_ouo_reduce(0.5, 90.0, vec![l])).collect();
        assert_eq!(each, alone, "each leg as a spend over it alone");
        for by in [0.0, -1.0, f64::NAN, 1e-13] {
            for shares in [true, false] {
                assert!(ouo_sibling_sizes(shares, by, 90.0, rows.clone()).is_empty(), "{by}");
            }
            assert_eq!(
                ouo_leg_left_alone(by, 1.0),
                Some(1.0),
                "{by} reaches no leg: it keeps its size"
            );
        }
        assert_eq!(ouo_leg_left_alone(2.0, 1.0), None, "spent past its size: cancelled");
        assert_eq!(ouo_leg_left_alone(0.25, 1.0), Some(0.75));
    }

    /// A ladder's stop SHARES its fill over its targets (each links the stop alone); a target's fill
    /// has one sibling; an OUO group whose legs all link one another reduces each by the fill.
    #[test]
    fn only_a_ladders_stop_shares_its_fill_over_its_siblings() {
        let mut b = ladder();
        assert!(b.ouo_shares_its_fill(&id("stop")));
        assert!(!b.ouo_shares_its_fill(&id("t1")), "one sibling: alike either way");
        b.remove(&id("t1"));
        assert!(!b.ouo_shares_its_fill(&id("stop")), "t1 filled and left: one target is left");
        let ouo = Some(ContingencyType::Ouo);
        let mut g = ContingencyBook::new();
        g.insert("a", ouo, None, vec!["b".into(), "c".into()]);
        g.insert("b", ouo, None, vec!["a".into(), "c".into()]);
        g.insert("c", ouo, None, vec!["a".into(), "b".into()]);
        assert!(!g.ouo_shares_its_fill(&id("a")), "every leg covers the same size");
        assert_eq!(g.kind_of(&id("a")), ouo);
        assert_eq!(b.kind_of(&id("entry")), Some(ContingencyType::Oto));
        assert_eq!(b.kind_of(&id("nope")), None);
    }

    /// The snapshot writes a type only where the shape does not give it, and a restore reads every
    /// leg back to the same type: a bracket's Snapshot keeps its bytes, an OUO ladder its law.
    #[test]
    fn the_snapshot_states_a_type_only_where_the_shape_does_not_give_it() {
        assert!(bracket().snapshot().iter().all(|l| l.kind.is_none()), "a bracket states none");
        let mut oco = ContingencyBook::new();
        oco.insert("a", Some(ContingencyType::Oco), None, vec!["b".into()]);
        assert_eq!(oco.snapshot()[0].kind, Some(ContingencyType::Oco), "an entry's OCO is stated");
        let snap = ladder().snapshot();
        assert_eq!(snap[0].kind, None, "the ladder's entry is OTO by its shape");
        assert!(snap[1..].iter().all(|l| l.kind == Some(ContingencyType::Ouo)));
        let mut restored = ContingencyBook::new();
        for l in snap.clone() {
            restored.insert_active(l.order_client_id, l.kind, l.parent, l.linked, l.active);
        }
        assert_eq!(restored.snapshot(), snap);
        restored.on_fill(&id("entry"), 3.0);
        assert_eq!(restored.on_fill(&id("t2"), 1.0).reduce, vec![(id("stop"), 1.0)]);
    }

    #[test]
    fn exit_fill_cancels_the_oco_sibling() {
        let mut b = bracket();
        b.on_fill(&id("entry"), 2.0);
        let cancels = b.on_fill(&id("stop"), 2.0).cancel;
        assert_eq!(cancels, vec!["tp".to_string()], "the stop's fill cancels the take-profit");
        // the caller then removes both the filled leg and the canceled sibling
        b.remove(&id("stop"));
        b.remove(&id("tp"));
        assert!(!b.is_empty(), "entry link may remain until its order terminates");
    }

    #[test]
    fn siblings_of_reads_linkage_without_arming() {
        let mut b = bracket();
        b.on_fill(&id("entry"), 2.0); // arm sl + tp so both are active/resting exits
        // a dying stop's OCO sibling is the take-profit (and vice-versa) — read-only, arms nothing
        assert_eq!(b.siblings_of(&id("stop")), vec!["tp".to_string()]);
        assert_eq!(b.siblings_of(&id("tp")), vec!["stop".to_string()]);
        let held = |c: &str| b.is_held(&id(c));
        assert!(!held("stop") && !held("tp"), "siblings_of did not re-hold anything");
        // the entry's linked ids are its own CHILDREN, never siblings
        assert!(b.siblings_of(&id("entry")).is_empty(), "children are not OCO siblings");
        // unknown id => empty
        assert!(b.siblings_of(&id("nope")).is_empty());
    }

    #[test]
    fn plain_fill_is_a_noop() {
        let mut b = bracket();
        assert_eq!(b.on_fill(&id("unrelated"), 1.0), ContingencyResolution::default());
        assert!(b.is_held(&id("stop")), "unrelated fill arms nothing");
    }

    #[test]
    fn children_walk_supports_the_cascade() {
        let mut b = ContingencyBook::new();
        b.insert("a", None, None, vec![]);
        b.insert("b", None, Some("a".into()), vec![]);
        b.insert("c", None, Some("b".into()), vec![]);
        assert_eq!(b.children_of(&id("a")), vec!["b".to_string()]);
        assert_eq!(b.children_of(&id("b")), vec!["c".to_string()]);
        b.remove(&id("b"));
        assert!(b.children_of(&id("a")).is_empty());
    }

    fn key(n: u64) -> OrderIdKey {
        use vike_model::orders::client_id::{FOREIGN_SESSION, OrderIdSuffix};
        OrderIdKey::from_numbers(FOREIGN_SESSION, n, OrderIdSuffix::NONE).expect("a key")
    }

    /// A straddle's two legs are entries; a reduce-only leg, a bracket's exit (it has a parent) and a plain order
    /// (in no list) are not.
    #[test]
    fn a_list_leg_with_no_parent_that_is_not_reduce_only_is_an_entry() {
        let (a, b, stop, plain) = (key(1), key(2), key(3), key(4));
        let mut book = ContingencyKeyBook::default();
        book.insert(a, Some(ContingencyType::Oco), None, vec![b]);
        book.insert(b, Some(ContingencyType::Oco), None, vec![a]);
        book.insert(stop, None, Some(a), vec![]);
        assert!(book.is_list_entry(a, false) && book.is_list_entry(b, false));
        assert!(!book.is_list_entry(a, true), "a reduce-only leg is no entry");
        assert!(!book.is_list_entry(stop, false), "an exit has a parent");
        assert!(!book.is_list_entry(plain, false), "a plain order is in no list");
    }

    /// Inside one pass: a leg no sibling filled before fills whole; an OCO sibling of an earlier fill ends; an OUO leg
    /// fills what every earlier sibling's fill left, or ends with nothing left; any leg after a fill that shares its
    /// quantity (a ladder's target after its stop) ends.
    #[test]
    fn in_pass_resolves_a_leg_by_the_fills_of_its_earlier_siblings() {
        use ContingencyInPass::{EndsOco, EndsOuo, Reduced, Whole};
        let (a, b, c, other) = (key(1), key(2), key(3), key(9));
        let mut oco = ContingencyKeyBook::default();
        oco.insert(a, Some(ContingencyType::Oco), None, vec![b]);
        oco.insert(b, Some(ContingencyType::Oco), None, vec![a]);
        assert_eq!(oco.in_pass(b, 2.0, &[]), Whole, "nothing filled before it");
        assert_eq!(oco.in_pass(b, 2.0, &[(other, 1.0, false)]), Whole, "only a sibling counts");
        assert_eq!(oco.in_pass(b, 2.0, &[(a, 0.5, false)]), EndsOco);
        let ouo = Some(ContingencyType::Ouo);
        let mut group = ContingencyKeyBook::default();
        group.insert(a, ouo, None, vec![b, c]);
        group.insert(b, ouo, None, vec![a, c]);
        group.insert(c, ouo, None, vec![a, b]);
        assert_eq!(group.in_pass(c, 2.0, &[(a, 0.5, false)]), Reduced(1.5));
        let both = [(a, 0.5, false), (other, 9.0, false), (b, 0.25, false)];
        assert_eq!(group.in_pass(c, 2.0, &both), Reduced(1.25), "every earlier sibling's fill");
        assert_eq!(group.in_pass(c, 2.0, &[(a, 2.0, false)]), EndsOuo, "nothing left");
        // a fill the spend does not reach (dust at or under 1e-12, NaN, a negative) takes nothing off the leg, as the
        // core's `resize_ouo_siblings` (`ouo_sibling_sizes`) touches no sibling of it: the leg fills whole
        for by in [1e-13, f64::NAN, -1.0] {
            assert_eq!(group.in_pass(c, 2.0, &[(a, by, false)]), Whole, "{by} reaches no leg");
        }
        assert_eq!(group.in_pass(c, 2.0, &[(a, 0.5, true)]), EndsOco, "after a shared fill");
    }

    #[test]
    fn kind_linked_law_matches_closing_side_limits_only() {
        // long stopped out => closing side -1: sell limits cancel, everything else stays
        assert!(is_protective_exit_sibling(OrderKind::Limit, -1, -1));
        assert!(is_protective_exit_sibling(OrderKind::LimitClose, -1, -1));
        assert!(is_protective_exit_sibling(OrderKind::TakeProfit, -1, -1), "an if-touched exit");
        let trailing_take_profit = OrderKind::TrailingTakeProfit;
        assert!(
            is_protective_exit_sibling(trailing_take_profit, -1, -1),
            "a trailing if-touched exit"
        );
        assert!(
            !is_protective_exit_sibling(trailing_take_profit, 1, -1),
            "a trailing if-touched entry"
        );
        assert!(!is_protective_exit_sibling(OrderKind::Limit, 1, -1), "re-entry buy limit stays");
        assert!(!is_protective_exit_sibling(OrderKind::TakeProfit, 1, -1), "an if-touched entry");
        assert!(!is_protective_exit_sibling(OrderKind::Stop, -1, -1), "a second stop stays");
        assert!(!is_protective_exit_sibling(OrderKind::StopLimit, -1, -1), "so does a stop-limit");
        assert!(!is_protective_exit_sibling(OrderKind::Trailing, -1, -1));
        assert!(!is_protective_exit_sibling(OrderKind::Market, -1, -1));
        // short stopped out => closing side +1
        assert!(is_protective_exit_sibling(OrderKind::Limit, 1, 1));
        assert!(!is_protective_exit_sibling(OrderKind::Limit, -1, 1));
    }
}
