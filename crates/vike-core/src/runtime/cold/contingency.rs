//! COLD: the core-emulated OTO/OCO/OUO drive, whole (a plain order never reaches it): the fill and terminal cascades,
//! the OUO resize, the held and conditional scope clears and the double-fill note; its contract (below); and its
//! types, the race a fill's cancel starts (`ContingencyRace`) and the OUO legs' state between fills
//! (`ContingencyOuoLegs`) with its methods. The role has no root page.
//!
//! An OUO leg's fill (a ladder's target or stop, partial fills included) RESIZES its siblings: the
//! quantity it just filled is spent over them by `vike_execution::ouo_sibling_sizes` (the one choice the paper
//! book and the simulator make too), and each sibling is changed through the modify of
//! `apply/modify.rs` (decision 0244: in place where the venue can, else a reduce-only stop is placed
//! NEW first) or cancelled when nothing of it is left. A sibling that fills after its cancel was sent
//! (the venue filled both legs before the cancel landed) is noted on the ring as a DOUBLE FILL,
//! judged at the drain-loop boundary, never on the fold.
//!
//! An OTO parent that ENDS after a partial fill arms its held children for their share of what it filled
//! (`CoreThread::drive_contingency_on_terminal`): what a parent filled when its fills are over is its full fill.
//!
//! A HELD leg (never sent) that the book drops, an OTO child whose parent ended unfilled, an OCO sibling a fill
//! resolved away, one its own cancel or a mass cancel (the operator's, the link dead-man's, the budget latch's)
//! cleared, is told to the mount that minted it as a terminal `Canceled` naming why (decision 0305's defect 2,
//! 0303's no silent end): it was minted and journaled, and a ring line alone left its mount waiting.
//!
//! Two facts are kept between fills ([`ContingencyOuoLegs`]), so fast fills neither oversize a leg nor count
//! twice. A leg's SIZE is driven toward the size its fills so far give it, not by deltas: the spend
//! reads the leg's wanted size (the registry lags a modify in flight), a fill that lands while the
//! leg's cancel-then-new modify is in flight only moves the wanted size, and when that modify ends one
//! more resize sends what changed. Each OUO order's fills already DRIVEN are counted by its order's number, so a
//! terminal or a modify's re-key drives only what was not (an old order's fills after the re-key drive the
//! replacement's leg as they land, `CoreThread::rekeyed_leg_of`, and the modify's end only what none drove).
//!
//! **Every leg is named by its NUMBER** here ([`OrderCoreId`], plan D's N4′), as the book, the held map, the OUO
//! sizes and the races key it: an event's name becomes its number once, where it is classified
//! (`CoreThread::contingency_terminal`); a leg's order client id is read off the core's facts only where an engine is
//! told (a cancel, a modify) or a person reads it (a note, a log line). The OUO spend breaks a tie by the group's
//! `linked` order, never by an id.

use super::*;
use vike_errors::List;
use vike_model::events::CancelCause;
use vike_model::{ContingencyType, OrderType};

/// A live leg the fill drive sent a cancel to, watched until it ends: did it fill after all?
/// Core-local, never snapped (a restart reads the venue).
#[derive(Debug)]
pub(crate) struct ContingencyRace {
    pub(in crate::runtime) leg: OrderCoreId,
    /// the leg whose fill sent the cancel
    pub(in crate::runtime) twin: OrderCoreId,
    pub(in crate::runtime) engine_index: usize,
    /// what `leg` had filled when the cancel was sent
    pub(in crate::runtime) filled: f64,
}

/// The OUO legs' state between fills (this module's doc). Core-local, never snapped or journaled: a
/// restart reads the registry, and `CoreThread::seed_ouo_driven` counts a restored leg's fills driven. Each a short
/// list by number (the OUO legs in flight), found by a walk.
#[derive(Debug, Default)]
pub(crate) struct ContingencyOuoLegs {
    /// A live leg's WANTED unfilled size, keyed by its book number (re-keyed with it), once a sibling's
    /// fill has moved it; `asked` is the size its cancel-then-new modify in flight places.
    pub(in crate::runtime) sizes: Vec<(OrderCoreId, OuoSize)>,
    /// The quantity of each OUO order's fills already driven, keyed by the ORDER's number (a modify's
    /// old and new orders apart). Absent = nothing driven yet.
    pub(in crate::runtime) driven: Vec<(OrderCoreId, f64)>,
}

#[derive(Debug)]
pub(in crate::runtime) struct OuoSize {
    pub(in crate::runtime) want: f64,
    pub(in crate::runtime) asked: Option<f64>,
}

impl ContingencyOuoLegs {
    /// Whether it keeps nothing (no size wanted, no fill counted).
    ///
    /// How often: once per cancel-then-new modify's end (`finish_modify`).
    pub(crate) fn is_empty(&self) -> bool {
        self.sizes.is_empty() && self.driven.is_empty()
    }

    /// The book re-keyed the leg `old` as `new` (a modify's replacement is answered).
    ///
    /// How often: once per new-first modify whose replacement is answered (`drive_one`).
    pub(crate) fn rekey(&mut self, old: OrderCoreId, new: OrderCoreId) {
        if let Some(at) = self.sizes.iter().position(|(l, _)| *l == old) {
            let (_, s) = self.sizes.remove(at);
            self.sizes.retain(|(l, _)| *l != new);
            self.sizes.push((new, s));
        }
    }

    /// What of the order `order`'s fills (`filled` in all) was not driven yet; from here it all is.
    ///
    /// How often: once per OUO leg's fill and end the drive reads, per restored OUO order at assembly and per modify's
    /// end that counts its old order's fills.
    pub(crate) fn undriven(&mut self, order: OrderCoreId, filled: f64) -> f64 {
        let before = match self.driven.iter_mut().find(|(o, _)| *o == order) {
            Some((_, d)) => std::mem::replace(d, filled),
            None => {
                self.driven.push((order, filled));
                0.0
            }
        };
        (filled - before).max(0.0)
    }

    /// The order `order` is done: its count goes.
    ///
    /// How often: once per OUO order that ended or left the book.
    pub(crate) fn forget_order(&mut self, order: OrderCoreId) {
        self.driven.retain(|(o, _)| *o != order);
    }

    /// The leg `leg` left the book: everything kept of it goes.
    ///
    /// How often: once per contingency leg that left the book (a fill, an end, a sibling resolved away).
    fn forget_leg(&mut self, leg: OrderCoreId) {
        self.sizes.retain(|(l, _)| *l != leg);
        self.forget_order(leg);
    }

    /// The wanted size of the leg `leg`, if a fill moved it.
    ///
    /// How often: once per OUO sibling a fill spends over.
    fn size(&self, leg: OrderCoreId) -> Option<&OuoSize> {
        self.sizes.iter().find(|(l, _)| *l == leg).map(|(_, s)| s)
    }

    /// How often: once per OUO leg's size a fill moves, a resize sends or a modify's end reads.
    fn size_mut(&mut self, leg: OrderCoreId) -> Option<&mut OuoSize> {
        self.sizes.iter_mut().find(|(l, _)| *l == leg).map(|(_, s)| s)
    }
}

impl<C: ExecutionClient> CoreThread<C> {
    /// The number of the leg keyed `order_client_id` on engine `engine`: from `group` (each leg of a group with the
    /// number its lowering gave it), else numbered on that engine here (a link to an order outside the group: found
    /// by its key, or numbered under it as its order will be when it is lowered, `intern_order_key`: nothing parsed).
    ///
    /// How often: once per leg of a linked group and per link it names, at its lowering; never for a plain order.
    pub(crate) fn number_in_group(
        &mut self,
        engine: usize,
        group: &[(OrderIdKey, OrderCoreId)],
        order_client_id: OrderIdKey,
    ) -> OrderCoreId {
        match group.iter().find(|(key, _)| *key == order_client_id) {
            Some(&(_, number)) => number,
            None => self.intern_order_key(Some(engine), order_client_id, &OrderClientId::default()),
        }
    }

    /// Record the linked request `req` of engine `engine` in the book, it and every leg it links by number
    /// ([`Self::number_in_group`]): where a linked order enters the book (a submit's, a group's legs'). Its number.
    ///
    /// How often: once per linked order that enters the book (a lone linked submit, each leg of a bracket or an order
    /// list); never for a plain order.
    pub(crate) fn insert_book_leg(
        &mut self,
        engine: usize,
        group: &[(OrderIdKey, OrderCoreId)],
        req: &OrderRequest,
    ) -> OrderCoreId {
        let leg = self.number_in_group(engine, group, req.order_client_id);
        let parent = req.parent_order_id.map(|p| self.number_in_group(engine, group, p));
        let linked =
            req.linked_order_ids.iter().map(|&l| self.number_in_group(engine, group, l)).collect();
        self.cold
            .contingency
            .with(&mut self.rare, |b| b.insert(leg, req.contingency_type, parent, linked));
        leg
    }

    /// The HELD request of THE order named `order_client_id` (`held_orders`), for a test that knows the name: the core
    /// asks by key ([`Self::held_leg_of_key`]).
    ///
    /// How often: never outside a test.
    #[cfg(test)]
    pub(crate) fn held_leg_named(&self, order_client_id: &OrderClientId) -> Option<&OrderRequest> {
        self.held_leg_of_key(self.key_lookup(order_client_id.as_str())?)
    }

    /// The HELD request of THE order keyed `key` (`held_orders`): asked only while a leg is held.
    ///
    /// How often: once per question about a key while a leg is held (a modify's account rules, a mount's reduce-only
    /// count, an order event's minted facts, a modify's refusal, a rebalance's); never on a core that holds no leg.
    pub(crate) fn held_leg_of_key(&self, key: OrderIdKey) -> Option<&OrderRequest> {
        if self.rare & RARE_HELD_ORDERS == 0 {
            return None;
        }
        self.cold.held_orders.get(self.number_of_key(None, key)?)
    }

    /// Whether some order keyed `key`, on any engine, is a HELD leg or a leg of the book: the door of an explicit id
    /// (decision 0207), cold. A core holding no leg asks no key.
    ///
    /// How often: once per explicit id a door checks on a core that holds something (decision 0207); never for a minted
    /// id.
    pub(crate) fn keys_a_leg(&self, key: OrderIdKey) -> bool {
        if self.rare & (RARE_HELD_ORDERS | RARE_CONTINGENCY) == 0 {
            return false;
        }
        (0..=self.hot.extra_engines.len())
            .filter_map(|e| self.hot.orders.id_on_key(e, key))
            .any(|l| self.cold.held_orders.contains_key(l) || self.cold.contingency.contains(l))
    }

    /// Drive the book for one folded event's [`ContingencyDrive`] of the leg `leg`: a fill (full or an OUO leg's
    /// partial) or an end without a fill. An OUO leg's fill drives what of its order's fills was not
    /// driven yet (the event's own quantity, unless an earlier fill reached no drive). A fill of a modify's OLD order
    /// after the re-key drives the replacement's leg at once (`cold/modify.rs`'s `rekeyed_leg_of`), by what of the
    /// old order's fills was not driven yet, counted as the modify's end counts it (`finish_modify`), so its end
    /// drives none of it again. Out of line: only a leg of the book comes here (`contingency_terminal`'s check), and a
    /// fold that inlined it would name the cold stores.
    ///
    /// How often: once per folded event (a fill or an end) of an order the contingency book holds (a bracket's, an
    /// order list's leg), in a backtest and live; never for a plain order.
    #[cold]
    #[inline(never)]
    pub(crate) fn drive_contingency(
        &mut self,
        leg: OrderCoreId,
        drive: ContingencyDrive,
        now: i64,
    ) {
        match drive {
            ContingencyDrive::Fill { qty, price: px, full } => {
                if self.rare & RARE_MODIFIES != 0
                    && let Some(new) = self.rekeyed_leg_of(leg)
                {
                    let filled = self.figures_of_number(leg).map_or(qty, |mo| mo.filled_qty);
                    let undriven = self.cold.ouo.undriven(leg, filled);
                    self.drive_contingency_on_fill(new, undriven, px, full, now);
                    return;
                }
                let qty = if self.cold.contingency.kind_of(leg)
                    == Some(vike_model::ContingencyType::Ouo)
                {
                    let filled = self.figures_of_number(leg).map_or(qty, |mo| mo.filled_qty);
                    self.cold.ouo.undriven(leg, filled)
                } else {
                    qty
                };
                self.drive_contingency_on_fill(leg, qty, px, full, now);
            }
            ContingencyDrive::Ended => self.drive_contingency_on_terminal(leg),
        }
    }

    /// `assemble_core`'s contingency-book and held-order re-seed from the restored Snapshot capture, run once per
    /// spawned core.
    ///
    /// Live-runtime OTO/OCO re-arm-on-restore (the contingency twin of the conditional re-seed): rebuild the shared
    /// book + the held-order map from the restore base's Snapshot capture, ONCE, here. `insert_active` restores each
    /// leg's EXACT armed/held state (plain `insert` would re-HOLD an already-armed exit); a HELD leg's captured request
    /// is put back into `held_orders` so its parent's fill can release it. Order is the captured insertion order (the
    /// book's arm/cancel iteration order). Empty (default) leaves both empty
    /// (a pre-v11 journal's Snapshot carries none, so it restores empty). Zero hot-fold cost: consumed entirely
    /// here. Each leg the record names by its order client id's key (the journal's, under the core's table) is numbered
    /// here, on no engine in particular (the record names none): the first engine that numbers it (its release, its
    /// registry's restore) takes it. Nothing is parsed.
    ///
    /// How often: once per spawned core, at assembly.
    pub(crate) fn restore_contingencies(
        &mut self,
        contingencies: Vec<vike_journal::JournalSnapshotContingency>,
    ) {
        for c in contingencies {
            let vike_journal::JournalSnapshotContingency {
                order_client_id,
                parent,
                linked,
                active,
                held_request,
                contingency_type,
            } = c;
            // no text kept: each leg's name is its key's (`CoreOrders::name`)
            let none = OrderClientId::default();
            let leg = self.intern_order_key(None, order_client_id, &none);
            let parent = parent.map(|p| self.intern_order_key(None, p, &none));
            let linked =
                linked.into_iter().map(|l| self.intern_order_key(None, l, &none)).collect();
            self.cold.contingency.with(&mut self.rare, |b| {
                b.insert_active(leg, contingency_type, parent, linked, active)
            });
            if let Some(req) = held_request {
                self.cold.held_orders.with(&mut self.rare, |s| s.insert(leg, req));
            }
        }
    }

    /// Count every restored OUO leg's fills as driven (they were, before the restart), so the first
    /// fill after it drives only itself.
    ///
    /// How often: once per spawned core, at assembly.
    pub(crate) fn seed_ouo_driven(&mut self) {
        for leg in self.cold.contingency.snapshot() {
            if leg.kind != Some(vike_model::ContingencyType::Ouo) {
                continue;
            }
            if let Some(filled) =
                self.figures_of_number(leg.order_client_id).map(|mo| mo.filled_qty)
            {
                self.cold.ouo.undriven(leg.order_client_id, filled);
            }
        }
    }

    /// Live-runtime OTO/OCO/OUO fill drive: after the leg `filled` filled `qty` at `px` (that fill's
    /// own quantity, never the order's cumulative one) and the engine has folded it. A FULL fill
    /// ARMS this leg's held OTO children (submit each to the venue — the parent's fill is their
    /// trigger), CANCELS its OCO siblings and RESIZES its OUO ones; a PARTIAL fill resizes an OUO
    /// leg's siblings and nothing else (the group rests). The
    /// DECISION is the shared [`vike_execution::ContingencyBook`] resolver — the SAME `on_fill` the
    /// paper/backtest oracle drives, so the live path cannot diverge from it; this method owns only the
    /// book MECHANICS (release the held request, cancel or resize the resting sibling). A no-op for a
    /// plain fill (not in the book).
    ///
    /// How often: once per fill of a contingency leg, and per modify's end that left a fill undriven; never for a plain
    /// order.
    pub(crate) fn drive_contingency_on_fill(
        &mut self,
        filled: OrderCoreId,
        qty: f64,
        px: f64,
        full: bool,
        now: i64,
    ) {
        if self.rare & RARE_CONTINGENCY == 0 {
            return;
        }
        if !full {
            if self.cold.contingency.kind_of(filled) == Some(vike_model::ContingencyType::Ouo) {
                // the leg's own fill takes from its own wanted size
                if let Some(s) = self.cold.ouo.size_mut(filled) {
                    s.want = (s.want - qty).max(0.0);
                }
                let siblings = self.cold.contingency.siblings_of(filled);
                self.resize_ouo_siblings(filled, siblings, qty, px, now);
            }
            return;
        }
        // `on_fill` arms every held child of the filled leg (flips it active) AND resolves the leg's
        // siblings (its `linked` ids that are NOT its own children), in `linked` order: an OCO leg's
        // to cancel, an OUO leg's to resize.
        let res = self.cold.contingency.with(&mut self.rare, |b| b.on_fill(filled, qty));
        let siblings = res.cancel;
        self.release_armed_children(filled, None, now);
        // CANCEL the OCO siblings: one still HELD (never went live) is simply dropped from the held
        // map; one resting at the venue is canceled (`cancel_order` is `is_live`-guarded and the
        // venue emits the authoritative `OrderCanceled`). Each leaves the book.
        //
        // Unclassified (`OrderCancelIntent::Unspecified`) on purpose: the sibling is removed from the
        // contingency book on the SAME pass, so nothing re-issues this cancel — a venue that held
        // it back to protect its own budget would strand a live protective leg whose OCO twin has
        // already filled. Book maintenance is not "routine churn" in the shed-and-re-offer sense.
        //
        // ⚠ A cancel the engine did NOT issue for a sibling the book still lists is WARNED, once per
        // sibling: after a restart the book can be restored while the registry is not (an order
        // nothing adopted), `cancel_order` is then a no-op, and the leg may still rest at the venue.
        // The link leaves the book all the same: nothing consumes a kept link, it would only leak,
        // make `contingency_terminal` look up every order event and later print "died unfilled"; the
        // WARN is what tells the operator to look at the venue. A sibling the book no longer lists
        // is a leg that already resolved (the venue cancelled it first, or it died unfilled):
        // nothing to say.
        for sib in siblings {
            self.cancel_fill_sibling(sib, filled, ContingencyType::Oco);
        }
        let reduce: Vec<OrderCoreId> = res.reduce.into_iter().map(|(c, _)| c).collect();
        if !reduce.is_empty() {
            self.resize_ouo_siblings(filled, reduce, qty, px, now);
        }
        // The filled leg leaves the book (it terminalized). Its just-armed children STAY (active/live)
        // so a later child fill can still resolve its own OCO sibling.
        // (An order the book does not hold, such as a modify's old order after the re-key, keeps its
        // driven count: the modify's end reads it.)
        if self.cold.contingency.contains(filled) {
            self.cold.ouo.forget_leg(filled);
        }
        self.cold.contingency.with(&mut self.rare, |b| b.remove(filled));
        // NB: no `pump_client` here on purpose. This runs from BOTH fold sites — the `Ingest::Event`
        // arm AND `pump_client`'s own drain loop (client-synthesized fills, e.g. the paper exchange).
        // Pumping here would re-enter `pump_client` from inside its own loop; instead each call site
        // pumps after driving, and the `pump_client` loop naturally drains the events this queued.
    }

    /// RELEASE the armed OTO children of `parent`: a child the book has just flipped active has its held request
    /// drained and submitted to the venue; a child still held (a deeper OTO tier this fill did not arm) rests.
    /// `part` is `(filled, size)` of a parent that ended after a partial fill
    /// ([`Self::drive_contingency_on_terminal`]): each child goes at its share of what filled, its size ×
    /// min(filled, size) / size (and every tier held below it at the same share, which its caller resized first:
    /// [`Self::resize_held_tiers`]), so a bracket's exits cover exactly the filled part and never more than a full fill
    /// would release (`None`: as held, the parent's full fill).
    ///
    /// A share below one lot follows the lot rules: the RiskGate rounds it to the lot and refuses one under `min_qty`.
    /// vike-paper's own contingency book (a caller that hands the book linked orders) still drops; it is being deleted.
    ///
    /// How often: once per OTO parent's fill that arms its children, and per parent that ended after a partial fill.
    fn release_armed_children(&mut self, parent: OrderCoreId, part: Option<(f64, f64)>, now: i64) {
        for child in self.cold.contingency.children_of(parent) {
            if !self.cold.contingency.is_held(child)
                && let Some(mut req) =
                    self.cold.held_orders.with(&mut self.rare, |s| s.shift_remove(child))
            {
                if let Some((filled, size)) = part {
                    // the child's own ratio first, so a child of the parent's size goes at exactly `filled`; never past
                    // its full size, which a qty-raising modify's chain could otherwise fill past
                    req.qty = filled.min(size) * (req.qty / size);
                }
                // born at its RELEASE, the parent's fill, not at its group's birth: its `day` counts from here, as a held
                // release's does (`apply_routed_order`)
                req.timestamp = now;
                // the spot rule counts the child with its group's other legs at the group's claim
                let engine_index = self.held_release_engine(req.order_client_id, req.venue);
                let linked = self.linked_exits_named(child);
                self.engine_mut(engine_index).linked_exits = linked;
                self.submit_resolved(&mut req, now);
                self.engine_mut(engine_index).linked_exits = None;
                if self.keeps_recent() {
                    let (child, parent) =
                        (self.name_of_key(req.order_client_id), self.name_of_number(parent));
                    self.say_contingency(NoteCoreContingency::OtoReleased { child, parent });
                }
            }
        }
    }

    /// Resize every tier HELD below the children `parent`'s end releases at their share `part` (`(filled, size)` of
    /// `parent`, which ended after a partial fill, [`Self::release_armed_children`]) to the same share: a child's full
    /// fill releases them as held, so a chain deeper than one tier covers what its root filled, never its stated size.
    /// In place, as a held OUO leg is resized ([`Self::resize_ouo_leg`]): a `Snapshot` carries the held request as it
    /// stands, and a refold of the root's end resizes it again. Asked after the book armed the children and before
    /// their release drains their requests.
    ///
    /// How often: once per OTO parent that ended after a partial fill; a bracket's or a ladder's children have no tier
    /// below them.
    #[cold]
    #[inline(never)]
    fn resize_held_tiers(&mut self, parent: OrderCoreId, (filled, size): (f64, f64)) {
        // below each child the release takes (armed, its request still held)
        let book = &self.cold.contingency;
        let mut below: Vec<OrderCoreId> = (book.children_of(parent).into_iter())
            .filter(|&c| !book.is_held(c) && self.cold.held_orders.contains_key(c))
            .flat_map(|c| book.children_of(c))
            .collect();
        // ends: a leg has one parent, so a loop below a child runs through it, and it is no longer held
        while let Some(tier) = below.pop() {
            if self.cold.contingency.is_held(tier)
                && let Some(held) = self.cold.held_orders.get_mut(tier)
            {
                held.qty = filled.min(size) * (held.qty / size);
                below.extend(self.cold.contingency.children_of(tier));
            }
        }
    }

    /// The linked group of the leg `leg` ([`vike_execution::ContingencyCoreBook::linked_exits`]) in its legs' order
    /// client id keys, as an engine reads it (`vike_execution::Engine::linked_exits`: the spot rule matches its
    /// registry's keys). `None` for a leg of no group.
    ///
    /// How often: once per OTO release, per linked group's lowering and per replacement of a linked leg; never for a
    /// plain order.
    pub(crate) fn linked_exits_named(
        &self,
        leg: OrderCoreId,
    ) -> Option<vike_execution::execution_engine::LinkedExits<OrderIdKey>> {
        let linked = self.cold.contingency.linked_exits(leg)?;
        let sets = linked.sets.iter().map(|set| set.iter().map(|&l| self.key_of_leg(l)).collect());
        Some(vike_execution::execution_engine::LinkedExits {
            sets: sets.collect(),
            own: linked.own,
        })
    }

    /// Cancel the sibling `sib` that `filled`'s fill resolves away (`law`: `Oco`, or `Ouo` for one
    /// reduced to nothing; no caller passes `Oto`), and leave the book of it. One still HELD (never went live) is dropped from
    /// the held map; one resting at the venue is cancelled and watched ([`ContingencyRace`]); an OCO
    /// sibling that has ALREADY filled some is a double fill, said at once.
    ///
    /// How often: once per OCO sibling a fill resolves away and per OUO sibling a fill leaves nothing of.
    fn cancel_fill_sibling(&mut self, sib: OrderCoreId, filled: OrderCoreId, law: ContingencyType) {
        // the law's word for the notes, and the cause its leg's strategy hears: a held leg's from the core, a resting
        // one's from the place that answers the cancel sent for it (decision 0339)
        let (word, cause) = match law {
            ContingencyType::Oco => ("OCO", CancelCause::Oco),
            ContingencyType::Ouo => ("OUO", CancelCause::Ouo),
            ContingencyType::Oto => ("OTO", CancelCause::ParentEnded),
        };
        if let Some(held) = self.cold.held_orders.with(&mut self.rare, |s| s.shift_remove(sib)) {
            if self.keeps_recent() {
                let (sibling, filled) = (self.name_of_number(sib), self.name_of_number(filled));
                let note = NoteCoreContingency::SiblingDroppedHeld { law: word, sibling, filled };
                self.say_contingency(note);
            }
            self.tell_held_leg_dropped(&held, cause);
        } else {
            let engine_index = self.engine_of_number(sib);
            let had = self.figures_of_number(sib).map_or(0.0, |mo| mo.filled_qty);
            if law == ContingencyType::Oco && had > 0.0 {
                self.note_double_fill(sib, filled, had);
            }
            // by its key (its mint's, filed beside its facts): no text parsed back
            let key = self.key_of_leg(sib);
            if !self.engine_mut(engine_index).cancel_order_with_intent(
                key,
                OrderCancelIntent::Unspecified,
                cause,
            ) && self.cold.contingency.contains(sib)
            {
                // A row that exists but is terminal is "not live"; no row at all is "not in".
                let live = self.figures_of_number(sib).is_some();
                let why = if live { "not live in the registry" } else { "not in the registry" };
                let (sibling, filled) = (self.name_of_number(sib), self.name_of_number(filled));
                tracing::warn!(
                    target: "vike_core::core",
                    filled = filled.as_str(),
                    "{word} sibling {sibling} NOT cancelled: {why}"
                );
                self.say_contingency(if live {
                    NoteCoreContingency::SiblingNotCancelledNotLive { law: word, sibling, filled }
                } else {
                    NoteCoreContingency::SiblingNotCancelledNotInRegistry {
                        law: word,
                        sibling,
                        filled,
                    }
                });
            } else {
                if self.keeps_recent() {
                    let (sibling, filled) = (self.name_of_number(sib), self.name_of_number(filled));
                    let note = NoteCoreContingency::SiblingCanceled { law: word, sibling, filled };
                    self.say_contingency(note);
                }
                let race = ContingencyRace { leg: sib, twin: filled, engine_index, filled: had };
                self.cold.contingency_races.with(&mut self.rare, |races| races.push(race));
            }
        }
        self.cold.contingency.with(&mut self.rare, |b| b.remove(sib));
        self.cold.ouo.forget_leg(sib);
    }

    /// **Tell the mount that minted the HELD leg `held` (never sent) that it ended**: a terminal `Canceled` of
    /// `cause`, on the order-event lane, which retires its id at delivery. It was minted and journaled and its id
    /// named it, so a drop with a ring line alone would leave its mount waiting for an end that never comes (decision
    /// 0305's defect 2). Only a leg a MOUNTED strategy minted is told (its order client id's mount), so an
    /// operator's bracket on a mounted pair adds no line; a leg dropped inside its own mount's lowering, which
    /// attributes its ids only once it returns, waits in `CoreHot::held_legs_dropped` until then
    /// ([`Self::tell_held_legs_of_lowering`]).
    ///
    /// How often: once per held leg the book drops (a sibling resolved away, a cancel, a scope's clear, a parent's end,
    /// a lowering's drop).
    fn tell_held_leg_dropped(&mut self, held: &OrderRequest, cause: CancelCause) {
        let id = held.order_client_id;
        if self.mount_for_order(self.hot.orders.id_of_key(id)).is_some() {
            let engine_index = self.held_release_engine(id, held.venue);
            let kind = vike_model::OrderEventKind::Canceled { cause, error: None };
            let key = vike_model::InstrumentKey { venue: held.venue, symbol: held.symbol };
            self.queue_order_event_of_key(engine_index, key, id, kind);
        } else if let Some(waiting) = self.hot.held_legs_dropped.as_mut() {
            waiting.push((held.clone(), cause));
        }
    }

    /// Tell the held legs `dropped` inside a mount's lowering, now that its ids are attributed: each a mounted
    /// strategy minted ([`Self::tell_held_leg_dropped`]); the rest were no mount's and are told nobody.
    ///
    /// How often: once per mount's lowering that dropped a held leg; never for one that dropped none.
    pub(crate) fn tell_held_legs_of_lowering(&mut self, dropped: Vec<(OrderRequest, CancelCause)>) {
        for (held, cause) in dropped {
            self.tell_held_leg_dropped(&held, cause);
        }
    }

    /// Spend `filled`'s fill of `qty` at `px` over its OUO `siblings` by `vike_execution::ouo_sibling_sizes` (the
    /// one choice the paper book and the simulator make too): a ladder's stop SHARES it, `qty` IN TOTAL with the target farthest from `px` first; any other
    /// OUO leg takes `qty` off EACH sibling (`ContingencyBook::ouo_shares_its_fill`, ruling 3 of the
    /// wave). Then carry out what each is left at: held, its request is resized in place (it is not at
    /// the venue, and its release is judged whole); live, it is modified (decision 0244: native, or a
    /// reduce-only stop placed new first); nothing left, it is cancelled. A sibling in neither the held
    /// map nor a registry has gone and takes nothing. Asked before the book drops anything of the fill.
    /// The spend breaks a tie by the order of `siblings` (the group's `linked` order), as on every lane.
    ///
    /// How often: once per fill of an OUO leg that has siblings.
    #[cold]
    #[inline(never)]
    fn resize_ouo_siblings(
        &mut self,
        filled: OrderCoreId,
        siblings: Vec<OrderCoreId>,
        qty: f64,
        px: f64,
        now: i64,
    ) {
        let shares = self.cold.contingency.ouo_shares_its_fill(filled);
        let legs: Vec<(OrderCoreId, f64, f64)> = siblings
            .into_iter()
            .filter_map(|s| {
                let (req, left) = match self.cold.held_orders.get(s) {
                    Some(req) => (req, req.qty),
                    None => {
                        let mo = self.figures_of_number(s).filter(|mo| mo.status.is_live())?;
                        // the size an earlier fill gave it, which a modify in flight has not moved
                        // the registry to yet
                        let wanted = self.cold.ouo.size(s).map(|w| w.want);
                        (mo.request, wanted.unwrap_or(mo.request.qty - mo.filled_qty))
                    }
                };
                let at = req.trigger_price.or(req.price).unwrap_or(px);
                Some((s, at, left))
            })
            .collect();
        for (sib, left) in vike_execution::ouo_sibling_sizes(shares, qty, px, legs) {
            match left {
                None => self.cancel_fill_sibling(sib, filled, ContingencyType::Ouo),
                Some(left) => self.resize_ouo_leg(sib, left, filled, now),
            }
        }
    }

    /// Resize the OUO leg `sib` to `left` unfilled, `filled`'s fill having spent the rest: the leg's
    /// wanted size becomes `left`, and it is sent unless a cancel-then-new modify of the leg is in
    /// flight, whose end sends it ([`Self::resize_after_modify`]).
    ///
    /// How often: once per OUO sibling a fill resizes to what is left.
    fn resize_ouo_leg(&mut self, sib: OrderCoreId, left: f64, filled: OrderCoreId, now: i64) {
        if let Some(held) = self.cold.held_orders.get_mut(sib) {
            held.qty = left;
            if self.keeps_recent() {
                let (sibling, filled) = (self.name_of_number(sib), self.name_of_number(filled));
                self.say_contingency(NoteCoreContingency::OuoResizedHeld { sibling, left, filled });
            }
            return;
        }
        match self.cold.ouo.size_mut(sib) {
            Some(size) => size.want = left,
            None => self.cold.ouo.sizes.push((sib, OuoSize { want: left, asked: None })),
        }
        if self.modify_in_flight(self.key_of_leg(sib)) {
            if self.keeps_recent() {
                let (sibling, filled) = (self.name_of_number(sib), self.name_of_number(filled));
                let note = NoteCoreContingency::OuoResizeDeferred { sibling, left, filled };
                self.say_contingency(note);
            }
            return;
        }
        self.send_ouo_size(sib, left, Some(filled), now);
    }

    /// Send the OUO leg `sib`'s size `left` through the modify (decision 0244), and remember the size a
    /// cancel-then-new modify it starts is placing. `filled` is the leg whose fill moved it, `None` when the leg's
    /// modify ended ([`Self::resize_after_modify`]): which of the two the note says.
    ///
    /// How often: once per OUO leg's new size sent (a fill's resize, a modify's end that left a size to send).
    fn send_ouo_size(
        &mut self,
        sib: OrderCoreId,
        left: f64,
        filled: Option<OrderCoreId>,
        now: i64,
    ) {
        let engine = self.engine(self.engine_of_number(sib));
        let Some(mo) = self.figures_of_number(sib) else { return };
        // The modify's quantity is what the venue reads it as (`vike_venues::venue_modify`): a
        // replacement and an in-place REMAINING modify rest `left`, an in-place TOTAL one counts the lots
        // the order has already executed too.
        let new_qty = if engine.modify_mode_of(mo.request)
            == Some(vike_venues::venue_modify_mode::ModifyMode::CancelThenNew)
        {
            left
        } else {
            let semantics = engine
                .client
                .modify_semantics()
                .unwrap_or_else(|| vike_venues::modify_semantics(engine.venue));
            semantics.already_in_position(mo.filled_qty) + left
        };
        if self.keeps_recent() {
            let sibling = self.name_of_number(sib);
            self.say_contingency(match filled {
                Some(filled) => {
                    let filled = self.name_of_number(filled);
                    NoteCoreContingency::OuoResized { sibling, left, filled }
                }
                None => NoteCoreContingency::OuoResizedAfterModify { sibling, left },
            });
        }
        let sib_key = self.key_of_leg(sib);
        self.modify_resting(sib_key, Some(new_qty), None, None, now);
        if self.modify_in_flight(sib_key)
            && let Some(s) = self.cold.ouo.size_mut(sib)
        {
            s.asked = Some(left);
        }
    }

    /// A cancel-then-new modify of the order keyed `old` ended (`new` its replacement's key, `None` when none was
    /// placed), both orders of engine `engine_index`: when the OUO leg it was (the book keys it by `new` once that was
    /// answered) is wanted at another size than the modify placed, because a fill moved it while the modify was in
    /// flight, the one more resize that size needs is sent now. Asked from `finish_modify`, after the book drive.
    ///
    /// How often: once per cancel-then-new modify's end (`finish_modify`).
    pub(crate) fn resize_after_modify(
        &mut self,
        engine_index: usize,
        old: OrderIdKey,
        new: Option<OrderIdKey>,
        now: i64,
    ) {
        if self.cold.ouo.sizes.is_empty() {
            return; // no leg is wanted at a size: the lookup below answers nothing
        }
        let new = new.and_then(|new| self.number_of_key(Some(engine_index), new));
        let leg = match new {
            Some(new) if self.cold.contingency.contains(new) => new,
            _ => {
                let Some(old) = self.number_of_key(Some(engine_index), old) else { return };
                old
            }
        };
        let Some(s) = self.cold.ouo.size_mut(leg) else { return };
        let (want, asked) = (s.want, s.asked.take());
        let Some(rests) = self.figures_of_number(leg).map(|mo| mo.request.qty - mo.filled_qty)
        else {
            return;
        };
        // The modify that placed this very size has had its answer, refused or not: no loop on a refusal.
        let answered = asked.is_some_and(|a| (a - want).abs() <= 1e-12);
        if (want - rests).abs() > 1e-12 && !answered && self.cold.contingency.contains(leg) {
            self.send_ouo_size(leg, want, None, now);
        }
    }

    /// Say a double fill: `leg` filled `qty` though `twin`'s fill had resolved it away (both legs of
    /// the group traded). Alert only: the position is the venue's to check.
    ///
    /// How often: once per double fill (both legs of a group traded).
    #[cold]
    #[inline(never)]
    fn note_double_fill(&mut self, leg: OrderCoreId, twin: OrderCoreId, qty: f64) {
        let (leg, twin) = (self.name_of_number(leg), self.name_of_number(twin));
        tracing::warn!(
            target: "vike_core::core",
            leg = leg.as_str(),
            twin = twin.as_str(),
            qty,
            "contingency DOUBLE FILL"
        );
        self.say_contingency(NoteCoreContingency::DoubleFill { leg, qty, twin });
    }

    /// The drain-loop boundary's look at the legs a fill sent a cancel to ([`ContingencyRace`]): one
    /// that ended having filled more than it had is a double fill, said once; one that ended any other
    /// way, or left the registry, is forgotten; one still live is kept. The caller has gated on
    /// `RARE_CONTINGENCY_RACES`.
    ///
    /// How often: once per drain-loop boundary while a leg a fill cancelled is watched (`RARE_CONTINGENCY_RACES`).
    pub(crate) fn note_contingency_races(&mut self) {
        let races = self.cold.contingency_races.with(&mut self.rare, std::mem::take);
        for r in races {
            let engine = self.engine(r.engine_index);
            let at = match engine.registry.position_of(r.leg) {
                Some(at) => Some(at),
                None => engine.registry.get_index_of(&self.key_of_leg(r.leg)),
            };
            let Some((key, mo)) = at.and_then(|at| {
                Some((engine.registry.key_at(at)?, engine.registry.figures_at(at)?))
            }) else {
                continue;
            };
            if !mo.status.is_terminal() {
                self.cold.contingency_races.with(&mut self.rare, |races| races.push(r));
                continue;
            }
            // what it filled in all, a fill its venue reported after its cancel included; the key is the slot's, not
            // the leg's id text parsed back
            let filled = engine.final_filled(&key, mo.filled_qty);
            if filled > r.filled + 1e-12 {
                self.note_double_fill(r.leg, r.twin, filled - r.filled);
            }
        }
    }

    /// Live-runtime OTO/OCO terminal drive: a contingency leg that terminalized (canceled / rejected /
    /// DENIED / expired). One that FILLED some first arms its held OTO children for their share of what
    /// it filled ([`Self::release_armed_children`]): its fills are over, and what it filled is its full
    /// fill (decision 0264), so a bracket's exits protect exactly the filled part. One that filled
    /// NOTHING can never arm them — cascade-drop them (they were never sent to the venue, so there is
    /// nothing to cancel there; the mount that minted each hears a terminal `Canceled` naming its
    /// parent's end). Either way the terminated leg's OWN book entry goes (stop the stale-entry leak).
    /// The paper oracle's `expire_children_of` on the live path, plus own-entry cleanup. Already-armed
    /// (live) children are LEFT — they are real resting orders now, cleaned by their own terminal event.
    ///
    /// A dying PROTECTIVE EXIT (a released leg with a parent — e.g. a stop-loss the venue rejected)
    /// is SURFACED (warn + recent-events note) so the operator knows a leg of the protection died;
    /// when it was a STOP and no other stop covers the position it protected, a second line,
    /// `POSITION WITHOUT STOP` ([`Self::note_bracket_stop_died`]), says the position is naked now.
    /// Its surviving OCO sibling's fate is the [`crate::CoreConfig::oco_cancel_sibling_on_dead_exit`]
    /// knob:
    ///
    /// - **OFF (default)** — the sibling is KEPT, not auto-canceled: a position that just lost one
    ///   protective leg retains whatever protection it still has (a naked position is the worse
    ///   default). Only a FILL cancels a sibling.
    /// - **ON** — the surviving OCO sibling is ALSO canceled and cleaned from the book, through the
    ///   SAME mechanics the fill-driven OCO-cancel uses ([`Self::drive_contingency_on_fill`]): a
    ///   still-held sibling is dropped, a resting one is canceled at the venue (its authoritative
    ///   `OrderCanceled` re-enters here, but the book no longer holds it, so that is a no-op). A
    ///   deployment that prefers a fully flat book over partial protection opts into this.
    ///
    /// How often: once per end (cancelled, refused, denied, expired) of a contingency leg, and per modify's end of a
    /// linked leg; never for a plain order.
    pub(crate) fn drive_contingency_on_terminal(&mut self, leg: OrderCoreId) {
        if self.rare & RARE_CONTINGENCY == 0 || !self.cold.contingency.contains(leg) {
            return;
        }
        let ouo = self.cold.contingency.kind_of(leg) == Some(vike_model::ContingencyType::Ouo);
        if ouo {
            // An OUO leg's fills that reached no drive are spent before it goes: only what of them was
            // not driven yet, so none is spent twice.
            let now = self.core_clock_of(self.engine_of_number(leg));
            if let Some((filled, px)) =
                self.figures_of_number(leg).map(|mo| (mo.filled_qty, mo.average_fill_price))
            {
                let undriven = self.cold.ouo.undriven(leg, filled);
                if undriven > 1e-12 {
                    self.drive_contingency_on_fill(leg, undriven, px, false, now);
                }
            }
        }
        // A parent that filled some before it ended (a volume cap, an IOC's rest, a cancel): its fills are over, and
        // what it filled is its full fill (decision 0264), so its held OTO children arm for their share of it, counted
        // over every order of its modify chain. Only the arming of `on_fill` is acted on: an OCO sibling is kept and an
        // OUO one was driven per fill (above).
        let part = self.figures_of_number(leg).map(|mo| {
            let at = self.engine_of_number(leg);
            let table = if self.rare & RARE_RESTORED_CHAIN_ENDS == 0 {
                &[][..]
            } else {
                self.cold.restored_chain_ends.as_slice()
            };
            let (e, own) =
                (self.engine(at), (mo.request.order_client_id, mo.filled_qty, mo.request.qty));
            filled_over_chain(&e.registry, e.chains(), table, at, own)
        });
        if let Some(part) = part.filter(|&(filled, size)| filled > 0.0 && size > 0.0) {
            let now = self.engine(self.engine_of_number(leg)).now_ms;
            let _arms_only = self.cold.contingency.with(&mut self.rare, |b| b.on_fill(leg, part.0));
            self.resize_held_tiers(leg, part);
            self.release_armed_children(leg, Some(part), now);
        }
        // Snapshot whether this is a dead protective exit BEFORE the removals below borrow the book.
        let dead_exit_parent = self.cold.contingency.parent_of(leg);
        // The dead exit's surviving OCO siblings, captured NOW, before its own book entry is removed
        // below — that removal drops the `linked` list `siblings_of` reads. They are what the keep line
        // below names (is one of them a STOP?), and, with the opt-in knob
        // (`CoreConfig::oco_cancel_sibling_on_dead_exit`, default OFF), what is cancelled: OFF leaves
        // `doomed_siblings` empty and the cancel block inert, so the keep-protection default stands.
        let linked_siblings: Vec<OrderCoreId> = if dead_exit_parent.is_some() {
            self.cold.contingency.siblings_of(leg)
        } else {
            Vec::new()
        };
        // The ones the book still lists survive: a sibling it dropped already resolved.
        let survivors: Vec<OrderCoreId> = linked_siblings
            .iter()
            .copied()
            .filter(|&sib| self.cold.contingency.contains(sib))
            .collect();
        // An OUO leg's death cancels none of its siblings, whatever the knob says: OUO resizes, and a
        // ladder's stop cancelled because a target died would leave the position without one.
        let doomed_siblings: Vec<OrderCoreId> =
            if self.hot.config.oco_cancel_sibling_on_dead_exit && !ouo {
                linked_siblings
            } else {
                Vec::new()
            };
        let mut queue = vec![leg];
        while let Some(parent) = queue.pop() {
            for child in self.cold.contingency.children_of(parent) {
                if self.cold.contingency.is_held(child) {
                    let held =
                        self.cold.held_orders.with(&mut self.rare, |s| s.shift_remove(child));
                    self.cold.contingency.with(&mut self.rare, |b| b.remove(child));
                    if self.keeps_recent() {
                        let (child, parent) =
                            (self.name_of_number(child), self.name_of_number(parent));
                        self.say_contingency(NoteCoreContingency::OtoDropped { child, parent });
                    }
                    if let Some(held) = held {
                        self.tell_held_leg_dropped(&held, CancelCause::ParentEnded);
                    }
                    queue.push(child);
                }
            }
        }
        self.cold.contingency.with(&mut self.rare, |b| b.remove(leg));
        self.cold.ouo.forget_leg(leg);
        let Some(parent) = dead_exit_parent else {
            return;
        };
        // A dead STOP leaves the position it protected with none: say so, once (alert only; the
        // lines below keep the take-profit and, with the knob, cancel it).
        // `reconcile_stops.rs` carries the rule and the reasons.
        self.note_bracket_stop_died(leg, parent);
        let (order_client_id, parent) = (self.name_of_number(leg), self.name_of_number(parent));
        if doomed_siblings.is_empty() {
            self.say_dead_exit_kept(&order_client_id, &parent, &survivors);
            return;
        }
        // KNOB ON: cancel every surviving OCO sibling too — the same mechanics as the fill-driven
        // cancel (`drive_contingency_on_fill`): a still-held sibling is dropped, a resting one is
        // canceled at the venue; each leaves the book.
        for sib in doomed_siblings {
            let (sibling, exit) = (self.name_of_number(sib), order_client_id.clone());
            if let Some(held) = self.cold.held_orders.with(&mut self.rare, |s| s.shift_remove(sib))
            {
                self.say_contingency(NoteCoreContingency::DeadExitSiblingDroppedHeld {
                    sibling,
                    exit,
                });
                self.tell_held_leg_dropped(&held, CancelCause::Oco);
            } else {
                let (engine_index, key) = (self.engine_of_number(sib), self.key_of_leg(sib));
                self.engine_mut(engine_index).cancel_order_with_intent(
                    key,
                    OrderCancelIntent::Unspecified,
                    CancelCause::Oco,
                );
                self.say_contingency(NoteCoreContingency::DeadExitSiblingCanceled {
                    sibling,
                    exit,
                });
            }
            self.cold.contingency.with(&mut self.rare, |b| b.remove(sib));
        }
        tracing::warn!(
            target: "vike_core::core",
            order_client_id = order_client_id.as_str(),
            parent = %parent,
            "protective exit leg terminated UNFILLED — sibling-cancel knob ON: the surviving OCO \
             sibling was canceled (book left flat)"
        );
        let exit = order_client_id;
        self.say_contingency(NoteCoreContingency::DeadExitSiblingsCanceled { exit, parent });
    }

    /// **The words of a dead protective exit whose siblings were KEPT** (knob OFF, or nothing left to cancel): surface
    /// the death and say what protection the position still has. Only a STOP among the survivors is protection: a
    /// take-profit closes a winner and leaves the loss open, and with no survivor at all the bracket has nothing left,
    /// so the line says which of the three it is. Cold and out of line on purpose: [`Self::drive_contingency_on_terminal`]
    /// is called from the fold's `dispatch`, so the words must not grow it.
    ///
    /// How often: once per protective exit that died with its siblings kept.
    #[cold]
    #[inline(never)]
    fn say_dead_exit_kept(
        &mut self,
        order_client_id: &OrderClientId,
        parent: &OrderClientId,
        survivors: &[OrderCoreId],
    ) {
        if survivors.iter().any(|&sib| self.leg_is_stop(sib)) {
            tracing::warn!(
                target: "vike_core::core",
                order_client_id = order_client_id.as_str(),
                parent = %parent,
                "protective exit leg terminated UNFILLED — the position keeps its remaining OCO \
                 protection (the surviving sibling is not auto-canceled)"
            );
            let (exit, parent) = (order_client_id.clone(), parent.clone());
            self.say_contingency(NoteCoreContingency::DeadExitStopKept { exit, parent });
        } else if survivors.is_empty() {
            tracing::warn!(
                target: "vike_core::core",
                order_client_id = order_client_id.as_str(),
                parent = %parent,
                "protective exit leg terminated UNFILLED — no OCO sibling is left, so this bracket \
                 leaves the position with NO stop"
            );
            let (exit, parent) = (order_client_id.clone(), parent.clone());
            self.say_contingency(NoteCoreContingency::DeadExitNoSibling { exit, parent });
        } else {
            let names: Vec<OrderClientId> =
                survivors.iter().map(|&s| self.name_of_number(s)).collect();
            let sibs = names.iter().map(OrderClientId::as_str).collect::<Vec<_>>().join(", ");
            tracing::warn!(
                target: "vike_core::core",
                order_client_id = order_client_id.as_str(),
                parent = %parent,
                survivors = %sibs,
                "protective exit leg terminated UNFILLED — the surviving OCO sibling is not a stop \
                 (a take-profit closes a winner and leaves the loss open), so the position has NO \
                 stop from this bracket; the sibling is not auto-canceled"
            );
            let (exit, parent) = (order_client_id.clone(), parent.clone());
            let siblings = List::texts(names.iter());
            self.say_contingency(NoteCoreContingency::DeadExitKeptNotStop {
                exit,
                parent,
                siblings,
            });
        }
    }

    /// Whether the contingency leg `leg` is a STOP (`Stop` or `StopLimit`), the one kind of exit that protects a
    /// position: a take-profit closes a winner and leaves the loss open. A leg the core still holds is read from the
    /// held map, a live one from its engine's registry; a leg found in neither is not claimed to be a stop.
    ///
    /// How often: once per surviving leg a dead exit's words weigh (`say_dead_exit_kept`).
    fn leg_is_stop(&self, leg: OrderCoreId) -> bool {
        let kind = match self.cold.held_orders.get(leg) {
            Some(req) => Some(&req.order_type),
            None => self.figures_of_number(leg).map(|mo| &mo.request.order_type),
        };
        matches!(kind, Some(OrderType::Stop | OrderType::StopLimit))
    }

    /// Cancel a HELD (not-yet-at-venue) contingency leg: drop it from `held_orders` and the book.
    /// Returns `true` iff `leg` was held (so a cancel caller skips the venue path). A held leg has no
    /// registered order to terminalize, so this NOTES the removal rather than emitting an
    /// `OrderCanceled` the FSM would drop as an unknown order client id; the mount that minted it hears a
    /// `Canceled` on the order-event lane ([`Self::tell_held_leg_dropped`]), for `cause`, the cause its verb carries
    /// (decision 0339). Its OTO parent's `linked` list still
    /// names it, but `on_fill`/`children_of` resolve by the BOOK, from which it is now gone, so the
    /// parent's later fill neither releases nor references it.
    ///
    /// How often: once per cancel or take that names a HELD leg; never for a live order.
    pub(crate) fn cancel_held(&mut self, leg: OrderCoreId, cause: CancelCause) -> bool {
        if let Some(held) = self.cold.held_orders.with(&mut self.rare, |s| s.shift_remove(leg)) {
            self.cold.contingency.with(&mut self.rare, |b| b.remove(leg));
            if self.keeps_recent() {
                let exit = self.name_of_key(held.order_client_id);
                self.say_contingency(NoteCoreContingency::HeldExitCanceled { exit });
            }
            self.tell_held_leg_dropped(&held, cause);
            true
        } else {
            false
        }
    }

    /// Drop every HELD contingency leg matching a `(venue, symbol)` scope (`None` = any) from
    /// `held_orders` + the book — the `MassCancel` scoped twin of [`Self::cancel_held`]. Live legs are
    /// NOT touched here (the engine's `mass_cancel` cancels those at the venue; their `OrderCanceled`
    /// cleans the book).
    ///
    /// ⚠ **The scope is a VENUE, never an account, and that is the right shape.** A held exit is
    /// matched on its `OrderRequest::venue` — the canonical exchange id both accounts of a venue
    /// carry — so this drops both accounts' held exits. The arm above fans over
    /// [`Self::exit_scope_engines`], so the operator path cancels exactly the books this empties: an
    /// arm that cancelled one engine would leave the second account its resting orders without the
    /// exits that covered them.
    ///
    /// **`engines` NARROWS it to the held exits of those engines** — `Some` exactly when the
    /// payload NAMED an account (`OrderIntent::MassCancel`'s `account`), carrying the engine set
    /// the cancel itself reached. Each held exit is attributed to the engine its release would
    /// reach ([`Self::held_release_engine`], the one answer `submit_resolved` acts on), so
    /// `mass-cancel binance ALT` drops ALT's held exits and leaves the default account's, whose
    /// entries are still live and still need them. `None` is the venue-wide clear above.
    /// The replay twin (`crates/vike-journal/src/fold.rs`'s `fold_intent_scope`) has no engine to narrow
    /// by and needs none: it is single-engine by construction, and on one engine the narrowed set
    /// IS the venue scope.
    ///
    /// **`owner` NARROWS it to the held exits that MOUNT minted** — `Some` for a mount's own
    /// mass-cancel (`EngineRoute::Mount`, whose intent names no account): never another mount's,
    /// an operator's or another account's exit on the pair (`CoreOrders::mount`, which every
    /// replay core is seeded with too).
    ///
    /// How often: once per mass cancel that names a venue, per venue.
    pub(crate) fn clear_held_scope(
        &mut self,
        venue: Option<vike_model::Venue>,
        symbol: Option<vike_marketdata::Symbol>,
        engines: Option<&[usize]>,
        owner: Option<usize>,
    ) {
        let doomed: Vec<OrderCoreId> = self
            .cold
            .held_orders
            .iter()
            .filter(|(c, r)| {
                venue.is_none_or(|v| r.venue == v)
                    && symbol.is_none_or(|s| r.symbol == s)
                    && engines.is_none_or(|set| {
                        set.contains(&self.held_release_engine(r.order_client_id, r.venue))
                    })
                    && owner.is_none_or(|m| self.hot.orders.mount(*c) == Some(m))
            })
            .map(|(c, _)| c)
            .collect();
        for c in doomed {
            let held = self.cold.held_orders.with(&mut self.rare, |s| s.shift_remove(c));
            self.cold.contingency.with(&mut self.rare, |b| b.remove(c));
            // its mount hears the end (decision 0303: no order vanishes), an operator's leg nobody
            if let Some(held) = held {
                self.tell_held_leg_dropped(&held, CancelCause::User);
            }
        }
    }

    /// Clear every ARMED conditional matching a `(venue, symbol)` scope (`None` = any) — the
    /// `MassCancel` twin of [`Self::clear_held_scope`], and the ONE spelling of "a book is being
    /// emptied", so an arm's account entry ([`crate::emulator::OrderEmulationBook::cond_engine`]) cannot be left behind by a
    /// site that remembered to clear the book and forgot the map.
    ///
    /// Two passes rather than one because the ids are read from `order_emulation_arms` and spent on
    /// `cond_engine`; the books are few (one per armed `(venue, symbol)`).
    ///
    /// ⚠ **VENUE-KEYED, like the books themselves.** `order_emulation_arms` is keyed `(venue, symbol)`
    /// — an EXCHANGE fact, which is why an arm needs `cond_engine` to remember which account armed
    /// it at all — so emptying one book empties both accounts' arms. As with
    /// [`Self::clear_held_scope`], that matches the cancel because the `MassCancel` arm fans over
    /// [`Self::exit_scope_engines`]; a mount's own cancel is narrowed by `owner` below.
    ///
    /// `engines` narrows it exactly as it narrows [`Self::clear_held_scope`]: `Some` when the
    /// payload NAMED an account, and then only the arms that would FIRE onto one of those engines
    /// ([`Self::armed_engine`]) leave the shared book — each through `ConditionalArms::disarm`, so
    /// the other account's stop keeps its place in fire order. An arm whose fire reaches NO engine
    /// (a restored arm on a venue with several accounts, which the Submit arm refuses as ambiguous)
    /// is in no named account's scope, so a narrowed clear leaves it. `None` empties the whole
    /// book. `owner` narrows it to the arms that MOUNT armed
    /// (`OrderEmulationArmRoute::mount`), as it narrows [`Self::clear_held_scope`], and a mount's clear forgets
    /// only the fired stops it armed (`OrderEmulationStopClose::mount`).
    ///
    /// How often: once per mass cancel: per venue it names, once for one that names none.
    pub(crate) fn clear_conditional_scope(
        &mut self,
        venue: Option<vike_model::Venue>,
        symbol: Option<vike_marketdata::Symbol>,
        engines: Option<&[usize]>,
        owner: Option<usize>,
    ) {
        // the venue and the symbol compared as values (the intent typed them at its door)
        let in_scope = |k: &vike_model::InstrumentKey| {
            venue.is_none_or(|want| k.venue == want) && symbol.is_none_or(|want| k.symbol == want)
        };
        // A core-held stop that fired and is awaiting its close's verdict is part of the book being
        // emptied: do not re-arm it behind the mass-cancel or market-exit (a mount's: its own stops only).
        if self.rare & RARE_FIRED_STOPS != 0 {
            self.forget_fired_stops(venue, symbol, engines, owner);
        }
        if engines.is_none() && owner.is_none() {
            // The venue-wide clear: every arm in scope leaves, and the
            // books are emptied whole.
            let doomed: Vec<OrderIdKey> = self
                .cold
                .emulated
                .order_emulation_arms
                .iter()
                .filter(|(k, _)| in_scope(k))
                .flat_map(|(_, b)| b.iter().map(|(arm, _)| arm))
                .collect();
            self.cold.emulated.with(&mut self.rare, |e| {
                for arm in doomed {
                    e.forget_arm(arm);
                }
            });
            for (k, book) in self.cold.emulated.books_mut() {
                if in_scope(k) {
                    book.clear();
                }
            }
            self.refresh_tick_conditionals();
            return;
        }
        // The NARROWED clear: only the arms that fire onto one of `engines` and that `owner` armed, each
        // disarmed out of the shared book by id so the survivors keep their fire order. An arm whose fire
        // reaches no engine (`armed_engine` answers `None`) is not in the named account's scope.
        let mut doomed: Vec<(vike_model::InstrumentKey, OrderIdKey)> = Vec::new();
        for (k, book) in self.cold.emulated.order_emulation_arms.iter().filter(|(k, _)| in_scope(k))
        {
            for (arm, _) in book.iter() {
                let on_engines = engines.is_none_or(|set| {
                    self.armed_engine(arm, k.venue).is_some_and(|e| set.contains(&e))
                });
                let armed_by =
                    |m| self.cold.emulated.cond_engine.get(arm).and_then(|r| r.mount) == Some(m);
                if on_engines && owner.is_none_or(armed_by) {
                    doomed.push((*k, arm));
                }
            }
        }
        for &(k, arm) in &doomed {
            self.cold.emulated.with(&mut self.rare, |e| e.forget_arm(arm));
            if let Some(book) = self.cold.emulated.book_mut(k) {
                let removed = book.disarm(arm);
                debug_assert!(removed, "the walk above read this arm out of this book");
            }
        }
        self.refresh_tick_conditionals();
    }
}

/// `(filled, size)` of the logical order a leg is, over its whole modify chain, given the leg's `own` key, fill and size
/// on the engine `at` whose `registry` and `chains` hold it and the boot's ended chain records `restored`
/// (`CoreCold::restored_chain_ends`, every engine's): a cancel-then-new re-keys the book to the replacement
/// (`cold/modify.rs`'s `ModifyAct::CancelOld`), so the leg's own record holds only what filled since. Every member
/// names the chain's root (`OrderRecord::replaces`), whose size the children were made for. One match: a chain whose
/// root the registry holds sums its members there; a leg never replaced is its own record, with no registry walk; any
/// other leg is of a RESTORED chain (a boot puts no ended order back, and the venue's pass adopts the live member with
/// no lineage). Its root is `OrderChainMembers::root_of`'s (its key's first generation, or the `Snapshot`'s chain row),
/// and its ended members' fills and its root's size are the boot's records of them where the registry holds none; with
/// no record of the root's size the leg's own share stands (its own fill over its own size), never another member's
/// fill over it. A refold keeps the root and every member that filled of a chain still open (`vike_execution`'s
/// `journal_keeps`), and so does every `Snapshot` a booted core writes (the records ride it).
///
/// A plain function, as `boot_restore.rs`'s `rest_restored_orders` is and for its reason: only an OTO parent's end comes
/// here (`CoreThread::drive_contingency_on_terminal`).
///
/// shortcut: a `Snapshot` written after a restart but before the pass adopts the chain's live member, then a second
/// crash, loses an ended root created more than `ENDED_ORDER_KEEP_MS` before the newest member it kept (no unended
/// member keeps it open), so that boot releases at the live member's own share, as before a restore kept chains: less
/// than the chain filled where the member holds the chain's rest, more where a modify cut its size below that rest.
/// Carry the keys the restore owes in the `Snapshot` (a journal field) if a node ever crashes twice in that window.
///
/// How often: once per end of a contingency leg that filled some, over its modify chain.
#[cold]
#[inline(never)]
fn filled_over_chain(
    registry: &vike_execution::execution_engine::OrderRegistryOrders,
    chains: &vike_execution::execution_engine::OrderChainMembers,
    restored: &[(usize, Vec<(OrderIdKey, vike_model::OrderRecord)>)],
    at: usize,
    (key, own_filled, own_size): (OrderIdKey, f64, f64),
) -> (f64, f64) {
    match registry.get(&key).and_then(|r| r.replaces) {
        Some(root) if registry.contains_key(&root) => {
            let members = registry.values().filter(|r| r.replaces == Some(root));
            let filled = vike_math::summation::compensated_sum(members.map(|r| r.filled_qty));
            (filled, registry.get(&root).map_or(own_size, |r| r.request.qty))
        }
        // an order never replaced, and no row to say otherwise: no chain (the common case, one compare)
        None if chains.is_empty() && key.first_generation() == key => (own_filled, own_size),
        _ => {
            let root = chains.root_of(registry, key);
            let restored = (restored.iter())
                .find(|(e, _)| *e == at)
                .map_or(&[][..], |(_, ends)| ends.as_slice());
            // the size the children were made for: the root's, in the registry, else in the boot's records. With
            // neither, the leg's own share: another member's fill over the leg's own size would release past it
            let root_size = (registry.get(&root).map(|r| r.request.qty))
                .or_else(|| restored.iter().find(|(k, _)| *k == root).map(|(_, r)| r.request.qty));
            let Some(size) = root_size else {
                return (own_filled, own_size);
            };
            // the chain's ended members the boot read and no registry holds (the registry's record is fresher)
            let ended = || {
                (restored.iter())
                    .filter(|(k, r)| r.replaces == Some(root) && !registry.contains_key(k))
                    .map(|(_, r)| r)
            };
            if root == key && ended().next().is_none() {
                return (own_filled, own_size);
            }
            // each member the registry holds: linked, or adopted with no lineage and read to the same root
            let live = registry.iter().filter(|&(k, r)| match r.replaces {
                Some(of) => of == root,
                None if chains.is_empty() && k.first_generation() == k => k == root,
                None => chains.root_of(registry, k) == root,
            });
            let fills = live.map(|(_, r)| r.filled_qty).chain(ended().map(|r| r.filled_qty));
            (vike_math::summation::compensated_sum(fills), size)
        }
    }
}
