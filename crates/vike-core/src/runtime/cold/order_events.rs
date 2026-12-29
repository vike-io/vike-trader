//! COLD: the rare arms of the order events and the applied fills, each called behind its test in
//! `crates/vike-core/src/runtime/hot/order_events.rs` (the role's contract and the types both sides name:
//! `crates/vike-core/src/runtime/strategy_drive/order_events.rs`): a mount's start and status tell, a declared mount's
//! delivery, a fill or an event no mount owns, a waiting mount's own fill, a held end, a refused modify, the restore's
//! fill ends, the row after a fold, the prune's rare branches, the ownership file's records and the restore of its
//! lines.

use super::*;
use crate::runtime::notes::drive_notes::event_kind_word;
use crate::runtime::strategy_drive::broker_drain::DrainVenue;
use crate::runtime::strategy_drive::order_events::{DeliveryReads, delivery_price};
use vike_model::accounts::account_keys::AccountLabel;

/// What a minted order WAS, as `own_order_client_id` records it on the `own` line (`minted_facts`): typed, its
/// words spelled by the ownership file's writer.
#[derive(Default)]
struct MintedFacts {
    venue: Option<vike_model::Venue>,
    symbol: Option<vike_marketdata::Symbol>,
    account: Option<AccountLabel>,
    order_type: Option<vike_model::OrderType>,
    price: Option<f64>,
    trigger_price: Option<f64>,
    reduce_only: bool,
    time_in_force: Option<vike_model::TimeInForce>,
    gtd_expiry: Option<i64>,
    qty: Option<f64>,
}

impl<C: ExecutionClient> CoreThread<C> {
    /// Mount `slot`'s start and status tell before a delivery's hook, at `now`, once `mount_unstarted_or_told` holds
    /// (decision 0305): the hook's price (`delivery_price` of `mark`'s account mark on engine `engine_index`,
    /// `fill_price` a fill's own), valued BEFORE the start's and the tell's hooks, which may move the mark (an order
    /// the start places can fill in the fold), as every delivery valued it before them; `None` once the slot no longer
    /// takes the hook (the tell's policy may stop the mount, its hook may empty the slot). Cold: once a mount has
    /// started only a status tell brings a delivery here, and out of line both delivery loops keep the slot's pointers
    /// in registers across the hook (callgrind of #4780: in line, a neighbour's codegen pushed one onto the stack, +3
    /// instr a fill, +2 an order event).
    ///
    /// How often: once per mount's first delivery and once per due status tell, in a backtest and live; never on a
    /// delivery to a started mount with no tell due.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn mount_started_and_told(
        &mut self,
        slot: usize,
        now: i64,
        engine_index: usize,
        mark: Option<vike_model::InstrumentKey>,
        fill_price: Option<f64>,
    ) -> Option<f64> {
        let mark = mark.and_then(|key| self.mount_account_mark(slot, engine_index, key));
        let price = delivery_price(mark, fill_price);
        self.ensure_mount_started(slot, now);
        self.tell_status_if_due(now);
        (!(self.mount_is_stopped(slot) || self.hot.mounts[slot].is_none())).then_some(price)
    }

    /// **The account mark of `key` on engine `engine_index`, for a delivery to mount `slot`**
    /// (`vike_execution::Engine::account_mark`), read by the indices the slot's broker kept from its last read
    /// (`MountBroker::mark_seen`, `Engine::account_mark_kept`); by key while the slot holds no broker (a drain took it
    /// out). What [`Self::mount_started_and_told`] values a delivery's price off before the start's hooks; a delivery
    /// that starts none values it when its hook asks (`DeliveryQuotes`), off the same kept indices.
    ///
    /// How often: once per delivery that starts its mount or tells its status first; a debug build, once per
    /// delivery too (the price its hook's ask is asserted equal to).
    pub(in crate::runtime) fn mount_account_mark(
        &self,
        slot: usize,
        engine_index: usize,
        key: vike_model::InstrumentKey,
    ) -> Option<f64> {
        let engine = self.engine(engine_index);
        match self.hot.mount_brokers.get(slot) {
            Some(Some(mb)) => engine.account_mark_kept(key, &mb.mark_seen),
            _ => engine.account_mark(key),
        }
    }

    /// Every engine's buffered fills dropped: a fill round of a core with no mount and no emulated order working, where
    /// no one hears a fill ([`Self::dispatch_applied_fills_rounds`], whose accounts folded them already).
    /// How often: never in a backtest (it always has a mount); once a fill round on a live node with no mount.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn applied_fills_clear(&mut self) {
        self.hot.engine.applied_fills.clear();
        for (_, e) in self.hot.extra_engines.iter_mut() {
            e.applied_fills.clear();
        }
    }

    /// The fill `af` of an order no live mount owns ([`Self::dispatch_applied_fills_rounds`], decision 0116): on its
    /// order's engine `engine_index`, `completed` when it ended its order, `parent` when it is a working emulated
    /// order's child, `later` the fills left of its round. A waiting mount's own fill goes to its pending row first
    /// ([`Self::fold_unbound_fill`]; its commission correction leaves before this, and the rounds fold that one). A
    /// stopped mount's straggler (its slot no strategy runs, whose row the rounds folded it into) books into its parked
    /// closed trades, then a parked share is bounded by what the fill left the operator ([`Self::share_clamp`]). A fill
    /// that is neither a waiting mount's nor a forced close's and leaves the shares over the account says so
    /// ([`Self::share_say_over_account`]).
    /// How often: never on a bench row; once a fill of an order no mount owns (an operator order, a liquidation, a
    /// straggler of an unmounted mount, a waiting mount's order).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn fill_without_mount(
        &mut self,
        af: &vike_execution::execution_engine::AppliedFill,
        later: &[vike_execution::execution_engine::AppliedFill],
        engine_index: usize,
        completed: bool,
        parent: bool,
    ) {
        // here, not in the rounds, so the hot loop carries nothing for it (F0, 2026-12-25); the order's number read
        // again as the rounds read it
        let (order, facts) = self.fill_facts(af.order_core_id, &af.fill.order_client_id);
        let taken =
            self.rare & RARE_PENDING_OWNERS != 0 && self.fold_unbound_fill(af, order, engine_index);
        let stopped = facts.mount.filter(|&j| self.hot.mounts.get(j).is_some_and(Option::is_none));
        if let Some(j) = stopped {
            let (id, f) = (self.hot.mount_ids.slot(j), &af.fill);
            // its closed trade, as `fold_unbound_fill` books a waiting mount's
            if self.cold.pending_closed.contains_key(id) {
                let terms = match af.fx {
                    Some(fx) => (fx.value, fx.charge),
                    None => {
                        let value = self.engine(engine_index).account.base_value_of_key(f.symbol);
                        (value, vike_execution::Account::commission_in_settle(value, f))
                    }
                };
                self.book_pending_fill(id, f, terms);
            }
            self.shares_parked_recompute();
            self.share_forget_when_done(id);
        }
        if self.rare & RARE_SHARES_PARKED != 0 {
            let key = vike_model::InstrumentKey { venue: af.fill.venue, symbol: af.fill.symbol };
            self.share_clamp(engine_index, key);
        }
        if parent {
            return; // an operator's emulated order: the law has it
        }
        // …but a forced close (the account-wide margin call's, a Flatten's leg) LIQUIDATES what the mounts hold, so
        // their closed trades and shares book it (`closed_trades.rs`'s "What is booked").
        let forced = self.rare & RARE_LIQUIDATION != 0
            && self.book_margin_call_fill(af, later, engine_index, completed);
        // a waiting mount's own fill is its mount's: no note says no mount minted it
        if !taken {
            self.say_unrouted_fill(&af.fill);
        }
        // a trade made outside the strategies lands in the operator's share; one that leaves theirs over the account
        // is said (`share_say_over_account`)
        // shortcut: an operator's emulated child returned above is not said; say it there if one is seen to leave a
        // share over the account
        if !taken && !forced {
            let f = &af.fill;
            let key = vike_model::InstrumentKey { venue: f.venue, symbol: f.symbol };
            self.share_say_over_account(engine_index, Some((key, f64::from(f.side) * f.last_qty)));
        }
    }

    /// Whether a mount waits for its slot ([`CoreCold::pending_owners`]), so a round with no live mount still runs: a
    /// waiting mount may own one of its fills ([`Self::fold_unbound_fill`]). Out of line, so the rounds load no mask of
    /// its bit (F0, 2026-12-25).
    /// How often: never on a bench row; once a round of fills while no mount is mounted.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn pending_owners_wait(&self) -> bool {
        self.rare & RARE_PENDING_OWNERS != 0
    }

    /// **A waiting mount's own fill, folded into its PENDING row** ([`CoreCold::pending_owners`]): the fill `af` of no
    /// live mount's order (`order` its number, when one names it), booked on engine `reidx`'s account. When it is the
    /// order of a restored entry not judged yet whose mount has no slot yet (`OrderStageRestore::AwaitsMount`, or an
    /// unproven one of that mount), the waiting mount's ledger takes it as a live mount's takes its own
    /// ([`Self::dispatch_applied_fills_rounds`]'s fold: its own row, or its row of the fill's instrument, put on its
    /// engine's lot), its ownership line is written, and the closed-trade ledger the journal holds for that id books it.
    /// The bind hands both over (`install_mount`'s step 6b, `restore_closed_trades`); nothing else changes the entry, so
    /// the bind files the order and its settlement tells its end as before. Whether it took the fill (`false`: an
    /// operator's ticket, an unknown order, a protective stop's).
    /// How often: never on a bench row (no pending row); live, once per fill of no live mount's order while a mount
    /// waits for its slot (the first seconds after a restart).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn fold_unbound_fill(
        &mut self,
        af: &vike_execution::execution_engine::AppliedFill,
        order: Option<OrderCoreId>,
        reidx: usize,
    ) -> bool {
        let f = &af.fill;
        // the order's key: its number's when one names it, else the key the fill names (no registry held the order)
        let key = order.and_then(|o| self.hot.orders.key(o)).unwrap_or(f.order_client_id);
        let Some((entry, stage)) = self.cold.restored_orders.get(key) else { return false };
        let id = entry.mount_id;
        let waits = self.cold.pending_owners.contains_key(id);
        debug_assert!(
            waits || !matches!(stage, OrderStageRestore::AwaitsMount { .. }),
            "an entry waits exactly while its mount has a pending row"
        );
        // a protective stop's entry waits under a pseudo mount no mount ever binds
        if stage.matched() != RARE_RESTORED_ORDERS || id == MountId::PROTECTIVE_STOP || !waits {
            return false;
        }
        // its own instrument and its account: the waiting mount's…
        let waiting = self.waiting_mount(id);
        // …else the instrument and account its last own line named (a stopped strategy's, a profile mount's taken off
        // the profile); a line from before the keys names none, and its fill is no mount's
        let line = self.cold.pending_owners.get(id).and_then(|p| p.own);
        let (own, route) = match (waiting, line) {
            (Some(m), _) => (
                vike_model::InstrumentKey::new(m.venue, &m.symbol),
                mount_account(m.venue, m.account),
            ),
            (None, Some((key, account))) => (key, mount_account(key.venue, account)),
            (None, None) => return false,
        };
        // the row's engine as a live mount's route finds it: its account's for its own venue, the venue's sole account's
        // for another (an account-less mount on a venue of several accounts has none, refused at its mount:
        // `RefusalCoreMount::VenueAmbiguous`)
        let row_engine = if f.venue == own.venue {
            self.engine_index_for_route_key(route)
        } else {
            self.engine_index_for_sole_account_of(f.venue)
        };
        let Some(row_engine) = row_engine else { return false };
        let row_account = self.mount_row_account_key(row_engine, f.venue, reidx);
        let aeidx = if row_account.is_some() { reidx } else { row_engine };
        let (value, commission) = self.fill_row_terms(af, aeidx);
        let commission_only = af.is_commission_only();
        let fill_key = vike_model::InstrumentKey { venue: f.venue, symbol: f.symbol };
        let own_row = row_account.is_none() && fill_key == own;
        let lot =
            if commission_only { None } else { self.engine(aeidx).gate.limits.lot_for(f.symbol) };
        // the clock is read only for the file, as `row_after_fold` reads it
        let now = (self.rare & RARE_ORDER_OWNERS != 0).then(|| self.hot.config.clock.now_ms());
        let rec = self.cold.pending_owners.with(&mut self.rare, |t| {
            let p = t.get_mut(id)?;
            // the own row's line names its instrument and keeps the row's park mark
            let parked = own_row && p.parked;
            let ledger = p.ledger.get_or_insert_default();
            let row = if own_row { ledger } else { ledger.leg_mut(fill_key, row_account.as_ref()) };
            if commission_only {
                row.commissions_paid += commission;
            } else {
                row.fold_fill(f.side, f.last_qty, f.last_price, value, commission);
            }
            if let Some(lot) = lot {
                row.put_on_lot(lot);
            }
            let key = (!own_row).then_some((fill_key, row_account));
            let words = own_row.then_some((own, Some(route.label)));
            now.map(|now| {
                vike_execution::order_owners::OrderOwnerRecord::ledger_row(
                    id, row, key, words, parked, now,
                )
            })
        });
        if let Some(rec) = rec {
            self.record_owner(rec);
        }
        // its closed trade, as the strategy would be handed the fill (`book_closed_trade`'s terms); a commission
        // correction books none
        if !commission_only && self.cold.pending_closed.contains_key(id) {
            let terms = match af.fx {
                Some(fx) => (fx.value, fx.charge),
                None => {
                    let value = self.engine(row_engine).account.base_value_of_key(f.symbol);
                    (value, vike_execution::Account::commission_in_settle(value, f))
                }
            };
            self.book_pending_fill(id, f, terms);
        }
        true
    }

    /// The waiting mount of id `id`: parked for its strategy or waiting for its account, found by its id
    /// (`add_mounts_hot`'s rule).
    ///
    /// How often: once per fill of a waiting mount's order ([`Self::fold_unbound_fill`]), per restored order of a
    /// stopped strategy's id a pass or the boot judges (`restore_adopt`, `restored_paper_orders_gone_at_boot`), and per
    /// pending row a park flag recompute or a park bound reads (`share_bounded`); never per bar.
    pub(in crate::runtime) fn waiting_mount(&self, id: MountId) -> Option<&Mount> {
        let parked = self.cold.awaiting_strategy.iter().find(|(m, _)| *m == id).map(|(_, m)| m);
        parked.or_else(|| {
            self.cold.awaiting_account.iter().find(|m| {
                let mid = vike_model::mount_id_with(
                    m.controller_id.as_deref(),
                    m.venue.word(),
                    &m.symbol,
                    &m.interval,
                );
                MountId::new(&mid) == id
            })
        })
    }

    /// The ids of the orders whose ends [`Self::dispatch_order_events`] holds for after the pump's fills, retired now:
    /// the pump's last fills of such an order reach their hooks with no id naming it, as a fill that ends its order
    /// does (`dispatch_applied_fills_rounds`, which ends an order by its fill alone). Only the id: the end's delivery
    /// still takes its note (`note_terminal_order_client_id`), so the order is queued for its prune once.
    ///
    /// How often: once per pump that ended an order by an event (a cancel, a reject, a deny, an expiry), in a backtest
    /// and live; never for an order its fill ended.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn retire_held_ends(
        &mut self,
        events: &[vike_execution::execution_engine::OrderEventOut],
    ) {
        for oe in events.iter().filter(|oe| oe.event.kind.is_terminal()) {
            // the order as its delivery finds it (`deliver_order_event`)
            let order = match oe.order_core_id.filter(|&s| self.hot.orders.get(s).is_some()) {
                Some(s) => Some(s),
                None => self.hot.orders.id_of_key(oe.order_client_id),
            };
            if let Some(order) = order {
                self.hot.orders.retire_id(order);
            }
        }
    }

    /// [`Self::deliver_order_event`] of a modify our gate refused (the update heard with the ends too,
    /// `vike_model::OrderEventKind::is_heard_with_ends`): its own copy, out of [`Self::dispatch_order_events`]' line,
    /// so the copy every `Accepted` takes is the one it took when the ends alone were asked (F0 of 2026-12-21: one
    /// copy asking both, xv-core rose +1.24/step, +0.49 with the ends' test out of line). `cold`: a refusal.
    ///
    /// How often: once per modify our gate refused, in a backtest and live.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn deliver_refused_modify(
        &mut self,
        oe: &mut vike_execution::execution_engine::OrderEventOut,
        now: i64,
    ) {
        self.deliver_order_event::<false, true>(oe, now);
    }

    /// [`Self::deliver_order_event`]'s trace of a TERMINAL event no mount minted: said only when a live mount sits on
    /// the pair. Out of line, so the delivery's hot body holds one call where the note's build was (+3 instr an
    /// order event through its register allocation, callgrind 2026-12-13).
    ///
    /// A stopped mount's order (its slot no strategy runs) that ended may leave its id with nothing
    /// ([`Self::share_forget_when_done`]).
    ///
    /// How often: once per terminal event of an order no live mount minted; never on a bench row.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn say_unrouted_event(
        &mut self,
        oe: &vike_execution::execution_engine::OrderEventOut,
    ) {
        // the order as its delivery finds it (`deliver_order_event`)
        let order = match oe.order_core_id.filter(|&s| self.hot.orders.get(s).is_some()) {
            Some(s) => Some(s),
            None => self.hot.orders.id_of_key(oe.order_client_id),
        };
        let stopped = order.and_then(|o| self.hot.orders.mount(o));
        if let Some(j) = stopped.filter(|&j| self.hot.mounts.get(j).is_some_and(Option::is_none)) {
            self.share_forget_when_done(self.hot.mount_ids.slot(j));
        }
        if self.keeps_recent() && self.mount_sits_on(oe.key.venue, oe.key.symbol) {
            self.say_order_flow(NoteCoreOrderFlow::UnroutedEvent {
                kind: event_kind_word(&oe.event.kind),
                order: self.name_of_key(oe.order_client_id),
                venue: oe.key.venue,
                symbol: oe.key.symbol,
            });
        }
    }

    /// [`Self::fill_without_mount`]'s trace of a fill no mount minted: said only when a live mount sits on
    /// the pair. Out of line, as
    /// [`Self::say_unrouted_event`] (+4 instr a fill, callgrind 2026-12-13).
    ///
    /// How often: once per fill no live mount minted; never on a bench row.
    #[cold]
    #[inline(never)]
    fn say_unrouted_fill(&mut self, f: &vike_model::events::FillEvent) {
        if self.keeps_recent()
            && self.kept_venue(f.venue).is_some_and(|v| self.mount_sits_on(v, f.symbol))
        {
            self.say_order_flow(NoteCoreOrderFlow::UnroutedFill {
                side: f.side,
                qty: f.last_qty,
                symbol: f.symbol,
                price: f.last_price,
                order: self.name_of_key(f.order_client_id),
            });
        }
    }

    /// Whether the fill of `order` (`qty` of it), which no registry holds, ends it: the restore found it FILLED WHILE
    /// DOWN, its mount was not told yet (decision 0303), and this fill takes the last of what the restore knew was left
    /// of it (`OrderStageRestore::FilledWhileDown`'s `left`; an order it knew nothing of ends at its first fill), ONCE
    /// (its `told`). Out of line behind [`RARE_RESTORE_FILLED`], so the fill path names no store.
    ///
    /// How often: never in a backtest; live, once per fill of an order no registry holds after a restart that found
    /// orders filled while down.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn restore_fill_ends(&mut self, order: OrderCoreId, qty: f64) -> bool {
        let Some(key) = self.hot.orders.key(order) else { return false };
        // one look before the door, whose bits walk the store
        let Some((_, OrderStageRestore::FilledWhileDown { .. })) =
            self.cold.restored_orders.get(key)
        else {
            return false;
        };
        self.cold.restored_orders.with(&mut self.rare, |store| {
            let Some((_, OrderStageRestore::FilledWhileDown { left, told })) = store.get_mut(key)
            else {
                return false;
            };
            if let Some(left) = left {
                *left -= qty;
                if *left > vike_execution::execution_engine::LOCAL_VIEW_QUANTITY_TOLERANCE {
                    return false;
                }
            }
            !std::mem::replace(told, true)
        })
    }

    /// [`Self::deliver_to_slot`] for a DECLARED mount's slot. Cold: out of every other mount's delivery loop.
    ///
    /// How often: once per order event or fill a mount that declared legs hears (the `xv-core` rows), in a backtest and
    /// live; never for any other mount.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn deliver_to_declared_slot<const AT_THE_ASK: bool>(
        &mut self,
        slot: usize,
        reads: DeliveryReads,
        venue: DrainVenue,
        hook: impl FnOnce(&mut Mount, &mut LiveBroker),
    ) {
        self.deliver_to_slot_as::<true, AT_THE_ASK>(slot, reads, venue, hook);
    }

    /// What mount `midx`'s ledger row does after [`Self::dispatch_applied_fills`] folded applied fill `af` into it, behind
    /// `RARE_ROW_AFTER_FOLD`: `own_row` and `row_account` find the row as the fold did, and `aeidx` is the engine whose
    /// account booked the fill. A fill (not a commission correction) puts the row on the lot that engine's gate holds the
    /// symbol to, as that account's fold put the position (the owner's ruling of 2026-12-22). Then the row as it now
    /// stands goes to the ownership file for the next boot (decision 0113); a stopped mount's straggler moves its parked
    /// share, so its row goes as its parked line ([`Self::share_line`]). The row's size and average after its lot come
    /// back: the share the fill's hook reads as the mount's position.
    ///
    /// How often: once per fill of a mount on a core whose engines hold a lot step or which writes the ownership file,
    /// in a backtest and live; never on a core with neither.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn after_row_fold(
        &mut self,
        af: &vike_execution::execution_engine::AppliedFill,
        midx: usize,
        (own_row, row_account): (bool, Option<vike_model::accounts::account_keys::AccountLabel>),
        aeidx: usize,
    ) -> (f64, f64) {
        let key = vike_model::InstrumentKey { venue: af.fill.venue, symbol: af.fill.symbol };
        self.row_after_fold(midx, (own_row, row_account), key, aeidx, af.is_commission_only())
    }

    /// Mount `midx`'s ledger row of `key` after a fold moved it: `own_row` and `row_account` find the row as the fold
    /// did, and `aeidx` is the engine whose account booked what was folded. A fold that moved a position (not
    /// `commission_only`) puts the row on the lot that engine's gate holds the symbol to, as that account's fold put the
    /// position (the owner's ruling of 2026-12-22). Then the row as it now stands goes to the ownership file for the
    /// next boot (decision 0113) as [`Self::share_line`] writes it: the own row's naming its instrument, a stopped
    /// mount's marked parked (its slot no strategy runs: the stop-keep law). The row's size and average after its lot
    /// come back: what a fill's hook reads as the mount's position.
    /// How often: behind `RARE_ROW_AFTER_FOLD` (an ownership file or a lot), so never on a bench row; live, once per
    /// fill of a mount's order ([`Self::after_row_fold`]) and once per part of a forced close a mount holds
    /// (`CoreThread::book_liquidation`).
    #[cold]
    #[inline(never)]
    pub(crate) fn row_after_fold(
        &mut self,
        midx: usize,
        (own_row, row_account): (bool, Option<vike_model::accounts::account_keys::AccountLabel>),
        key: vike_model::InstrumentKey,
        aeidx: usize,
        commission_only: bool,
    ) -> (f64, f64) {
        let lot =
            if commission_only { None } else { self.engine(aeidx).gate.limits.lot_for(key.symbol) };
        let attr = if own_row {
            &mut self.hot.mount_attribution[midx]
        } else {
            self.hot.mount_attribution[midx].leg_mut(key, row_account.as_ref())
        };
        if let Some(lot) = lot {
            attr.put_on_lot(lot);
        }
        let share = (attr.size, attr.average_price);
        if self.rare & RARE_ORDER_OWNERS == 0 {
            return share;
        }
        // a slot whose id runs again is no park: its line is the live slot's
        if self.hot.mounts[midx].is_none() && !self.slot_parks(midx) {
            return share;
        }
        // the own row's line names its instrument, so a boot that runs no mount of the id can bound it (path c)
        let rec = self.share_line(midx, (!own_row).then_some((key, row_account)));
        self.record_owner(rec);
        share
    }

    /// Forget the ownership file's line of every operator's stop (adopted at a reconcile pass,
    /// `OrderStageRestore::Adopted` in [`CoreCold::restored_orders`]) whose order the engine's registry now holds TERMINAL
    /// (canceled, filled, expired or rejected). No mount owns it, so the terminal prune's forget
    /// ([`Self::forget_pruned_mount_order`]) never sees it and the line would sit in the file until its time-to-live,
    /// restored (and noted) at every boot. A stopped strategy's order the boot adopted to cancel is one too
    /// (`restore_adopt`): its id may then be done ([`Self::share_forget_when_done`]).
    ///
    /// ⚠ It reads the REGISTRY, not `order_events`: the engine buffers lifecycle events only while a
    /// strategy is mounted on its venue (`collect_applied_fills`), and an engine that holds an
    /// operator's stop is usually one with no mount, so the cancel's event was never buffered (and a
    /// fill has no lifecycle event at all). The one caller is the venue-event fold
    /// (`crates/vike-core/src/runtime/dispatch.rs`'s `fold_venue_event`), after an event that ENDS an
    /// order and only while a stop is adopted, so the registry already holds what the event did.
    ///
    /// `#[inline(never)]`: a cold helper called from the fold; inlined, the like of it grew a per-message
    /// function by about 1.8 KB and moved the journal p50 by about 2 percent (the latency box A/B 2026-10-23,
    /// `scratch/latency` JOB 3; the probe with the attribute removed the shift).
    ///
    /// How often: never in a backtest; live, once per venue event that ends an order while an operator's stop is
    /// adopted.
    #[inline(never)]
    pub(crate) fn forget_ended_operator_stops(&mut self) {
        // each by its key, its status by the number the pass's adoption gave it
        let ended: Vec<OrderIdKey> = (self.cold.restored_orders.iter())
            .filter(|(_, (_, s))| s.matched() == RARE_OPERATOR_STOPS)
            .map(|(key, _)| key)
            .filter(|&key| {
                (self.number_of_key(None, key).and_then(|n| self.status_of_number(n)))
                    .is_some_and(|s| s.is_terminal())
            })
            .collect();
        if ended.is_empty() {
            return;
        }
        let mut forgotten: Vec<(OrderClientId, MountId)> = Vec::new();
        self.cold.restored_orders.with(&mut self.rare, |store| {
            for key in ended {
                forgotten
                    .extend(store.shift_remove(key).map(|(o, _)| (o.order_client_id, o.mount_id)));
            }
        });
        let ids: Vec<MountId> = forgotten.iter().map(|&(_, id)| id).collect();
        for (order_client_id, _) in forgotten {
            self.record_owner(vike_execution::order_owners::OrderOwnerRecord::Forget {
                order_client_id,
            });
        }
        // a stopped strategy's order the boot adopted to cancel (`restore_adopt`) may leave its id with nothing
        for id in ids.into_iter().filter(|&id| id != MountId::PROTECTIVE_STOP) {
            self.share_forget_when_done(id);
        }
    }

    /// The prune's free of the finished order numbered `order` that engine `engine_index`'s registry did not hold under
    /// its number: by its key, only where that registry holds orders with no number (a registry of numbered orders
    /// holds none under a number it does not hold: a refusal id, an order the gate denied; plan D's N2).
    ///
    /// This and [`Self::forget_pruned_mount_order`] are the prune loop's rare branches, cold and out of line: inlined,
    /// they kept the loop's state in spilled registers (callgrind 2026-12-22: `prune_due_terminal_order_client_ids` +20
    /// instr a prune on xv-core).
    ///
    /// How often: once per pruned order its registry did not hold under its number (a refusal id, an order the gate
    /// denied), in a backtest and live.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn free_finished_unnumbered(
        &mut self,
        engine_index: usize,
        order: OrderCoreId,
    ) {
        let registry = &self.engine(engine_index).registry;
        if registry.position_of(order).is_none()
            && !registry.finds_by_number_alone()
            && self.hot.orders.name(order).is_some()
        {
            let key = self.key_of_leg(order);
            self.engine_mut(engine_index).registry.free_finished_order(&key);
        }
    }

    /// The prune's forget of the mount's order numbered `order` from what keeps it besides its facts: the restore's
    /// store, at whatever step (a restored order terminal past the linger is no longer one, an unproven or a filled
    /// while down one included: the store is bounded the way the mount facts are; by its filed key), and the ownership
    /// file (its `forget`, the one reader of the order's name, which is text).
    ///
    /// How often: never in a backtest (no restore, no ownership file); live, once per pruned order of a mount on a core
    /// that restored orders or writes the file.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn forget_pruned_mount_order(&mut self, order: OrderCoreId) {
        if self.rare & (RARE_RESTORED_ORDERS | RARE_RESTORE_FILLED) != 0 {
            let key = self.key_of_leg(order);
            // one look before the door, whose bits walk the store
            if self.cold.restored_orders.contains_key(key) {
                self.cold.restored_orders.with(&mut self.rare, |r| r.shift_remove(key));
            }
        }
        if self.rare & RARE_ORDER_OWNERS != 0 {
            let name =
                self.hot.orders.name(order).map(std::borrow::Cow::into_owned).unwrap_or_default();
            self.record_owner(vike_execution::order_owners::OrderOwnerRecord::Forget {
                order_client_id: name,
            });
        }
    }

    /// [`Self::own_order_client_id`]'s ownership line of the order numbered `order`, on a core that writes the file
    /// (the caller tested [`RARE_ORDER_OWNERS`]). Out of line: a core with none builds no record.
    ///
    /// How often: never in a backtest; live, once per order a mount minted, on a core that writes the ownership file.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn record_own(
        &mut self,
        order: OrderCoreId,
        mount_index: usize,
        owned: Option<(vike_model::OrderStrategyId, &str)>,
    ) {
        let m = self.minted_facts(order);
        let entry = vike_execution::order_owners::OrderOwnerEntry {
            order_client_id: self.name_of_number(order),
            mount_id: self.hot.mount_ids.slot(mount_index),
            venue: m.venue,
            symbol: m.symbol,
            account: m.account,
            // the label, words for people; an empty one is not written
            tag: owned.map(|(_, label)| label).filter(|l| !l.is_empty()).map(str::to_string),
            oid: owned.map(|(id, _)| id),
            price: m.price,
            reduce_only: m.reduce_only,
            trigger_price: m.trigger_price,
            time_in_force: m.time_in_force,
            gtd_expiry: m.gtd_expiry,
            remaining: m.qty,
            order_type: m.order_type,
            venue_order_id: None,
            unread: None,
        };
        let ts = self.hot.config.clock.now_ms();
        self.record_owner(vike_execution::order_owners::OrderOwnerRecord::Own {
            entry: Box::new(entry),
            ts,
        });
    }

    /// [`Self::own_order`] past [`RARE_PLACING_REBALANCE`]'s test: the order numbered `order`, `filed` when it was
    /// filed under an id, is a child of the rebalance whose children are being placed
    /// ([`CoreCold::placing_rebalance`]), said in its facts and to the core's word (`CoreOrders::file_rebalance`). An
    /// order filed under no id carries no rebalance's either.
    ///
    /// How often: once per child order of a rebalance a strategy places, in a backtest and live.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn file_placing_rebalance(&mut self, order: OrderCoreId, filed: bool) {
        if let (true, Some(rebalance)) = (filed, *self.cold.placing_rebalance) {
            self.hot.orders.file_rebalance(&mut self.rare, order, rebalance);
        }
    }

    /// [`Self::deliver_order_event`] past [`RARE_ORDER_KINDS`]' test. A working emulated order's CHILD is its law's to
    /// hear (`true`: its owner never does, `emulated.rs`). Any other event takes its order's rebalance's id, off the
    /// order's facts, unless it carries one already (a drain's own refusal).
    ///
    /// How often: never on a core that works no emulated order and filed no rebalance child; once per order event
    /// delivered on one that does, in a backtest and live.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn order_kinds_hear_event(
        &mut self,
        oe: &mut vike_execution::execution_engine::OrderEventOut,
        order: Option<OrderCoreId>,
    ) -> bool {
        if self.rare & RARE_EMULATED_WORKING != 0 && self.emulated_hears_event(oe, order) {
            return true;
        }
        let rebalance = self.hot.orders.strategy_ids(order).1;
        oe.event.rebalance_strategy_id = oe.event.rebalance_strategy_id.or(rebalance);
        false
    }

    /// [`Self::dispatch_applied_fills_rounds`] past [`RARE_ORDER_KINDS`]' test, for the fill `f` of `order`: the
    /// working emulated parent the fill counts toward, when it is a child's (`emulated.rs`; `mode` how the book made
    /// it, `completed` whether it ended its order), and the rebalance's id the fill is stamped with (the parent's for
    /// a child, read off the parent's number).
    ///
    /// How often: never on a core that works no emulated order and filed no rebalance child; once per fill delivered
    /// on one that does, in a backtest and live.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn order_kinds_hear_fill(
        &mut self,
        f: &vike_model::events::FillEvent,
        order: Option<OrderCoreId>,
        mode: vike_model::FillMode,
        completed: bool,
    ) -> (Option<OrderCoreId>, Option<vike_model::OrderStrategyId>) {
        let parent = if self.rare & RARE_EMULATED_WORKING == 0 {
            None
        } else {
            self.emulated_hears_fill(f, order, mode, completed)
        };
        (parent, self.hot.orders.strategy_ids(parent.or(order)).1)
    }

    /// Keep the REJECTION `oe` (its refusal `error`, delivered at `now`) for a history run's record
    /// (`CoreCold::history_rejections`, read by `crate::history::CoreStepper::rejections`): the newest
    /// `vike_execution::DENIED_ORDERS_KEPT`, as many as the denials kept, every one counted; nothing on a live core,
    /// whose list is `None`. Cold and out of line: a rejection is the rare terminal, and the fold names no cold field.
    ///
    /// How often: once per rejected order, in a backtest and live (a live core keeps nothing).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn keep_rejection(
        &mut self,
        oe: &vike_execution::execution_engine::OrderEventOut,
        error: vike_errors::NestedError,
        now: i64,
    ) {
        if let Some(rejections) = self.cold.history_rejections.as_mut() {
            // a run that rejects an order every bar holds a bounded list (the oldest rolls off, as a denial's)
            if rejections.kept.len() == vike_execution::DENIED_ORDERS_KEPT {
                rejections.kept.remove(0);
            }
            rejections.kept.push(crate::history::CoreRejection {
                order_client_id: oe.order_client_id,
                at: now,
                symbol: oe.key.symbol,
                error,
            });
            rejections.total += 1;
        }
    }

    /// Put the venue order id the venue acknowledged for `order_client_id` on its ownership line
    /// (`OrderOwnerRecord::VenueId`): a fill row that carries no order client id (binance, aster, cTrader, IG, Alpaca,
    /// a triggered stop's child) joins the order by it after a restart. The id is read off the
    /// registry entry the engine just advanced; nothing is written for an order no mount minted, when
    /// the file is off, when the venue acknowledged without an id (a paper book's every accept: our key
    /// already names the order), or for a TRIGGER kind: its
    /// acknowledged id is the venue's trigger-order id (binance's `algoId`), not the id its fill
    /// carries (the child order's), so joining a fill by it could meet an unrelated order's fill.
    /// Called from the order-event dispatch for an `Accepted` lifecycle event of a mount-minted order
    /// when an ownership log is configured: three hash lookups, two `String` allocations and one
    /// lock-free channel send per accepted ORDER, never per market message.
    ///
    /// `#[inline(never)]` for the same reason as `forget_ended_operator_stops` (cold helper of the fold).
    ///
    /// How often: never in a backtest (no ownership file); live, once per `Accepted` order event.
    #[inline(never)]
    pub(in crate::runtime) fn record_venue_id(&mut self, order: Option<OrderCoreId>) {
        if self.rare & RARE_ORDER_OWNERS == 0 {
            return;
        }
        let Some(order) = order.filter(|&o| self.hot.orders.mount(o).is_some()) else {
            return;
        };
        let order_client_id =
            self.hot.orders.name(order).map(std::borrow::Cow::into_owned).unwrap_or_default();
        let engine_index = self.engine_of_order(order).unwrap_or(0);
        let Some(venue_id) = self
            .engine(engine_index)
            .registry
            .get(&self.key_of_leg(order))
            .filter(|mo| !mo.request.order_type.is_trigger())
            .and_then(|mo| mo.venue_order_id.clone())
            .filter(|id| !id.is_empty())
        else {
            return;
        };
        self.record_owner(vike_execution::order_owners::OrderOwnerRecord::VenueId {
            order_client_id,
            venue_id,
        });
    }

    /// What the order numbered `order` that `mount_index` just minted WAS, for its `own` record: read off the
    /// order's request in its engine's registry (or the held-exit store, for a bracket leg not yet
    /// released). All default when neither holds it — a RiskGate
    /// denial never reaches a registry — and then the entry restores ownership only.
    ///
    /// `account` is the label of the BOOK the order went to (its engine's route key: a named label, `None`
    /// for a venue's default account), the mount's own and a leg's named by its account (decision 0293) alike: the
    /// book the restore files the line under (`restored_engine_or_placeholder`) and the account whose pass judges it.
    /// By its filed key: nothing parsed.
    ///
    /// How often: as [`Self::record_own`].
    fn minted_facts(&self, order: OrderCoreId) -> MintedFacts {
        let key = self.key_of_leg(order);
        let engine_index = self.engine_of_order_key(key).unwrap_or(0);
        let in_registry = self.engine(engine_index).registry.get(&key).map(|mo| &mo.request);
        let held = || {
            self.held_leg_of_key(key).or_else(|| {
                let release = self.held_release_of_key(key)?;
                self.cold.held_releases.get(release).map(|h| &h.request)
            })
        };
        let Some(req) = in_registry.or_else(held) else {
            return MintedFacts::default();
        };
        let label = self.account_key(engine_index).label;
        MintedFacts {
            venue: Some(req.venue),
            symbol: Some(req.symbol),
            account: (!label.is_default()).then_some(label),
            order_type: Some(req.order_type.clone()),
            price: req.price,
            trigger_price: req.trigger_price,
            reduce_only: req.reduce_only,
            time_in_force: Some(req.time_in_force),
            gtd_expiry: req.gtd_expiry,
            qty: Some(req.qty),
        }
    }

    /// Put ONE restored order back under its owner at `slot`, its mount filed in its facts (`CoreOrders::mount`).
    /// Called by [`assemble_core`] for every entry whose mount has a slot at boot and by
    /// [`Self::mount_strategy_runtime`] for every pending entry a runtime mount takes over. Does
    /// nothing at all under [`CoreConfig::restore_orders_off`].
    ///
    /// 1. **The strategy's id** (decision 0313). The entry is filed back under the `oid` its line names, in the
    ///    mount's id index, so a lifecycle event or a fill of the order is stamped with the id the strategy holds and a
    ///    `cancel` or `modify` of that id finds it; the slot's counter already resumed above every id the file names for
    ///    the mount (`assemble_core`, `mount_strategy_runtime`). An old line with no `oid` (and one an entry the
    ///    journal alone supplied) gets an id minted now from the slot's counter, its label kept: no strategy knows it,
    ///    so its events are heard and not adopted. Entries arrive oldest first, so when two restored lines name one id
    ///    (an order and its cancel-then-new replacement) the NEWER wins, which is what the live index did.
    /// 2. **The engine.** An order on a non-primary engine gets its engine row ([`Self::set_row`]), the same row
    ///    a submit writes, so its lifecycle events route to the engine that holds it and not to the
    ///    primary. The engine is the book of the account the entry names, the venue's default account's for an entry
    ///    that names none (where it was minted), whatever account its mount trades now; the mount's own routing only
    ///    when the venue runs no default account. An engine this core cannot resolve (an account no longer run)
    ///    leaves the row unset, which is today's primary fallback, and says nothing here. An account that did
    ///    not start (decision 0305's ruling 3) resolves to no engine: its placeholder is no account's book, so the
    ///    row is OWED to the engine the account starts with (`late_join.rs`'s `AwaitingRestore::rows`), and
    ///    nothing routes to the placeholder by it meanwhile.
    /// 3. **The collection.** The entry joins [`CoreCold::restored_orders`], whatever its facts, for
    ///    the reconcile adoption step: `OrderStageRestore::AwaitsAccount` when its row is owed to an account that did
    ///    not start, else `Restored`.
    ///
    /// How often: never in a backtest; live, once per restored ownership line at boot or at a runtime mount.
    pub(crate) fn restore_owned_order(
        &mut self,
        slot: usize,
        key: OrderIdKey,
        mut order: vike_execution::order_owners::OrderOwnerEntry,
    ) {
        if self.hot.config.restore_orders_off {
            return;
        }
        // the engine its line names, so the same id on another account's engine stays another order
        let engine = order.venue.and_then(|venue| self.restored_engine(slot, venue, order.account));
        // `key`: the line's text keyed ONCE where it came in (`assemble_core`): every read below is by it
        // its id: the line's; else, for a rebalance's child, the id its restored rebalance names it by (with that
        // rebalance's); else one minted for its mount now (an old line, a journal's candidate). Filed back in the
        // mount's index.
        let (id, rebalance) = match (order.oid, self.restored_child_ids(slot, key)) {
            (Some(id), named) => (id, named.and_then(|(_, rebalance)| rebalance)),
            (None, Some(named)) => named,
            (None, None) => (self.mint_order_id(slot), None),
        };
        order.oid = Some(id);
        let filed = self.intern_order_key(engine, key, &order.order_client_id);
        if let Some(f) = self.hot.orders.get_mut(filed) {
            f.mount = Some(slot);
        }
        if let Some(older) = self.hot.orders.file_id(filed, slot, id) {
            self.release_order(older);
        }
        if let Some(rebalance) = rebalance {
            self.hot.orders.file_rebalance(&mut self.rare, filed, rebalance);
        }
        let mut stage = OrderStageRestore::Restored;
        if let Some(venue) = order.venue {
            match engine {
                Some(engine_index) if self.order_client_id_row_needed(engine_index) => {
                    // the order just numbered on this engine (`filed`): its line's text is parsed once, above
                    self.set_row(filed, engine_index);
                }
                Some(_) => {}
                None => {
                    if let Some(account) = self.restored_account_waiting(slot, venue, order.account)
                    {
                        self.cold.awaiting.rows.push((key, account));
                        stage = OrderStageRestore::AwaitsAccount;
                    }
                }
            }
        }
        // An order the core still HOLDS for its release is at no venue: no pass may judge it gone.
        if self.held_release_of_key(key).is_none() {
            self.cold.restored_orders.with(&mut self.rare, |r| r.insert(key, (order, stage)));
        }
    }

    /// The engine index a restored order of `venue` (and `account`, when it named one) lives on; see
    /// [`Self::restore_owned_order`]. NEVER a placeholder (`spawn.rs`'s `not_running_placeholder`):
    /// a mount on an account that did not start is bound to one, which carries the account's venue, so the mount's
    /// own routing would answer it; its order lives on no engine until the account starts
    /// ([`Self::restored_account_waiting`]).
    ///
    /// How often: as [`Self::restore_owned_order`], and once per restored line the boot weighs.
    pub(crate) fn restored_engine(
        &self,
        slot: usize,
        venue: vike_model::Venue,
        account: Option<AccountLabel>,
    ) -> Option<usize> {
        self.restored_engine_or_placeholder(slot, venue, account)
            .filter(|&i| !self.is_placeholder(i))
    }

    /// The ACCOUNT route key a restored order of `venue` belongs to when that account did not start (its
    /// placeholder is what the order resolves to), else `None`.
    ///
    /// How often: as [`Self::restored_engine`].
    pub(crate) fn restored_account_waiting(
        &self,
        slot: usize,
        venue: vike_model::Venue,
        account: Option<AccountLabel>,
    ) -> Option<AccountRef> {
        let index = self.restored_engine_or_placeholder(slot, venue, account)?;
        self.is_placeholder(index).then(|| self.account_key(index))
    }

    /// [`Self::restored_engine`]'s resolution, a placeholder included: THE one law of which book a restored line
    /// belongs to. The book of the account the line names, running or waiting; an account-less line was minted on the
    /// venue's DEFAULT account, so its book is that account's (the one the boot's waiting branch and the pass read it
    /// by), never the mount's own routing while the default account runs or waits: a mount that now trades a
    /// labelled account of the venue would settle its order on the wrong book. Only a venue that runs no default
    /// account at all falls back to the mount's routing.
    ///
    /// How often: as [`Self::restored_engine`].
    fn restored_engine_or_placeholder(
        &self,
        slot: usize,
        venue: vike_model::Venue,
        account: Option<AccountLabel>,
    ) -> Option<usize> {
        let key = mount_account(venue, account);
        let own = self.engine_index_for_route_key(key).or_else(|| self.placeholder_of(key));
        match account {
            None => own.or_else(|| self.route_of_venue(EngineRoute::Mount(slot), venue)),
            Some(_) => own,
        }
    }

    /// Send one record to the ownership file; nothing when it is off.
    ///
    /// How often: never in a backtest (no ownership file); live, once per ownership record.
    pub(crate) fn record_owner(&mut self, rec: vike_execution::order_owners::OrderOwnerRecord) {
        if let Some(log) = self.cold.order_owners.get_mut() {
            log.record(rec);
        }
    }

    /// **Tell the mount that minted the order keyed `key` that its modify was refused** (decision 0305's defect
    /// 1): `kind` is `ModifyDenied` or `ModifyRejected`, NON-terminal, delivered by
    /// [`Self::dispatch_order_events`] under the order's id like any order event. For a refusal no engine
    /// fold carries: an order the core holds (a held exit, a held release, an emulated parent, none of them
    /// in a registry) or a modify the drain refused before it reached the engine. A refusal published on the
    /// bus for a registry order is heard through the fold (`vike_model::OrderEvent::from_event`) instead,
    /// never through here, so none is heard twice. An id no book holds names nothing to tell.
    ///
    /// How often: once per modify refused before an engine fold carries it (a held order, a drain refusal), in a
    /// backtest and live.
    #[cold]
    pub(crate) fn tell_modify_refused(
        &mut self,
        key: OrderIdKey,
        kind: vike_model::OrderEventKind,
    ) {
        let engine_index = self.engine_of_order_key(key).unwrap_or(0);
        let request = self
            .held_leg_of_key(key)
            .or_else(|| {
                self.held_release_of_key(key)
                    .and_then(|n| self.cold.held_releases.get(n))
                    .map(|h| &h.request)
            })
            .or_else(|| {
                self.emulated_parent_of_key(key)
                    .and_then(|n| self.cold.emulated.working.get(n))
                    .map(|p| &p.request)
            })
            .or_else(|| self.engine(engine_index).registry.get(&key).map(|o| &o.request));
        let Some((venue, symbol)) = request.map(|r| (r.venue, r.symbol)) else {
            return;
        };
        let engine = self.engine_mut(engine_index);
        if engine.collect_applied_fills {
            engine.order_events.push(vike_execution::execution_engine::OrderEventOut {
                order_core_id: None,
                key: vike_model::InstrumentKey { venue, symbol },
                order_client_id: key,
                event: vike_model::OrderEvent {
                    // stamped at delivery off the order's facts
                    order_strategy_id: None,
                    rebalance_strategy_id: None,
                    kind,
                },
            });
        }
        self.hot.dirty = true;
    }

    /// Whether a LIVE mount sits on `(venue, symbol)`, its own series or a declared leg — the only pair where
    /// "reached no strategy" is news. It gates the recent-events note and nothing else: it routes
    /// nothing. A leg's venue comes from [`Self::leg_venue`]; the pair is compared by its handles, no text read.
    ///
    /// How often: as [`Self::say_unrouted_event`] and [`Self::say_unrouted_fill`], on a core that keeps the recent
    /// notes.
    #[cold]
    #[inline(never)]
    fn mount_sits_on(&self, venue: vike_model::Venue, symbol: vike_marketdata::Symbol) -> bool {
        (0..self.hot.mounts.len()).any(|i| {
            let Some(m) = self.hot.mounts[i].as_ref() else {
                return false;
            };
            self.cold.mount_vs[i] == vike_model::InstrumentKey { venue, symbol }
                || self.hot.mount_symbols[i].iter().any(|leg| {
                    leg.symbol_key == symbol && self.leg_venue(i, leg.name_key, m.venue) == venue
                })
        })
    }
}
